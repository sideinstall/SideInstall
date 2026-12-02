// JsDialer over the Wisp protocol: every TCP connection is a stream
// multiplexed over one shared transport to a Wisp server, such as wispproxy
// (sideinstall/WISPProxy). https://github.com/MercuryWorkshop/wisp-protocol
//
// Transports: a WebSocket (ws:// or wss://), or a message channel (a WebRTC
// data channel the main thread opened, handed over as a MessagePort; the
// relay's --rtc entry). Packets are one message each: a type byte, a
// little-endian u32 stream ID and the payload.
//
// Wisp v2 when the server speaks it (its INFO comes first). Then this dialer
// also takes the relay's socket extension (0xF0, WISPProxy's
// docs/sockets.md): TCP listeners, unconnected UDP sockets and the host's
// interfaces, each allowed or refused by the relay's rules; and its
// information extension (0xF1): the hosts it can reach (PEERS) and how it is
// set up (STATUS). The page asks a relay nothing over HTTP, so a WebRTC
// connection does all a WebSocket does.
//
// Wisp v1 has no "connected" packet, so a dial resolves on the first sign of
// life: the stream's first CONTINUE or DATA. wispproxy (and v2 servers with
// the stream-open confirmation extension) send a CONTINUE once the TCP
// connection is up. Once this dialer has seen a server do that, later dials
// on the same connection wait for it (so "refused" and "timeout" reject the
// dial); until then, and for servers that don't, a dial resolves after a short
// grace period and a later failure shows up as a rejected read().
//
// Written with erasable TypeScript only (no enums, no parameter properties),
// so Node can run it with type stripping (WISPProxy's interop/interop.mts).

import type { JsDialer, JsSocket } from "../engine-pkg/siw_engine";

const CONNECT = 0x01;
const DATA = 0x02;
const CONTINUE = 0x03;
const CLOSE = 0x04;
const INFO = 0x05;

const STREAM_TCP = 0x01;
const REASON_VOLUNTARY = 0x02;

/** Wisp v2 extensions this dialer takes up. */
const EXT_STREAM_OPEN_CONFIRM = 0x05;
const EXT_SOCKETS = 0xf0;
const SOCKETS_VERSION = 1;
const EXT_INFO = 0xf1;
const INFO_VERSION = 1;

/** The socket extension's stream types and packets. */
const STREAM_LISTEN = 0xf1;
const STREAM_UDP = 0xf2;
const BOUND = 0xf1;
const ACCEPT = 0xf2;
const SOCKOPT = 0xf3;
const INTERFACES = 0xf4;
const PEERS = 0xf5;
const STATUS = 0xf6;
/** Stream IDs from here up are the server's (accepted connections). */
const SERVER_IDS = 0x80000000;

/** SOCKOPT options. */
export const OPT_MULTICAST_IF = 0x01;
export const OPT_MULTICAST_TTL = 0x02;
export const OPT_JOIN_GROUP = 0x03;
export const OPT_MULTICAST_LOOP = 0x04;

/** CLOSE reasons that map to a dial error code; anything else is "transport". */
const REASON_CODES: Record<number, string> = {
  0x42: "unreachable",
  0x43: "timeout",
  0x44: "refused",
  0x47: "timeout",
  0x48: "blocked",
  0x49: "throttled",
};

const REASON_TEXT: Record<number, string> = {
  0x01: "closed (unspecified)",
  0x02: "closed",
  0x03: "network error",
  0x41: "invalid destination",
  0x42: "destination unreachable",
  0x43: "connect timed out",
  0x44: "connection refused",
  0x47: "data transfer timed out",
  0x48: "blocked by the relay's policy",
  0x49: "throttled by the relay",
};

/** Largest DATA payload sent in one packet. */
const MAX_PAYLOAD = 64 * 1024;
/** Writes wait while this much is still queued in the transport. */
const MAX_BUFFERED = 4 * 1024 * 1024;

export interface WispDialerOptions {
  /**
   * How long a dial waits for the server to show the stream is up, while it
   * isn't known whether the server says so at all. Default 1000 ms.
   */
  connectGraceMs?: number;
  /**
   * Upper bound on a dial once the server is known to confirm connects; the
   * relay's own connect timeout normally answers first. Default 30000 ms.
   */
  connectTimeoutMs?: number;
  /** Time allowed to open the transport and finish the handshake. Default 10000 ms. */
  openTimeoutMs?: number;
}

interface Settings {
  connectGraceMs: number;
  connectTimeoutMs: number;
  openTimeoutMs: number;
}

function dialError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

function reasonText(reason: number): string {
  return REASON_TEXT[reason] ?? `reason 0x${reason.toString(16).padStart(2, "0")}`;
}

