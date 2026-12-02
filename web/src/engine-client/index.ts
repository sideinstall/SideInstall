// UI-side handle on the engine Worker.

import type {
  EngineError,
  EngineEvent,
  EngineMethod,
  EngineResponse,
  EngineResults,
  NetEvent,
  PairingEvent,
  ParamsOf,
  ProgressEvent,
  SecondFactorAnswer,
  SecondFactorPrompt,
  TailscaleEvent,
} from "./protocol";
import { openRelayChannel } from "../lib/relay-rtc";

export class EngineCallError extends Error {
  code?: string;
  step?: string;
  /** JSON the error carried (e.g. the team's certificates). */
  certificates?: string;
  /** The latest siw-apple state: save it even though the call failed. */
  appleState?: string;
  constructor(e: EngineError) {
    super(e.message);
    this.code = e.code;
    this.step = e.step;
    this.certificates = e.certificates;
    this.appleState = e.appleState;
  }
}

type Pending = { resolve: (v: unknown) => void; reject: (e: unknown) => void };

/**
 * Calls that should finish without the user: when one goes quiet (no
 * progress) for long, the page offers to cancel it (app/StallBanner.svelte).
 * Not the ones that wait on the user (pairing, sign-in, Tailscale login) or
 * that have their own timeouts.
 */
const WATCHED = new Set<string>([
  "s1Connect",
  "findPairingPort",
  "deviceConnect",
  "deviceListApps",
  "deviceListProfiles",
  "deviceRemoveProfile",
  "appleTeams",
  "appleAppIds",
  "appleCertificates",
  "appleRevokeCertificate",
  "appleSignOut",
  "fetchBytes",
  "fetchText",
  "installApp",
  "installAsIs",
  "refreshApp",
  "tcpPing",
  "netConnect",
  "httpDebug",
]);
type PromptHandler = (prompt: SecondFactorPrompt) => Promise<SecondFactorAnswer>;

function startWorker(): Worker {
  return new Worker(new URL("../worker/engine.worker.ts", import.meta.url), { type: "module" });
}

class Engine {
  private worker = startWorker();
  private nextId = 1;
  private nextOp = 1;
  private pending = new Map<number, Pending>();
  /** Watched calls in flight: method and start time. */
  private inflight = new Map<number, { method: string; started: number }>();
  /** Last progress the Worker reported (not its logs: Tailscale logs all the time). */
  private activityAt = Date.now();
  private logListeners = new Set<(line: string) => void>();
  private pairingListeners = new Set<(event: PairingEvent) => void>();
  private progressListeners = new Map<string, (event: ProgressEvent) => void>();
  private tailscaleListeners = new Set<(event: TailscaleEvent) => void>();
  private netListeners = new Set<(event: NetEvent) => void>();
  /** WebRTC answers waiting for a relay to take them, by request. */
  private answers = new Map<number, string>();
  private answerListeners = new Set<(answers: string[]) => void>();
  private promptHandler: PromptHandler | null = null;

  constructor() {
    this.attach();
  }

  /**
   * Stops the Worker and starts a fresh one: the only way to stop
   * tailscale-web (it has no shutdown call) and drop every device session.
   * Calls in flight fail with code "restarted"; the caller sends the
   * connection settings again.
   */
  restart() {
    this.worker.terminate();
    for (const p of this.pending.values()) {
      p.reject(new EngineCallError({ code: "restarted", message: "the engine was restarted" }));
    }
    this.pending.clear();
    this.inflight.clear();
    this.worker = startWorker();
    this.attach();
  }

  private attach() {
    this.worker.onmessage = (ev: MessageEvent<EngineResponse | EngineEvent>) => {
      const msg = ev.data;
      if (msg.type === "progress" || msg.type === "pairing" || msg.type === "net") this.activityAt = Date.now();
      switch (msg.type) {
        case "log":
          // Also to the console, for Safari's Web Inspector on a real
          // iPhone. The engine keeps secrets out of its log (logging.rs).
          console.debug(`[engine] ${msg.line}`);
          for (const fn of this.logListeners) fn(msg.line);
          return;
        case "pairing":
          for (const fn of this.pairingListeners) fn(msg.event);
          return;
        case "progress":
          this.progressListeners.get(msg.op)?.(msg.event);
          return;
        case "tailscale":
          for (const fn of this.tailscaleListeners) fn(msg.event);
          return;
        case "net":
          for (const fn of this.netListeners) fn(msg.event);
          return;
        case "rtcOpen":
          // Only this thread has RTCPeerConnection: open the relay's data
          // channel here and hand the Worker its port.
          void openRelayChannel(msg.link, (text) => this.setAnswer(msg.requestId, text)).then(
            (port) => this.call("rtcPort", { requestId: msg.requestId, port }, [port]),
            (e) => this.call("rtcPort", { requestId: msg.requestId, error: e instanceof Error ? e.message : String(e) }),
          );
          return;
        case "prompt": {
          const handler = this.promptHandler;
          const answer = handler ? handler(msg.prompt) : Promise.resolve({ kind: "cancel" } as SecondFactorAnswer);
          answer
            .catch(() => ({ kind: "cancel" }) as SecondFactorAnswer)
            .then((a) => this.call("answerPrompt", { promptId: msg.promptId, answer: a }));
          return;
        }
        case "response": {
          const p = this.pending.get(msg.id);
          this.inflight.delete(msg.id);
          if (!p) return;
          this.pending.delete(msg.id);
          if (msg.ok) p.resolve(msg.result);
          else p.reject(new EngineCallError(msg.error));
          return;
        }
      }
    };
    this.worker.onerror = (ev) => {
      for (const fn of this.logListeners) fn(`worker error: ${ev.message}`);
    };
  }

