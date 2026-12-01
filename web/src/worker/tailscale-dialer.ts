// Mode A (docs/architecture.md section 4.2): the page joins the tailnet itself
// with tailscale-web (Go's tailscale compiled to WASM; our build in
// third_party/tailscale-web, loaded by ./tsweb) and dials the iPhone through
// it. Runs inside the engine Worker.
//
// Why the Worker works: Go's wasm_exec.js only needs globalThis, fetch,
// WebAssembly, crypto.getRandomValues, performance, TextEncoder/TextDecoder
// and timers. The Go side talks to the control server and DERP over the
// WebSocket API (available in Workers). localStorage is missing, so we
// always pass a storage adapter (openNodeStateStorage below, backed by
// IndexedDB or memory).
//
// Our build's connections write in order and say when a write is done
// (write() returns a Promise), and report how they end (onClose), so no
// pacing or read timeouts are needed here. The module loads tailscale-web
// lazily: its ~32 MB WASM is fetched only when Mode A starts.
//
// When the node goes down (the Go program stops, or the backend leaves
// Running for good), every connection over it and every dial in flight
// fails at once with a message that says so, instead of waiting forever;
// dials fail fast until it's back. cancelAll() does the same on the user's
// word (the page's Cancel).

import type { JsDialer, JsSocket } from "../engine-pkg/siw_engine";
import type { NetworkPeer, SubnetRoute } from "../engine-client/protocol";
import { openKv, type KvStore } from "../state/idb";
import { peersFromInfo, routeProblem, subnetRoutes } from "./tailnet-peers";
import type { Connection, ExitNode, PingResult, ProbeResult, StorageAdapter } from "./tsweb";

export type { ExitNode, PingResult, ProbeResult, StorageAdapter };

type TailscaleNetwork = (typeof import("./tsweb"))["network"];

// --- state ------------------------------------------------------------------

export type TailscalePhase = "idle" | "loading" | "starting" | "needs-login" | "running" | "error";

export interface TailscaleState {
  phase: TailscalePhase;
  /** While phase is "needs-login": open this to sign in (a user gesture on the page). */
  loginUrl?: string;
  /** ipn backend state as logged by tailscale ("NeedsLogin", "Starting", "Running", …). */
  backendState?: string;
  ipv4?: string;
  ipv6?: string;
  /** Home DERP region, e.g. "tok" (diagnostics, docs section 4.6). */
  derpRegion?: string;
  error?: string;
}

export interface TailscaleStatus extends TailscaleState {
  exitNodeId: string;
  acceptRoutes: boolean;
}

export interface TailscaleInitOptions {
  /** Control server; empty or omitted = Tailscale's. A Headscale URL works too. */
  controlUrl?: string;
  /** Device name on the tailnet. */
  hostname: string;
  /**
   * Node state store (holds the node key: secret). Default: the Worker's
   * IndexedDB copy (openNodeStateStorage()).
   */
  storage?: StorageAdapter;
  /** Interactive login needed: show the URL (the page must open it from a user gesture). */
  onLoginUrl(url: string): void;
  onState(state: TailscaleState): void;
  /** Go's log lines. Without it they go to console.debug. */
  onLog?(line: string): void;
  /** Exit node to select once running ("" = none). */
  exitNode?: string;
  /** Accept subnet routes (needed to reach the iPhone's LAN through a subnet router). */
  acceptRoutes?: boolean;
}

let network: TailscaleNetwork | null = null;
let initPromise: Promise<void> | null = null;
let state: TailscaleState = { phase: "idle" };
let stateListener: ((s: TailscaleState) => void) | null = null;
let logListener: ((line: string) => void) | null = null;

function setState(patch: Partial<TailscaleState>): void {
  state = { ...state, ...patch };
  if (state.phase !== "needs-login") delete state.loginUrl;
  if (state.phase !== "error") delete state.error;
  stateListener?.({ ...state });
}

// --- Go log tap ---------------------------------------------------------------

const BACKEND_STATE = /tailscale-web: state=(\w+)/;
const HOME_DERP = /home is now derp-\d+ \(([^)]+)\)/;