function packet(type: number, id: number, payload: Uint8Array): Uint8Array {
  const out = new Uint8Array(5 + payload.length);
  out[0] = type;
  new DataView(out.buffer).setUint32(1, id, true);
  out.set(payload, 5);
  return out;
}

/** CONNECT's payload: stream type, port, host. */
function connectPayload(type: number, host: string, port: number): Uint8Array {
  const hostBytes = new TextEncoder().encode(host);
  const payload = new Uint8Array(3 + hostBytes.length);
  payload[0] = type;
  new DataView(payload.buffer).setUint16(1, port, true);
  payload.set(hostBytes, 3);
  return payload;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// ---------------------------------------------------------------- transports

/** What carries the packets: one message per packet, in order. */
export interface WispTransport {
  send(bytes: Uint8Array): void;
  /** Bytes queued and not sent yet (0 when the transport can't tell). */
  buffered(): number;
  close(): void;
  onmessage: (data: ArrayBuffer) => void;
  onclose: (why: string) => void;
}

/** A WebSocket; it asks for a subprotocol, which is how wispproxy offers Wisp v2. */
export function webSocketTransport(url: string): WispTransport {
  const ws = new WebSocket(url, ["wisp-v2"]);
  ws.binaryType = "arraybuffer";
  const t: WispTransport = {
    send(bytes) {
      if (ws.readyState !== WebSocket.OPEN) throw dialError("transport", "relay connection closed");
      ws.send(bytes);
    },
    buffered: () => ws.bufferedAmount,
    close: () => ws.close(),
    onmessage: () => {},
    onclose: () => {},
  };
  ws.onmessage = (ev) => {
    if (ev.data instanceof ArrayBuffer) t.onmessage(ev.data);
  };
  ws.onclose = (ev) => t.onclose(`connection to the relay closed (code ${ev.code}${ev.reason ? `: ${ev.reason}` : ""})`);
  // An error event is always followed by close.
  ws.onerror = () => {};
  return t;
}

/**
 * A MessagePort to a data channel on the main thread (lib/relay-rtc.ts):
 * ArrayBuffers both ways, null for the end. The main thread paces the
 * channel itself.
 */
export function portTransport(port: MessagePort): WispTransport {
  let open = true;
  const t: WispTransport = {
    send(bytes) {
      if (!open) throw dialError("transport", "relay connection closed");
      const own = bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength ? bytes : bytes.slice();
      port.postMessage(own.buffer, [own.buffer as ArrayBuffer]);
    },
    buffered: () => 0,
    close() {
      if (!open) return;
      open = false;
      port.postMessage(null);
      port.close();
    },
    onmessage: () => {},
    onclose: () => {},
  };
  port.onmessage = (ev) => {
    if (ev.data === null) {
      if (!open) return;
      open = false;
      port.close();
      t.onclose("the WebRTC connection to the relay closed");
    } else if (ev.data instanceof ArrayBuffer) {
      t.onmessage(ev.data);
    }
  };
  return t;
}

// ---------------------------------------------------------------- connection

/** A stream's side of the connection's dispatch. */
interface Stream {
  onData(payload: Uint8Array): void;
  onContinue(remaining: number): void;
  onClose(reason: number): void;
  onTransportFailure(err: Error): void;
  onBound?(payload: Uint8Array): void;
  onAccept?(payload: Uint8Array): void;
}

/** One of the relay host's network interfaces (INTERFACES). */
export interface WispInterface {
  name: string;
  index: number;
  /** Up, multicast, not a tunnel, with a private IPv4: the LAN. */
  lan: boolean;
  /** "address/prefix". */
  addrs: string[];
  /** This connection came in on this interface's address. */
  arrived?: boolean;
}

/** A host the relay can reach (PEERS). */
export interface WispPeer {
  ip: string;
  name: string;
  os: string;
  online: boolean;
  /** With two sources: "tailnet" or "lan". */
  via?: string;
}

/** PEERS: where the list came from, the hosts, and why it's empty if it failed. */
export interface WispPeers {
  source: string;
  peers: WispPeer[];
  error?: string;
}

/** STATUS: how the relay is set up ("pairing": it lets a page pair, nothing more). */
export interface WispStatus {
  name?: string;
  version?: string;
  outbound?: "pair" | "sign" | "full" | "custom" | string;
  inbound?: "self" | "lan" | "custom" | string;
  mode?: string;
  lan?: boolean;
  exit?: { kind: string; node?: string; online?: boolean };
  /** This session's two ends: the relay's address it came in on, and the page's (WISPProxy 0.3). */
  session?: { relay_ip?: string; peer_ip?: string };
  [key: string]: unknown;
}

/** One transport to the Wisp server and the streams on it. */
class WispConnection {
  readonly ready: Promise<void>;
  /** Packets each stream may send before its first CONTINUE (from the server's stream-0 CONTINUE). */
  bufferSize = 0;
  /** Whether the server sends a CONTINUE once a stream is up; undefined until seen. */
  acksConnect: boolean | undefined = undefined;
  /** Wisp v2 with the socket extension on both sides. */
  sockets = false;
  /** Wisp v2 with the information extension on both sides. */
  info = false;
  closed = false;

  private transport: WispTransport;
  private label: string;
  private streams = new Map<number, Stream>();
  private nextId = 1;
  private settings: Settings;
  private failure: Error | undefined;
  private failReady: (err: Error) => void = () => {};
  /** Requests on stream 0 waiting for their answer, by packet type, in order. */
  private waiters = new Map<number, Array<{ resolve: (v: unknown) => void; reject: (e: Error) => void }>>();

  constructor(transport: WispTransport, label: string, settings: Settings) {
    this.transport = transport;
    this.label = label;
    this.settings = settings;
    let resolveReady: () => void = () => {};
    this.ready = new Promise<void>((resolve, reject) => {
      resolveReady = resolve;
      this.failReady = reject;
    });
    this.ready.catch(() => {}); // failures reach whoever awaits it

    const openTimer = setTimeout(() => {
      this.fail(dialError("transport", `no Wisp handshake from ${label} within ${settings.openTimeoutMs} ms`));
      transport.close();
    }, settings.openTimeoutMs);

    transport.onmessage = (data) => {
      if (data.byteLength < 5) return;
      const bytes = new Uint8Array(data);
      const view = new DataView(data);
      const type = bytes[0];
      const id = view.getUint32(1, true);
      const payload = bytes.subarray(5);

      if (id === 0) {
        if (type === INFO) {
          this.onInfo(payload);
        } else if (type === CONTINUE && payload.length >= 4) {
          this.bufferSize = view.getUint32(5, true);
          clearTimeout(openTimer);
          resolveReady();
        } else if (type === INTERFACES || type === PEERS || type === STATUS) {
          this.onAnswer(type, payload);
        } else if (type === CLOSE) {
          this.fail(dialError("transport", `the relay closed the connection: ${reasonText(payload[0] ?? 0)}`));
          transport.close();
        }
        return;
      }
      const stream = this.streams.get(id);
      if (!stream) {
        // An ACCEPT racing the listener's CLOSE: nobody takes that connection.
        if (type === ACCEPT && payload.length >= 4) {
          const accepted = new DataView(payload.buffer, payload.byteOffset, 4).getUint32(0, true);
          try {
            this.send(packet(CLOSE, accepted, Uint8Array.of(REASON_VOLUNTARY)));
          } catch {
            // the connection is gone anyway
          }
        }
        return;
      }
      if (type === DATA) stream.onData(payload);
      else if (type === CONTINUE && payload.length >= 4) stream.onContinue(view.getUint32(5, true));
      else if (type === CLOSE) stream.onClose(payload[0] ?? 0x01);
      else if (type === BOUND) stream.onBound?.(payload);
      else if (type === ACCEPT) stream.onAccept?.(payload);
    };
    transport.onclose = (why) => {
      clearTimeout(openTimer);
      this.fail(dialError("transport", why));
    };
  }

  /** The server's INFO: answer with the extensions both sides take up. */
  private onInfo(payload: Uint8Array) {
    if (payload.length < 2) return;
    const offered = new Map<number, Uint8Array>();
    for (let off = 2; off + 5 <= payload.length; ) {
      const id = payload[off];
      const len = new DataView(payload.buffer, payload.byteOffset + off + 1, 4).getUint32(0, true);
      offered.set(id, payload.subarray(off + 5, off + 5 + len));
      off += 5 + len;
    }
    const ours: Array<[number, Uint8Array]> = [];
    if (offered.has(EXT_STREAM_OPEN_CONFIRM)) {
      ours.push([EXT_STREAM_OPEN_CONFIRM, new Uint8Array(0)]);
      this.acksConnect = true;
    }
    const sockets = offered.get(EXT_SOCKETS);
    if (sockets && sockets.length >= 1 && sockets[0] >= SOCKETS_VERSION) {
      ours.push([EXT_SOCKETS, Uint8Array.of(SOCKETS_VERSION)]);
      this.sockets = true;
    }
    const infoExt = offered.get(EXT_INFO);
    if (infoExt && infoExt.length >= 1 && infoExt[0] >= INFO_VERSION) {
      ours.push([EXT_INFO, Uint8Array.of(INFO_VERSION)]);
      this.info = true;
    }
    const size = ours.reduce((n, [, d]) => n + 5 + d.length, 2);
    const info = new Uint8Array(size);
    info[0] = 2;
    info[1] = 0;
    let off = 2;
    for (const [id, d] of ours) {
      info[off] = id;
      new DataView(info.buffer).setUint32(off + 1, d.length, true);
      info.set(d, off + 5);
      off += 5 + d.length;
    }
    try {
      this.send(packet(INFO, 0, info));
    } catch {
      // the close that follows says why
    }
  }

  /** A JSON answer on stream 0 to the oldest request of its type. */
  private onAnswer(type: number, payload: Uint8Array) {
    const waiter = this.waiters.get(type)?.shift();
    if (!waiter) return;
    try {
      waiter.resolve(JSON.parse(new TextDecoder().decode(payload)));
    } catch (e) {
      waiter.reject(dialError("transport", `the relay's answer isn't JSON: ${String(e)}`));
    }
  }

  /** Sends an empty request of `type` on stream 0 and waits for its JSON answer. */
  private ask(type: number): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const queue = this.waiters.get(type) ?? [];
      this.waiters.set(type, queue);
      const waiter = { resolve, reject };
      queue.push(waiter);
      try {
        this.send(packet(type, 0, new Uint8Array(0)));
      } catch (e) {
        queue.splice(queue.indexOf(waiter), 1);
        reject(e);
      }
    });
  }

  /** Ends the transport and every stream on it with `err` (the user's Cancel). */
  abort(err: Error) {
    this.fail(err);
    this.transport.close();
  }

  private fail(err: Error) {
    if (this.closed) return;
    this.closed = true;
    this.failure = err;
    this.failReady(err);
    const streams = [...this.streams.values()];
    this.streams.clear();
    for (const s of streams) s.onTransportFailure(err);
    for (const queue of this.waiters.values()) for (const w of queue.splice(0)) w.reject(err);
  }

  get grace(): number {
    return this.settings.connectGraceMs;
  }

  get connectTimeout(): number {
    return this.settings.connectTimeoutMs;
  }

  private check(): void {
    if (this.closed) throw this.failure ?? dialError("transport", "relay connection closed");
  }

  private requireSockets(what: string): void {
    if (!this.sockets) {
      throw dialError(
        "unsupported",
        `${what} needs a relay with the socket extension (WISPProxy with allow.listen / allow.udp rules); ${this.label} doesn't offer it`,
      );
    }
  }

  open(host: string, port: number): Promise<WispSocket> {
    if (this.closed) return Promise.reject(this.failure ?? dialError("transport", "relay connection closed"));
    const id = this.allocateId();
    const stream = new WispSocket(this, id, host, port, this.bufferSize, false);
    this.streams.set(id, stream);
    try {
      this.send(packet(CONNECT, id, connectPayload(STREAM_TCP, host, port)));
    } catch (e) {
      this.streams.delete(id);
      return Promise.reject(e);
    }
    return stream.opened;
  }

  listen(host: string, port: number): Promise<WispListener> {
    try {
      this.check();
      this.requireSockets("Listening");
    } catch (e) {
      return Promise.reject(e);
    }
    const id = this.allocateId();
    const listener = new WispListener(this, id, host, port);
    this.streams.set(id, listener);
    try {
      this.send(packet(CONNECT, id, connectPayload(STREAM_LISTEN, host, port)));
    } catch (e) {
      this.streams.delete(id);
      return Promise.reject(e);
    }
    return listener.bound;
  }

  udp(host: string, port: number): Promise<WispUdpSocket> {
    try {
      this.check();
      this.requireSockets("UDP");
    } catch (e) {
      return Promise.reject(e);
    }
    const id = this.allocateId();
    const socket = new WispUdpSocket(this, id, host, port, this.bufferSize);
    this.streams.set(id, socket);
    try {
      this.send(packet(CONNECT, id, connectPayload(STREAM_UDP, host, port)));
    } catch (e) {
      this.streams.delete(id);
      return Promise.reject(e);
    }
    return socket.bound;
  }

  async interfaces(): Promise<WispInterface[]> {
    this.check();
    this.requireSockets("Listing the relay's interfaces");
    const list = await this.ask(INTERFACES);
    return Array.isArray(list) ? (list as WispInterface[]) : [];
  }

  private requireInfo(what: string): void {
    if (!this.info) {
      throw dialError("unsupported", `${what} needs a relay with the information extension (WISPProxy 0.2 or later); ${this.label} doesn't offer it`);
    }
  }

  async peers(): Promise<WispPeers> {
    this.check();
    this.requireInfo("The relay's host list");
    const p = (await this.ask(PEERS)) as Partial<WispPeers> | null;
    return { source: p?.source ?? "none", peers: Array.isArray(p?.peers) ? p.peers : [], error: p?.error };
  }

  async status(): Promise<WispStatus> {
    this.check();
    this.requireInfo("The relay's status");
    return ((await this.ask(STATUS)) ?? {}) as WispStatus;
  }

  /** A connection the server accepted on a listener: an open stream with the server's ID. */
  adopt(id: number, socket: WispSocket) {
    this.streams.set(id, socket);
  }

  private allocateId(): number {
    for (;;) {
      const id = this.nextId;
      this.nextId = this.nextId >= SERVER_IDS - 1 ? 1 : this.nextId + 1;
      if (!this.streams.has(id)) return id;
    }
  }

  remove(id: number, stream: Stream) {
    if (this.streams.get(id) === stream) this.streams.delete(id);
  }

  send(bytes: Uint8Array) {
    this.check();
    this.transport.send(bytes);
  }

  /** Waits while the transport has a lot queued. */
  async drain(): Promise<void> {
    while (!this.closed && this.transport.buffered() > MAX_BUFFERED) {
      await sleep(5);
    }
  }
}

