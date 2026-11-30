// Mode A (docs/architecture.md section 4.2): the page joins the tailnet itself
// with tailscale-web (Go's tailscale compiled to WASM; npm tailscale-web,
// MIT) and dials the iPhone through it. Runs inside the engine Worker.
//
// Why the Worker works: the package's JS glue (Go's wasm_exec.js) only needs
// globalThis, fetch, WebAssembly, crypto.getRandomValues, performance,
// TextEncoder/TextDecoder and timers. The Go side talks to the control server
// and DERP over the WebSocket API (available in Workers). The two things a
// Worker lacks are handled:
// - localStorage: tailscale-web then falls back to memory, so we always pass
//   a storage adapter (openNodeStateStorage below, backed by IndexedDB).
// - RTCPeerConnection: the published WASM links an experimental WebRTC path
//   (from the author's tailscale fork). pion recovers the missing-API panic
//   and the node stays on DERP, which is the only path a browser has anyway
//   unless the peer runs that fork.
//
// Limits of tailscale-web 0.1.18's Connection API, and what we do about them:
// - write() is fire-and-forget (Go starts a goroutine per call) with no
//   completion or backpressure. Two writes blocked at once in gVisor could
//   interleave. We pace writes: bytes handed to Go may run at most
//   WRITE_WINDOW ahead of what has left the browser on the DERP WebSockets
//   (measured by wrapping WebSocket.send and reading bufferedAmount).
// - There is no end-of-stream or error callback: when the peer closes, reads
//   just stop. Callers need their own timeouts (idevice has them).
// The module loads tailscale-web lazily: its ~35 MB WASM is fetched only
// when Mode A starts.

import type { JsDialer, JsSocket } from "../engine-pkg/siw_engine";
import type { Connection, ExitNode, PingResult, StorageAdapter } from "tailscale-web";
import { openKv, type KvStore } from "../state/idb";
import type { NetworkPeer, SubnetRoute } from "../engine-client/protocol";
import { subnetRoutes, tailnetPeers } from "./tailnet-peers";

export type { ExitNode, PingResult, StorageAdapter };

type TailscaleNetwork = (typeof import("tailscale-web"))["network"];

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
  /** `tailscale status`-style text, one line per node. */
  text: string;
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

// --- write pacing -------------------------------------------------------------

/** Most app bytes handed to Go that may not have left the browser yet. */
const WRITE_WINDOW = 256 * 1024;
/** Each write to Go is at most this big. */
const WRITE_SLICE = 16 * 1024;
/** App payload per DERP wire byte for full-size packets (IP/TCP, WireGuard, DERP framing). */
const PAYLOAD_RATIO = 0.9;
const PACE_POLL_MS = 10;
/** No drain at all for this long: stop trusting the estimate rather than stall forever. */
const PACE_STALL_MS = 15_000;

/** Counts bytes sent on DERP WebSockets and how many have left the browser. */
class WireMeter {
  private live = new Map<WebSocket, number>();
  private closedBytes = 0;
  /** DERP sockets ever seen; 0 means the estimate has nothing to go on. */
  seen = 0;

  track(ws: WebSocket): void {
    this.live.set(ws, 0);
    this.seen++;
    ws.addEventListener("close", () => {
      // Whatever was still buffered is lost with the socket; count it as gone.
      this.closedBytes += this.live.get(ws) ?? 0;
      this.live.delete(ws);
    });
  }

  sent(ws: WebSocket, n: number): void {
    const cur = this.live.get(ws);
    if (cur !== undefined) this.live.set(ws, cur + n);
  }

  drained(): number {
    let d = this.closedBytes;
    for (const [ws, sent] of this.live) d += Math.max(0, sent - ws.bufferedAmount);
    return d;
  }
}

const meter = new WireMeter();

function byteLength(data: unknown): number {
  if (typeof data === "string") return new TextEncoder().encode(data).length;
  if (data instanceof Blob) return data.size;
  if (ArrayBuffer.isView(data)) return data.byteLength;
  if (data instanceof ArrayBuffer) return data.byteLength;
  return 0;
}

/** tailscale's DERP-over-WebSocket: path /derp, subprotocol "derp". */
function isDerp(url: string | URL, protocols?: string | string[]): boolean {
  if (protocols === "derp" || (Array.isArray(protocols) && protocols.includes("derp"))) return true;
  try {
    return new URL(String(url)).pathname.startsWith("/derp");
  } catch {
    return false;
  }
}

/** Wraps WebSocket before Go creates any, to meter DERP traffic. */
function installWebSocketTap(): void {
  const g = globalThis as { WebSocket?: typeof WebSocket & { __siwTap?: boolean } };
  const Native = g.WebSocket;
  if (!Native || Native.__siwTap) return;
  class MeteredWebSocket extends Native {
    static __siwTap = true;
    private derp: boolean;
    constructor(url: string | URL, protocols?: string | string[]) {
      super(url, protocols);
      this.derp = isDerp(url, protocols);
      if (this.derp) meter.track(this);
    }
    override send(data: string | ArrayBufferLike | Blob | ArrayBufferView): void {
      super.send(data as never);
      if (this.derp) meter.sent(this, byteLength(data));
    }
  }
  g.WebSocket = MeteredWebSocket;
}

class Pacer {
  private appOut = 0;
  private appDrained = 0;
  private lastWire = 0;
  private lastProgress = Date.now();