function onGoLogLine(line: string): void {
  const st = BACKEND_STATE.exec(line);
  if (st) {
    const backendState = st[1];
    if (backendState === "Running" && state.phase === "needs-login") setState({ backendState, phase: "starting" });
    else setState({ backendState });
    watchBackend(backendState);
  }
  const derp = HOME_DERP.exec(line);
  if (derp) setState({ derpRegion: derp[1] });
  if (logListener) logListener(line);
  else console.debug(`[tailscale] ${line}`);
}

/**
 * wasm_exec's fs shim prints Go's stdout/stderr with console.log. Take its
 * writeSync over to get the lines (state changes, DERP region) as events.
 */
function installLogTap(): void {
  const fs = (globalThis as { fs?: { writeSync?: (fd: number, b: Uint8Array) => number; __siwTap?: boolean } }).fs;
  if (!fs?.writeSync || fs.__siwTap) return;
  const decoder = new TextDecoder();
  let pending = "";
  fs.writeSync = (_fd: number, b: Uint8Array) => {
    pending += decoder.decode(b, { stream: true });
    let nl: number;
    while ((nl = pending.indexOf("\n")) >= 0) {
      onGoLogLine(pending.slice(0, nl));
      pending = pending.slice(nl + 1);
    }
    return b.length;
  };
  fs.__siwTap = true;
}

// --- health -------------------------------------------------------------------

/** Connections and dials in flight, failed at once when the node goes down. */
const live = new Set<TailscaleSocket>();
const dialing = new Set<(e: Error) => void>();
/** Why connections over the tailnet can't work now; null while they can. */
let down: string | null = null;
let downTimer: ReturnType<typeof setTimeout> | null = null;
/** How long the backend may be away from Running (reconnecting) before connections fail. */
const DOWN_GRACE_MS = 20_000;
/** A write the tailnet hasn't taken in this long means the path is gone. */
const WRITE_STALL_MS = 60_000;

function downError(why: string): Error {
  return dialError("transport", `Tailscale disconnected (${why}): reconnect in Settings › Connection`);
}

/** Ends every connection over the tailnet and every dial in flight with `err`. */
function failAll(err: Error): void {
  for (const reject of [...dialing]) reject(err);
  dialing.clear();
  for (const s of [...live]) s.fail(err);
}

function wentDown(why: string): void {
  down = why;
  failAll(downError(why));
}

/** The user gave up on what's running: fail it all now. */
export function cancelAll(): void {
  failAll(dialError("transport", "cancelled"));
}

/** States after which the node won't carry traffic without the user (sign-in, restart). */
const STOPPED = new Set(["NeedsLogin", "NeedsMachineAuth", "Stopped", "NoState"]);

function watchBackend(backendState: string): void {
  if (backendState === "Running") {
    if (downTimer) clearTimeout(downTimer);
    downTimer = null;
    down = null;
    return;
  }
  if (state.phase !== "running" && !down) return; // still starting up
  if (STOPPED.has(backendState)) {
    if (downTimer) clearTimeout(downTimer);
    downTimer = null;
    wentDown(`state ${backendState}`);
  } else if (!downTimer && !down) {
    // Starting again (reconnecting): give it a moment.
    downTimer = setTimeout(() => {
      downTimer = null;
      if (state.backendState !== "Running") wentDown(`state ${state.backendState ?? "unknown"}`);
    }, DOWN_GRACE_MS);
  }
}

// --- init ---------------------------------------------------------------------

function errorMessage(e: unknown): string {
  return String((e as Error)?.message ?? e);
}

/**
 * Loads tailscale-web, starts the node and resolves once it is on the tailnet.
 * With saved node state it reconnects on its own; otherwise `onLoginUrl` gets
 * the login URL and this waits (tailscale-web gives up after 5 minutes, or
 * after 60 s without a login URL). Calling again while running returns the
 * same promise; after a failure it starts over.
 */