type Reader = { resolve: (chunk: Uint8Array | undefined) => void; reject: (err: Error) => void };

/** One Wisp stream: a TCP connection through the relay (dialed, or accepted on a listener). */
class WispSocket implements JsSocket, Stream {
  readonly opened: Promise<WispSocket>;

  private conn: WispConnection;
  private id: number;
  private label: string;
  private state: "connecting" | "open" | "closed" = "connecting";
  private settle: ((err?: Error) => void) | undefined;
  private credit: number;
  private creditWaiters: Array<() => void> = [];
  private chunks: Uint8Array[] = [];
  private readers: Reader[] = [];
  private endError: Error | undefined;
  private sawPacket = false;
  private sentData = false;
  private writeChain: Promise<void> = Promise.resolve();

  constructor(conn: WispConnection, id: number, host: string, port: number, credit: number, accepted: boolean) {
    this.conn = conn;
    this.id = id;
    this.label = `${host.includes(":") ? `[${host}]` : host}:${port}`;
    this.credit = credit;
    if (accepted) {
      this.state = "open";
      this.sawPacket = true;
      this.opened = Promise.resolve(this);
      return;
    }
    this.opened = new Promise<WispSocket>((resolve, reject) => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      this.settle = (err?: Error) => {
        if (timer !== undefined) clearTimeout(timer);
        this.settle = undefined;
        if (err) {
          reject(err);
        } else {
          if (this.state === "connecting") this.state = "open";
          resolve(this);
        }
      };
      const acks = conn.acksConnect;
      if (acks === false) {
        queueMicrotask(() => this.settle?.());
      } else if (acks === true) {
        timer = setTimeout(() => {
          this.abort(dialError("timeout", `${this.label}: no answer from the relay within ${conn.connectTimeout} ms`));
        }, conn.connectTimeout);
      } else {
        // Not known yet whether this server confirms connects.
        timer = setTimeout(() => this.settle?.(), conn.grace);
      }
    });
  }

  onContinue(remaining: number) {
    if (!this.sawPacket) {
      this.sawPacket = true;
      // A CONTINUE before we sent anything can only mean "connected".
      if (!this.sentData) this.conn.acksConnect = true;
    }
    this.credit = remaining;
    for (const wake of this.creditWaiters.splice(0)) wake();
    this.settle?.();
  }

  onData(payload: Uint8Array) {
    if (!this.sawPacket) {
      this.sawPacket = true;
      // Data before any CONTINUE: this server doesn't confirm connects.
      this.conn.acksConnect = false;
    }
    this.settle?.();
    if (this.state === "closed") return;
    const reader = this.readers.shift();
    if (reader) reader.resolve(payload);
    else this.chunks.push(payload);
  }

  onClose(reason: number) {
    this.conn.remove(this.id, this);
    const code = REASON_CODES[reason];
    if (this.settle && reason !== REASON_VOLUNTARY) {
      // The dial failed.
      this.state = "closed";
      this.settle(dialError(code ?? "transport", `${this.label}: ${reasonText(reason)}`));
      return;
    }
    // Connected (or a v1 server that never said so) and now closed: a normal
    // close is end of stream, anything else an error for the reader.
    this.settle?.();
    this.finish(reason === REASON_VOLUNTARY ? undefined : dialError(code ?? "transport", `${this.label}: ${reasonText(reason)}`));
  }

  onTransportFailure(err: Error) {
    if (this.settle) {
      this.state = "closed";
      this.settle(err);
      return;
    }
    this.finish(err);
  }

  /** Gives up on a pending dial and tells the relay. */
  private abort(err: Error) {
    this.conn.remove(this.id, this);
    this.state = "closed";
    try {
      this.conn.send(packet(CLOSE, this.id, Uint8Array.of(REASON_VOLUNTARY)));
    } catch {
      // the connection is gone anyway
    }
    this.settle?.(err);
  }

  private finish(err: Error | undefined) {
    if (this.state === "closed") return;
    this.state = "closed";
    this.endError = err;
    this.conn.remove(this.id, this);
    for (const reader of this.readers.splice(0)) {
      if (err) reader.reject(err);
      else reader.resolve(undefined);
    }
    for (const wake of this.creditWaiters.splice(0)) wake();
  }

  read(): Promise<Uint8Array | undefined> {
    const chunk = this.chunks.shift();
    if (chunk) return Promise.resolve(chunk);
    if (this.state === "closed") {
      return this.endError ? Promise.reject(this.endError) : Promise.resolve(undefined);
    }
    return new Promise((resolve, reject) => this.readers.push({ resolve, reject }));
  }

  write(chunk: Uint8Array): Promise<void> {
    const run = this.writeChain.then(() => this.writeNow(chunk));
    this.writeChain = run.catch(() => {});
    return run;
  }

  private checkWritable() {
    if (this.state === "closed") throw this.endError ?? dialError("transport", `${this.label}: stream closed`);
  }

  private async writeNow(chunk: Uint8Array): Promise<void> {
    this.checkWritable();
    for (let off = 0; off < chunk.length; off += MAX_PAYLOAD) {
      while (this.credit <= 0) {
        this.checkWritable();
        await new Promise<void>((wake) => this.creditWaiters.push(wake));
      }
      this.checkWritable();
      this.credit--;
      this.sentData = true;
      this.conn.send(packet(DATA, this.id, chunk.subarray(off, off + MAX_PAYLOAD)));
      await this.conn.drain();
    }
  }

  close(): void {
    if (this.state === "closed") return;
    this.finish(undefined);
    try {
      this.conn.send(packet(CLOSE, this.id, Uint8Array.of(REASON_VOLUNTARY)));
    } catch {
      // the connection is gone anyway
    }
  }
}

