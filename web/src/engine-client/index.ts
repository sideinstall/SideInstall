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
type PromptHandler = (prompt: SecondFactorPrompt) => Promise<SecondFactorAnswer>;

function startWorker(): Worker {
  return new Worker(new URL("../worker/engine.worker.ts", import.meta.url), { type: "module" });
}

class Engine {
  private worker = startWorker();
  private nextId = 1;
  private nextOp = 1;
  private pending = new Map<number, Pending>();
  private logListeners = new Set<(line: string) => void>();
  private pairingListeners = new Set<(event: PairingEvent) => void>();
  private progressListeners = new Map<string, (event: ProgressEvent) => void>();
  private tailscaleListeners = new Set<(event: TailscaleEvent) => void>();
  private netListeners = new Set<(event: NetEvent) => void>();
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
    this.worker = startWorker();
    this.attach();
  }

  private attach() {
    this.worker.onmessage = (ev: MessageEvent<EngineResponse | EngineEvent>) => {
      const msg = ev.data;
      switch (msg.type) {
        case "log":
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
    return new Promise<EngineResults[M]>((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      this.worker.postMessage({ id, method, params }, transfer);
    });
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