export function initTailscale(opts: TailscaleInitOptions): Promise<void> {
  stateListener = opts.onState;
  logListener = opts.onLog ?? null;
  if (initPromise) return initPromise;
  const p = (async () => {
    setState({ phase: "loading" });
    const mod = await import("./tsweb");
    installLogTap();
    const stopWatching = mod.onExit(() => {
      stopWatching();
      network = null;
      if (initPromise === p) initPromise = null;
      setState({ phase: "error", error: "tailscale-web stopped: connect again" });
      wentDown("tailscale-web stopped");
    });
    setState({ phase: "starting" });
    const storage = opts.storage ?? (await openNodeStateStorage());
    await mod.network.init({
      hostname: opts.hostname,
      controlUrl: opts.controlUrl || undefined,
      // Go calls these as plain functions, not methods.
      storage: { get: (k) => storage.get(k), set: (k, v) => storage.set(k, v) },
      onAuthRequired: (url) => {
        setState({ phase: "needs-login", loginUrl: url });
        opts.onLoginUrl(url);
      },
      onAuthComplete: () => setState({ phase: "starting" }),
    });
    network = mod.network;
    if (opts.acceptRoutes !== undefined) await mod.network.setAcceptRoutes(opts.acceptRoutes);
    if (opts.exitNode) await mod.network.setExitNode(opts.exitNode);
    down = null;
    setState({ phase: "running", ipv4: mod.network.localIPv4(), ipv6: mod.network.localIPv6() });
  })();
  initPromise = p;
  p.catch((e) => {
    if (initPromise === p) initPromise = null;
    setState({ phase: "error", error: errorMessage(e) });
  });
  return p;
}

function requireNetwork(): TailscaleNetwork {
  if (!network) throw Object.assign(new Error("Tailscale is not connected: connect in Settings › Connection"), { code: "transport" });
  if (down) throw downError(down);
  return network;
}

export function status(): TailscaleStatus {
  if (!network) return { ...state, exitNodeId: "", acceptRoutes: false };
  const prefs = network.getPrefs();
  return {
    ...state,
    ipv4: network.localIPv4() || state.ipv4,
    ipv6: network.localIPv6() || state.ipv6,
    exitNodeId: prefs.exitNodeId,
    acceptRoutes: prefs.acceptRoutes,
  };
}

/** The tailnet's other nodes with their 100.x, OS and state. Empty before the node runs. */
export function listPeers(): NetworkPeer[] {
  if (!network) return [];
  return peersFromInfo(network.peers());
}

/** Approved IPv4 subnet routes on the tailnet. Empty before the node runs. */
export function listSubnetRoutes(): SubnetRoute[] {
  return network ? subnetRoutes(network.getRoutes()) : [];
}

/** Peers that offer to be an exit node. Empty before the node runs. */
export function listExitNodes(): ExitNode[] {
  return network ? network.listExitNodes() : [];
}

/** Selects an exit node by its stable id; "" clears it. */
export async function setExitNode(id: string): Promise<void> {
  await requireNetwork().setExitNode(id);
}

export async function setAcceptRoutes(accept: boolean): Promise<void> {
  await requireNetwork().setAcceptRoutes(accept);
}

/** ICMP ping over the tailnet (diagnostics: shows the DERP region in use). */
export async function ping(addr: string): Promise<PingResult> {
  return requireNetwork().ping(addr);
}

/** One ICMP echo to any IP (v4 or v6) through the tailnet (exit node, subnet routes); ttl 0 = default. */
export async function icmpEcho(ip: string, ttl: number, timeoutMs: number, seq: number): Promise<ProbeResult> {
  return requireNetwork().icmpEcho(ip, ttl, timeoutMs, seq);
}

/** One UDP probe with a hop limit, for traceroute: what answered. */
export async function udpProbe(ip: string, port: number, ttl: number, timeoutMs: number): Promise<ProbeResult> {
  return requireNetwork().udpProbe(ip, port, ttl, timeoutMs);
}

/** A connected UDP socket: each write is one datagram, each read one datagram. */
export async function dialUdp(host: string, port: number): Promise<JsSocket> {
  const addr = hostPort(host, port);
  try {
    return new TailscaleSocket(await requireNetwork().dialUDP(addr));
  } catch (e) {
    throw mapDialError(e, addr);
  }
}

function hostPort(host: string, port: number): string {
  return host.includes(":") && !host.startsWith("[") ? `[${host}]:${port}` : `${host}:${port}`;
}

/**
 * Listens on the page's own tailnet address (port 0 = any free port) and
 * hands each accepted connection over as a JsSocket. For Settings › Network
 * debug › netcat. Resolves with the bound port and a close().
 */