/** BOUND's payload: the port, then the addresses it can be reached on. */
function parseBound(payload: Uint8Array): { port: number; addresses: string[] } {
  if (payload.length < 2) return { port: 0, addresses: [] };
  const port = new DataView(payload.buffer, payload.byteOffset, 2).getUint16(0, true);
  const addresses = new TextDecoder()
    .decode(payload.subarray(2))
    .split(",")
    .map((a) => a.trim())
    .filter(Boolean);
  return { port, addresses };
}

/** A connection a listener accepted. */
export interface WispAccepted {
  socket: JsSocket;
  /** The peer's address and port. */
  address: string;
  port: number;
}

/** A TCP listener on the relay's host (socket extension). */
export class WispListener implements Stream {
  readonly bound: Promise<WispListener>;
  /** The port and addresses it is reachable on, once bound. */
  port = 0;
  addresses: string[] = [];

  private conn: WispConnection;
  private id: number;
  private label: string;
  private settle: ((err?: Error) => void) | undefined;
  private queue: WispAccepted[] = [];
  private waiters: Array<{ resolve: (a: WispAccepted) => void; reject: (e: Error) => void }> = [];
  private ended: Error | undefined;

  constructor(conn: WispConnection, id: number, host: string, port: number) {
    this.conn = conn;
    this.id = id;
    this.label = `listener ${host.includes(":") ? `[${host}]` : host || "*"}:${port}`;
    this.bound = new Promise<WispListener>((resolve, reject) => {
      this.settle = (err?: Error) => {
        this.settle = undefined;
        if (err) reject(err);
        else resolve(this);
      };
    });
  }