  call<M extends EngineMethod>(
    method: M,
    params: ParamsOf<M>,
    transfer: Transferable[] = [],
  ): Promise<EngineResults[M]> {
    const id = this.nextId++;
    if (WATCHED.has(method)) this.inflight.set(id, { method, started: Date.now() });
    return new Promise<EngineResults[M]>((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      try {
        this.worker.postMessage({ id, method, params }, transfer);
      } catch (e) {
        // Never sent (e.g. a state proxy among the params, which can't be
        // cloned): say which call, and don't leave it looking stuck.
        this.pending.delete(id);
        this.inflight.delete(id);
        const message = e instanceof Error ? e.message : String(e);
        reject(new EngineCallError({ code: "not_sent", step: method, message }));
      }
    });
  }

  /**
   * The watched call that has been quiet longest: its method and how many
   * seconds nothing has happened. Null when none is running.
   */
  stalled(now = Date.now()): { method: string; seconds: number } | null {
    let worst: { method: string; quiet: number } | null = null;
    for (const c of this.inflight.values()) {
      const quiet = now - Math.max(c.started, this.activityAt);
      if (!worst || quiet > worst.quiet) worst = { method: c.method, quiet };
    }
    return worst && { method: worst.method, seconds: Math.floor(worst.quiet / 1000) };
  }

  /**
   * The user's Cancel for stuck calls: every network connection in the Worker
   * fails now, which ends whatever waits on one. If those calls still haven't
   * ended a few seconds later (the Worker itself is stuck), it is restarted:
   * returns "restarted", and the caller sends the connection settings again.
   */
  async cancelStuck(): Promise<"cancelled" | "restarted"> {
    const stuck = [...this.inflight.keys()];
    const within = <T>(p: Promise<T>, ms: number) =>
      Promise.race([p.then(() => true, () => true), new Promise<boolean>((r) => setTimeout(() => r(false), ms))]);
    await within(this.call("cancelNetwork", {}), 2000);
    const deadline = Date.now() + 3000;
    while (stuck.some((id) => this.pending.has(id)) && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 100));
    }
    if (stuck.some((id) => this.pending.has(id))) {
      this.restart();
      return "restarted";
    }
    return "cancelled";
  }

  /** A fresh id for a long operation, and its progress subscription. */
  operation(onProgress: (event: ProgressEvent) => void): { op: string; done: () => void } {
    const op = `op${this.nextOp++}`;
    this.progressListeners.set(op, onProgress);
    return { op, done: () => this.progressListeners.delete(op) };
  }

  /** Who answers two-factor prompts during sign-in (the Settings page). */
  setPromptHandler(handler: PromptHandler | null) {
    this.promptHandler = handler;
  }

  onLog(fn: (line: string) => void): () => void {
    this.logListeners.add(fn);
    return () => this.logListeners.delete(fn);
  }

  onPairing(fn: (event: PairingEvent) => void): () => void {
    this.pairingListeners.add(fn);
    return () => this.pairingListeners.delete(fn);
  }

  onTailscale(fn: (event: TailscaleEvent) => void): () => void {
    this.tailscaleListeners.add(fn);
    return () => this.tailscaleListeners.delete(fn);
  }

  private setAnswer(requestId: number, text: string | null) {
    if (text) this.answers.set(requestId, text);
    else this.answers.delete(requestId);
    const list = [...this.answers.values()];
    for (const fn of this.answerListeners) fn(list);
  }

  /**
   * Answers waiting for a relay that let nothing in: the page shows them
   * (app/RtcAnswerBanner.svelte) for the user to type into the relay or
   * scan with it. Called now, and on every change.
   */
  onRtcAnswers(fn: (answers: string[]) => void): () => void {
    this.answerListeners.add(fn);
    fn([...this.answers.values()]);
    return () => this.answerListeners.delete(fn);
  }

  onNet(fn: (event: NetEvent) => void): () => void {
    this.netListeners.add(fn);
    return () => this.netListeners.delete(fn);
  }
}

export const engine = new Engine();

/** The error's message for people, with the step when the engine gave one. */
export function errorText(e: unknown): string {
  if (e instanceof EngineCallError) return e.step ? `${e.message} (${e.step}${e.code ? `/${e.code}` : ""})` : e.message;
  return e instanceof Error ? e.message : String(e);
}