export async function listen(port: number, onConnection: (sock: JsSocket) => void): Promise<{ port: number; close(): void }> {
  const net = requireNetwork();
  const listener = await net.listenTCP(port, (conn) => onConnection(new TailscaleSocket(conn)));
  return { port: listener.port, close: () => listener.close() };
}

// --- dialer -------------------------------------------------------------------

function dialError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

/** Maps Go/gVisor dial errors to siw-net's codes. */
function mapDialError(e: unknown, addr: string): Error {
  const msg = errorMessage(e);
  let code = "transport";
  if (/refused/i.test(msg)) code = "refused";
  else if (/timed? ?out|timeout|deadline/i.test(msg)) code = "timeout";
  else if (/no route|unreachable|no (matching )?peer|not found|unknown destination/i.test(msg)) code = "unreachable";
  return dialError(code, `${addr}: ${msg}`);
}

class TailscaleSocket implements JsSocket {
  private queue: Uint8Array[] = [];
  private waiting: Array<{ resolve: (chunk: Uint8Array | undefined) => void; reject: (e: Error) => void }> = [];
  private closed = false;
  /** Why the peer ended the connection, if it failed (a reset, a refused port). */
  private endError: Error | null = null;

  constructor(private conn: Connection) {
    live.add(this);
    conn.onData((data) => this.push(data));
    conn.onClose((error) => this.end(error));
  }

  /** Ends it from our side with `err`: pending and later reads and writes get it. */
  fail(err: Error): void {
    if (this.closed && this.endError) return;
    live.delete(this);
    this.endError = err;
    this.closed = true;
    try {
      this.conn.close();
    } catch {
      // Already closed on the Go side.
    }
    for (const w of this.waiting.splice(0)) w.reject(err);
  }

  private push(chunk: Uint8Array): void {
    if (this.closed || chunk.length === 0) return;
    const w = this.waiting.shift();
    if (w) w.resolve(chunk);
    else this.queue.push(chunk);
  }

  private end(error: string | null): void {
    live.delete(this);
    if (this.endError) return; // we ended it first
    if (error) this.endError = dialError(/refused/i.test(error) ? "refused" : /reset/i.test(error) ? "reset" : "transport", error);
    this.closed = true;
    for (const w of this.waiting.splice(0)) {
      if (this.endError) w.reject(this.endError);
      else w.resolve(undefined);
    }
  }

  read(): Promise<Uint8Array | undefined> {
    const chunk = this.queue.shift();
    if (chunk) return Promise.resolve(chunk);
    if (this.closed) return this.endError ? Promise.reject(this.endError) : Promise.resolve(undefined);
    return new Promise((resolve, reject) => this.waiting.push({ resolve, reject }));
  }

  async write(chunk: Uint8Array): Promise<void> {
    if (this.closed) throw this.endError ?? dialError("transport", "socket closed");
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stalled = new Promise<never>((_, reject) => {
      timer = setTimeout(
        () => reject(dialError("timeout", `nothing could be sent for ${WRITE_STALL_MS / 1000} s: the connection is gone`)),
        WRITE_STALL_MS,
      );
    });
    try {
      await Promise.race([this.conn.write(chunk), stalled]);
    } catch (e) {
      const err = (e as { code?: string }).code ? (e as Error) : dialError("transport", errorMessage(e));
      this.fail(this.endError ?? err);
      throw this.endError ?? err;
    } finally {
      clearTimeout(timer);
    }
  }

  close(): void {
    live.delete(this);
    this.closed = true;
    try {
      this.conn.close();
    } catch {
      // Already closed on the Go side.
    }
    for (const w of this.waiting.splice(0)) w.resolve(undefined);
  }
}

/** Default dial timeout: gVisor itself retries a SYN for about two minutes. */
const DIAL_TIMEOUT_MS = 15_000;