  onBound(payload: Uint8Array) {
    const b = parseBound(payload);
    this.port = b.port;
    this.addresses = b.addresses;
    this.settle?.();
  }

  onAccept(payload: Uint8Array) {
    if (payload.length < 6) return;
    const view = new DataView(payload.buffer, payload.byteOffset, payload.length);
    const id = view.getUint32(0, true);
    const port = view.getUint16(4, true);
    const address = new TextDecoder().decode(payload.subarray(6));
    const socket = new WispSocket(this.conn, id, address, port, this.conn.bufferSize, true);
    this.conn.adopt(id, socket);
    const accepted = { socket, address, port };
    const waiter = this.waiters.shift();
    if (waiter) waiter.resolve(accepted);
    else this.queue.push(accepted);
  }

  onData() {}
  onContinue() {}

  onClose(reason: number) {
    this.conn.remove(this.id, this);
    const err =
      reason === REASON_VOLUNTARY
        ? dialError("closed", `${this.label}: closed`)
        : dialError(REASON_CODES[reason] ?? "transport", `${this.label}: ${reasonText(reason)}`);
    this.end(err);
  }

  onTransportFailure(err: Error) {
    this.end(err);
  }

  private end(err: Error) {
    if (this.ended) return;
    this.ended = err;
    this.settle?.(err);
    for (const w of this.waiters.splice(0)) w.reject(err);
  }

