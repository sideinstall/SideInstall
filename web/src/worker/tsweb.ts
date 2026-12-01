// Loads our build of tailscale-web (third_party/tailscale-web, MIT; built
// by scripts/build-tailscale.sh into ../tailscale-pkg) and gives it a typed
// API. It replaces the npm package's thin wrapper and adds what our build
// adds: dialUDP, peers, icmpEcho and udpProbe; write() returning a Promise
// (in order); onClose on connections.

import "../tailscale-pkg/wasm_exec.js";
import type { ProbeResult } from "../engine-client/protocol";

export type { ProbeResult };

// gVisor reads process.pid; a Worker has no process.
(() => {
  const g = globalThis as Record<string, unknown>;
  const k = "pro" + "cess";
  const proc = (g[k] ??= { pid: 1 }) as { pid?: number };
  if (proc.pid == null) proc.pid = 1;
})();

let ready: Promise<void> | null = null;
const exitListeners = new Set<() => void>();

/**
 * Called when the Go program stops (a panic, or its main returning): from
 * then on nothing it started answers, so whatever waits on it must fail.
 * The next init loads it again.
 */
export function onExit(fn: () => void): () => void {
  exitListeners.add(fn);
  return () => exitListeners.delete(fn);
}

function ensureWasm(): Promise<void> {
  ready ??= (async () => {
    const Go = (globalThis as unknown as { Go: new () => { importObject: WebAssembly.Imports; run(i: WebAssembly.Instance): Promise<void> } })
      .Go;
    const go = new Go();
    const url = new URL("../tailscale-pkg/main.wasm", import.meta.url);
    const { instance } = await WebAssembly.instantiateStreaming(fetch(url), go.importObject);
    void Promise.resolve(go.run(instance)).finally(() => {
      ready = null;
      for (const fn of [...exitListeners]) fn();
    });
  })();
  return ready;
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
function api(): any {
  return (globalThis as Record<string, unknown>).__tailscaleWeb;
}

export interface StorageAdapter {
  get(key: string): string | null;
  set(key: string, value: string): void;
}

export interface InitOptions {
  hostname?: string;
  storage?: StorageAdapter | null;
  controlUrl?: string;
  onAuthRequired?: (url: string) => void;
  onAuthComplete?: () => void;
}

export interface PingResult {
  alive: boolean;
  rttMs: number;
  nodeName: string;
  nodeIP: string;
  endpoint: string;
  derpRegionCode: string;
  err: string;
}

export interface ExitNode {
  id: string;
  hostName: string;
  dnsName: string;
  tailscaleIP: string;
  active: boolean;
  online: boolean;
}

export interface Prefs {
  acceptRoutes: boolean;
  exitNodeId: string;
}

export interface Route {
  prefix: string;
  via: string;
  isPrimary: boolean;
  isExitRoute: boolean;
}

/** A TCP connection, or a connected UDP socket (one datagram per write and per onData). */
export interface Connection {
  onData(handler: (data: Uint8Array) => void): void;
  /** Once, when reading ends: null for a clean end, else why (a reset, a refused port). */
  onClose(handler: (error: string | null) => void): void;
  /** Resolves once written; writes happen in call order. */
  write(data: Uint8Array): Promise<void>;
  close(): void;
}

export interface Listener {
  port: number;
  close(): void;
}

/** One tailnet peer, as our build's peers() reports it. */
export interface PeerInfo {
  id: string;
  hostName: string;
  /** MagicDNS name (ends with a dot). */
  dnsName: string;
  os: string;
  ips: string[];
  primaryRoutes: string[];
  online: boolean;
  active: boolean;
  exitNode: boolean;
  exitNodeOption: boolean;
  curAddr: string;
  relay: string;
}


export const network = {
  async init(options: InitOptions): Promise<void> {
    await ensureWasm();
    return api().init(options);
  },
  ping(addr: string): Promise<PingResult> {
    return api().ping(addr);
  },
  dialTCP(addr: string): Promise<Connection> {
    return api().dialTCP(addr);
  },
  dialUDP(addr: string): Promise<Connection> {
    return api().dialUDP(addr);
  },
  listenTCP(port: number, onConnection: (conn: Connection) => void): Promise<Listener> {
    return api().listenTCP(port, onConnection);
  },
  localIPv4(): string {
    return api().localIPv4();
  },
  localIPv6(): string {
    return api().localIPv6();
  },
  getPrefs(): Prefs {
    return api().getPrefs();
  },
  setAcceptRoutes(accept: boolean): Promise<void> {
    return api().setAcceptRoutes(accept);
  },
  listExitNodes(): ExitNode[] {
    return Array.from(api().listExitNodes() as ArrayLike<ExitNode>);
  },
  setExitNode(id = ""): Promise<void> {
    return api().setExitNode(id);
  },
  getRoutes(): Route[] {
    return Array.from(api().getRoutes() as ArrayLike<Route>);
  },
  peers(): PeerInfo[] {
    return JSON.parse(api().peers()) as PeerInfo[];
  },
  /** One ICMP echo to an IP (v4 or v6); ttl 0 = default hop limit. */
  async icmpEcho(ip: string, ttl: number, timeoutMs: number, seq: number): Promise<ProbeResult> {
    return JSON.parse(await api().icmpEcho(ip, ttl, timeoutMs, seq)) as ProbeResult;
  },
  /** One UDP probe with a hop limit: what came back (traceroute). */
  async udpProbe(ip: string, port: number, ttl: number, timeoutMs: number): Promise<ProbeResult> {
    return JSON.parse(await api().udpProbe(ip, port, ttl, timeoutMs)) as ProbeResult;
  },
};