/** A JsDialer over the tailnet. `initTailscale` must have resolved. */
export function tailscaleDialer(opts: { timeoutMs?: number } = {}): JsDialer {
  const timeoutMs = opts.timeoutMs ?? DIAL_TIMEOUT_MS;
  return {
    dial(host: string, port: number): Promise<JsSocket> {
      const addr = hostPort(host, port);
      let net: TailscaleNetwork;
      try {
        net = requireNetwork();
      } catch (e) {
        return Promise.reject(e);
      }
      // Fail now, not after the timeout, when the node the dial needs is off.
      let problem: string | null = null;
      try {
        problem = routeProblem(host, net.peers(), subnetRoutes(net.getRoutes()), {
          id: net.getPrefs().exitNodeId,
          nodes: net.listExitNodes(),
        });
      } catch {
        // Can't tell: just dial.
      }
      if (problem) return Promise.reject(dialError("unreachable", `${addr}: ${problem}`));
      return new Promise<JsSocket>((resolve, reject) => {
        let settled = false;
        const giveUp = (e: Error) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          dialing.delete(giveUp);
          reject(e);
        };
        dialing.add(giveUp);
        const timer = setTimeout(() => giveUp(dialError("timeout", `${addr}: no answer in ${Math.round(timeoutMs / 1000)} s`)), timeoutMs);
        net.dialTCP(addr).then(
          (conn) => {
            if (settled) {
              conn.close();
              return;
            }
            settled = true;
            clearTimeout(timer);
            dialing.delete(giveUp);
            resolve(new TailscaleSocket(conn));
          },
          (e) => giveUp(mapDialError(e, addr)),
        );
      });
    },
  };
}

// --- node state storage ---------------------------------------------------------

/** Where the Worker keeps tailscale-web's node state by default. */
export const NODE_STATE_DB = "siw-tailscale";

export interface NodeStateStorage extends StorageAdapter {
  /** All keys and values (for StateV1.connection.tailscale.nodeState / export). */
  snapshot(): Record<string, string>;
  /** Waits for pending IndexedDB writes. */
  flush(): Promise<void>;
  /** Forgets the node (log out): the next init starts a fresh login. */
  clear(): Promise<void>;
  /** "memory": IndexedDB was not used (asked for, or failed to open). */
  readonly backend: "indexeddb" | "memory";
}

/**
 * tailscale-web's StorageAdapter is synchronous, IndexedDB is not: the whole
 * store is loaded into memory first, and writes go back in the background.
 *
 * - `dbName`: IndexedDB database; `null` keeps it in memory only. Use `null`
 *   when the vault encrypts StateV1 and `onChange` mirrors the state there,
 *   so the node key is not also kept in plain form.
 * - `initial`: seed values (StateV1.connection.tailscale.nodeState, e.g. after
 *   an import); they replace what IndexedDB holds for the same keys.
 * - `onChange`: called with the full map after each change.
 */
export async function openNodeStateStorage(
  opts: { dbName?: string | null; initial?: Record<string, string>; onChange?: (state: Record<string, string>) => void } = {},
): Promise<NodeStateStorage> {
  const map = new Map<string, string>();
  let kv: KvStore | null = null;
  if (opts.dbName !== null) {
    try {
      kv = await openKv(opts.dbName ?? NODE_STATE_DB);
      for (const [k, v] of await kv.entries<unknown>()) if (typeof v === "string") map.set(k, v);
    } catch {
      kv = null;
    }
  }
  let chain: Promise<void> = Promise.resolve();
  const persist = (fn: (kv: KvStore) => Promise<void>) => {
    if (!kv) return;
    const store = kv;
    chain = chain.then(() => fn(store)).catch((e) => console.warn("tailscale node state write failed", e));
  };
  for (const [k, v] of Object.entries(opts.initial ?? {})) {
    if (typeof v !== "string" || map.get(k) === v) continue;
    map.set(k, v);
    persist((s) => s.put(k, v));
  }
  const snapshot = () => Object.fromEntries(map);
  return {
    backend: kv ? "indexeddb" : "memory",
    get: (key) => map.get(key) ?? null,
    set: (key, value) => {
      if (map.get(key) === value) return;
      map.set(key, value);
      persist((s) => s.put(key, value));
      opts.onChange?.(snapshot());
    },
    snapshot,
    flush: () => chain,
    clear: async () => {
      map.clear();
      persist((s) => s.clear());
      await chain;
      opts.onChange?.({});
    },
  };
}