  /** The next connection; rejects once the listener is closed. */
  accept(): Promise<WispAccepted> {
    const next = this.queue.shift();
    if (next) return Promise.resolve(next);
    if (this.ended) return Promise.reject(this.ended);
    return new Promise((resolve, reject) => this.waiters.push({ resolve, reject }));
  }

  /** Stops listening; connections already accepted stay open. */
  close(): void {
    if (this.ended) return;
    this.end(dialError("closed", `${this.label}: closed`));
    this.conn.remove(this.id, this);
    try {
      this.conn.send(packet(CLOSE, this.id, Uint8Array.of(REASON_VOLUNTARY)));
    } catch {
      // the connection is gone anyway
    }
    for (const a of this.queue.splice(0)) a.socket.close();
  }
}

/** A datagram: the peer's address and port, and its bytes. */
export interface Datagram {
  address: string;
  port: number;
  data: Uint8Array;
}

/** An unconnected UDP socket on the relay's host (socket extension). */
export class WispUdpSocket implements Stream {
  readonly bound: Promise<WispUdpSocket>;
  port = 0;
  addresses: string[] = [];

  private conn: WispConnection;
  private id: number;
  private label: string;
  private settle: ((err?: Error) => void) | undefined;
  private credit: number;
  private creditWaiters: Array<() => void> = [];
  private queue: Datagram[] = [];
  private readers: Array<{ resolve: (d: Datagram | undefined) => void; reject: (e: Error) => void }> = [];
  private ended: Error | null | undefined;
  private sendChain: Promise<void> = Promise.resolve();