  private update(): void {
    const wire = meter.drained();
    const delta = wire - this.lastWire;
    this.lastWire = wire;
    if (delta > 0) {
      this.lastProgress = Date.now();
      // Clamp: idle traffic (keepalives, ACKs) must not build up credit.
      this.appDrained = Math.min(this.appOut, this.appDrained + delta * PAYLOAD_RATIO);
    }
  }

  async reserve(n: number): Promise<void> {
    for (;;) {
      this.update();
      const outstanding = this.appOut - this.appDrained;
      if (meter.seen === 0 || outstanding === 0 || outstanding + n <= WRITE_WINDOW) break;
      if (Date.now() - this.lastProgress > PACE_STALL_MS) {
        // Nothing left the browser for a long time: the estimate is off (or the
        // link is dead, in which case the caller's timeout fires). Reset it.
        this.appDrained = this.appOut;
        this.lastProgress = Date.now();
        break;
      }
      await new Promise((r) => setTimeout(r, PACE_POLL_MS));
    }
    if (this.appOut === this.appDrained) this.lastProgress = Date.now();
    this.appOut += n;
  }

  /** Returns a reservation that was not written after all. */
  release(n: number): void {
    this.appOut -= n;
    this.appDrained = Math.min(this.appDrained, this.appOut);
  }
}

const pacer = new Pacer();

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
    installWebSocketTap();
    const mod = await import("tailscale-web");
    installLogTap();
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
  if (!network) throw Object.assign(new Error("Tailscale is not running"), { code: "transport" });
  return network;
}

export function status(): TailscaleStatus {
  if (!network) return { ...state, exitNodeId: "", acceptRoutes: false, text: "" };
  const prefs = network.getPrefs();
  return {
    ...state,
    ipv4: network.localIPv4() || state.ipv4,
    ipv6: network.localIPv6() || state.ipv6,
    exitNodeId: prefs.exitNodeId,
    acceptRoutes: prefs.acceptRoutes,
    text: network.status(),
  };
}

/** The tailnet's other nodes with their 100.x, OS and state. Empty before the node runs. */
export function listPeers(): NetworkPeer[] {
  if (!network) return [];
  return tailnetPeers(network.getRoutes(), network.status(), [network.localIPv4(), network.localIPv6()]);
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
  private waiting: Array<(chunk: Uint8Array | undefined) => void> = [];
  private closed = false;
  private writes: Promise<void> = Promise.resolve();

  constructor(private conn: Connection) {
    // Register at once: tailscale-web drops data that arrives before onData.
    conn.onData((data) => this.push(data));
  }

  private push(chunk: Uint8Array): void {
    if (this.closed || chunk.length === 0) return;
    const resolve = this.waiting.shift();
    if (resolve) resolve(chunk);
    else this.queue.push(chunk);
  }

  read(): Promise<Uint8Array | undefined> {
    const chunk = this.queue.shift();
    if (chunk) return Promise.resolve(chunk);
    if (this.closed) return Promise.resolve(undefined);
    return new Promise((resolve) => this.waiting.push(resolve));
  }

  write(chunk: Uint8Array): Promise<void> {
    // One write at a time, in order.
    const p = this.writes.then(() => this.writeNow(chunk));
    this.writes = p.catch(() => {});
    return p;
  }

  private async writeNow(chunk: Uint8Array): Promise<void> {
    for (let off = 0; off < chunk.length; off += WRITE_SLICE) {
      const slice = chunk.subarray(off, Math.min(chunk.length, off + WRITE_SLICE));
      if (this.closed) throw dialError("transport", "socket closed");
      await pacer.reserve(slice.length);
      if (this.closed) {
        pacer.release(slice.length);
        throw dialError("transport", "socket closed");
      }
      // Go copies the bytes before write() returns, so a view is fine.
      this.conn.write(slice);
    }
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    try {
      this.conn.close();
    } catch {
      // Already closed on the Go side.
    }
    for (const resolve of this.waiting.splice(0)) resolve(undefined);
  }
}

/** Default dial timeout: gVisor itself retries a SYN for about two minutes. */
const DIAL_TIMEOUT_MS = 15_000;

/** A JsDialer over the tailnet. `initTailscale` must have resolved. */
export function tailscaleDialer(opts: { timeoutMs?: number } = {}): JsDialer {
  const timeoutMs = opts.timeoutMs ?? DIAL_TIMEOUT_MS;
  return {
    dial(host: string, port: number): Promise<JsSocket> {
      const addr = host.includes(":") && !host.startsWith("[") ? `[${host}]:${port}` : `${host}:${port}`;
      let net: TailscaleNetwork;
      try {
        net = requireNetwork();
      } catch (e) {
        return Promise.reject(e);
      }
      return new Promise<JsSocket>((resolve, reject) => {
        let settled = false;
        const timer = setTimeout(() => {
          if (settled) return;
          settled = true;
          reject(dialError("timeout", `${addr}: no answer in ${Math.round(timeoutMs / 1000)} s`));
        }, timeoutMs);
        net.dialTCP(addr).then(
          (conn) => {
            if (settled) {
              conn.close();
              return;
            }
            settled = true;
            clearTimeout(timer);
            resolve(new TailscaleSocket(conn));
          },
          (e) => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            reject(mapDialError(e, addr));
          },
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