  constructor(conn: WispConnection, id: number, host: string, port: number, credit: number) {
    this.conn = conn;
    this.id = id;
    this.label = `UDP ${host.includes(":") ? `[${host}]` : host || "*"}:${port}`;
    this.credit = credit;
    this.bound = new Promise<WispUdpSocket>((resolve, reject) => {
      this.settle = (err?: Error) => {
        this.settle = undefined;
        if (err) reject(err);
        else resolve(this);
      };
    });
  }

  onBound(payload: Uint8Array) {
    const b = parseBound(payload);
    this.port = b.port;
    this.addresses = b.addresses;
    this.settle?.();
  }

  onContinue(remaining: number) {
    this.credit = remaining;
    for (const wake of this.creditWaiters.splice(0)) wake();
  }

  onData(payload: Uint8Array) {
    if (payload.length < 3) return;
    const port = new DataView(payload.buffer, payload.byteOffset, 2).getUint16(0, true);
    const len = payload[2];
    if (payload.length < 3 + len) return;
    const address = new TextDecoder().decode(payload.subarray(3, 3 + len));
    const d = { address, port, data: payload.subarray(3 + len) };
    const reader = this.readers.shift();
    if (reader) reader.resolve(d);
    else this.queue.push(d);
  }

  onClose(reason: number) {
    this.conn.remove(this.id, this);
    this.end(
      reason === REASON_VOLUNTARY ? null : dialError(REASON_CODES[reason] ?? "transport", `${this.label}: ${reasonText(reason)}`),
    );
  }

  onTransportFailure(err: Error) {
    this.end(err);
  }

  private end(err: Error | null) {
    if (this.ended !== undefined) return;
    this.ended = err;
    this.settle?.(err ?? dialError("closed", `${this.label}: closed`));
    for (const r of this.readers.splice(0)) {
      if (err) r.reject(err);
      else r.resolve(undefined);
    }
    for (const wake of this.creditWaiters.splice(0)) wake();
  }

  private checkOpen() {
    if (this.ended !== undefined) throw this.ended ?? dialError("closed", `${this.label}: closed`);
  }

  /** Sends one datagram to `address`:`port`. */
  sendTo(address: string, port: number, data: Uint8Array): Promise<void> {
    const run = this.sendChain.then(async () => {
      this.checkOpen();
      while (this.credit <= 0) {
        this.checkOpen();
        await new Promise<void>((wake) => this.creditWaiters.push(wake));
      }
      this.checkOpen();
      const addr = new TextEncoder().encode(address);
      const payload = new Uint8Array(3 + addr.length + data.length);
      new DataView(payload.buffer).setUint16(0, port, true);
      payload[2] = addr.length;
      payload.set(addr, 3);
      payload.set(data, 3 + addr.length);
      this.credit--;
      this.conn.send(packet(DATA, this.id, payload));
      await this.conn.drain();
    });
    this.sendChain = run.catch(() => {});
    return run;
  }

  /** The next datagram; undefined once closed normally. */
  recv(): Promise<Datagram | undefined> {
    const next = this.queue.shift();
    if (next) return Promise.resolve(next);
    if (this.ended !== undefined) return this.ended ? Promise.reject(this.ended) : Promise.resolve(undefined);
    return new Promise((resolve, reject) => this.readers.push({ resolve, reject }));
  }

  /** A socket option (OPT_*); a refused one closes the socket. */
  setOption(option: number, value: Uint8Array): void {
    this.checkOpen();
    const payload = new Uint8Array(1 + value.length);
    payload[0] = option;
    payload.set(value, 1);
    this.conn.send(packet(SOCKOPT, this.id, payload));
  }

  /** Multicast goes out of this interface (name or IPv4), or "*": each LAN interface. */
  setMulticastInterface(name: string): void {
    this.setOption(OPT_MULTICAST_IF, new TextEncoder().encode(name));
  }

  setMulticastTtl(ttl: number): void {
    this.setOption(OPT_MULTICAST_TTL, Uint8Array.of(ttl));
  }

  joinGroup(group: string): void {
    this.setOption(OPT_JOIN_GROUP, new TextEncoder().encode(group));
  }

  close(): void {
    if (this.ended !== undefined) return;
    this.end(null);
    this.conn.remove(this.id, this);
    try {
      this.conn.send(packet(CLOSE, this.id, Uint8Array.of(REASON_VOLUNTARY)));
    } catch {
      // the connection is gone anyway
    }
  }
}

// ---------------------------------------------------------------- dialer

/**
 * A dialer that opens TCP connections through a Wisp server. All dials share
 * one transport, opened on the first use and reopened on the next use after
 * it drops.
 */
export interface WispDialer extends JsDialer {
  /** Fails every connection now (the next use opens a new transport). */
  cancel(): void;
  /** Whether the relay offers the socket extension (connects first). */
  hasSockets(): Promise<boolean>;
  /** A TCP listener on the relay's host: "" is every address, port 0 any port. */
  listen(host: string, port: number): Promise<WispListener>;
  /** An unconnected UDP socket on the relay's host. */
  udp(host: string, port: number): Promise<WispUdpSocket>;
  /** The relay host's interfaces. */
  interfaces(): Promise<WispInterface[]>;
  /** Whether the relay offers the information extension (connects first). */
  hasInfo(): Promise<boolean>;
  /** The hosts the relay can reach (information extension). */
  peers(): Promise<WispPeers>;
  /** How the relay is set up (information extension). */
  status(): Promise<WispStatus>;
}

/** Through a Wisp server at `url` (ws:// or wss://, e.g. "wss://relay.example.ts.net/wisp/"). */
export function wispDialer(url: string, options: WispDialerOptions = {}): WispDialer {
  return wispDialerOver(async () => webSocketTransport(url), url, options);
}

/** Through a Wisp server over transports `open` makes (e.g. a WebRTC data channel's port). */
export function wispDialerOver(
  open: () => Promise<WispTransport>,
  label: string,
  options: WispDialerOptions = {},
): WispDialer {
  const settings: Settings = {
    connectGraceMs: options.connectGraceMs ?? 1000,
    connectTimeoutMs: options.connectTimeoutMs ?? 30000,
    openTimeoutMs: options.openTimeoutMs ?? 10000,
  };
  let current: Promise<WispConnection> | undefined;

  async function make(): Promise<WispConnection> {
    let transport: WispTransport;
    try {
      transport = await open();
    } catch (e) {
      const code = (e as { code?: string }).code;
      throw code ? e : dialError("transport", `can't open ${label}: ${String(e)}`);
    }
    const conn = new WispConnection(transport, label, settings);
    await conn.ready;
    return conn;
  }

  async function connection(): Promise<WispConnection> {
    if (current) {
      const conn = await current.catch(() => undefined);
      if (conn && !conn.closed) return conn;
    }
    const next = make();
    current = next;
    try {
      return await next;
    } catch (e) {
      if (current === next) current = undefined;
      throw e;
    }
  }

  return {
    async dial(host: string, port: number): Promise<JsSocket> {
      const conn = await connection();
      return conn.open(host, port);
    },
    cancel() {
      const c = current;
      current = undefined;
      void c?.then((conn) => conn.abort(dialError("transport", "cancelled"))).catch(() => {});
    },
    async hasSockets() {
      return (await connection()).sockets;
    },
    async listen(host: string, port: number) {
      return (await connection()).listen(host, port);
    },
    async udp(host: string, port: number) {
      return (await connection()).udp(host, port);
    },
    async interfaces() {
      return (await connection()).interfaces();
    },
    async hasInfo() {
      return (await connection()).info;
    },
    async peers() {
      return (await connection()).peers();
    },
    async status() {
      return (await connection()).status();
    },
  };
}
