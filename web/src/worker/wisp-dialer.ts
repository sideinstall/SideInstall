// JsDialer over the Wisp protocol (v1): every TCP connection is a stream
// multiplexed over one shared WebSocket to a Wisp server, such as wispproxy
// (sideinstall/WISPProxy). https://github.com/MercuryWorkshop/wisp-protocol
//
// Packets are one binary WebSocket message each: a type byte, a
// little-endian u32 stream ID and the payload.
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

const STREAM_TCP = 0x01;
const REASON_VOLUNTARY = 0x02;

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
/** Writes wait while this much is still queued in the WebSocket. */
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
  /** Time allowed to open the WebSocket and get the initial CONTINUE. Default 10000 ms. */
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

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** One WebSocket to the Wisp server and the streams on it. */
class WispConnection {
  readonly ready: Promise<void>;
  /** Packets each stream may send before its first CONTINUE (from the server's stream-0 CONTINUE). */
  bufferSize = 0;
  /** Whether the server sends a CONTINUE once a stream is up; undefined until seen. */
  acksConnect: boolean | undefined = undefined;
  closed = false;

  private ws: WebSocket;
  private streams = new Map<number, WispSocket>();
  private nextId = 1;
  private settings: Settings;
  private failure: Error | undefined;
  private failReady: (err: Error) => void = () => {};

  constructor(url: string, settings: Settings) {
    this.settings = settings;
    let resolveReady: () => void = () => {};
    this.ready = new Promise<void>((resolve, reject) => {
      resolveReady = resolve;
      this.failReady = reject;
    });
    this.ready.catch(() => {}); // failures reach whoever awaits it

    this.ws = new WebSocket(url);
    this.ws.binaryType = "arraybuffer";
    const openTimer = setTimeout(() => {
      this.fail(dialError("transport", `no Wisp handshake from ${url} within ${settings.openTimeoutMs} ms`));
      this.ws.close();
    }, settings.openTimeoutMs);

    this.ws.onmessage = (ev) => {
      if (!(ev.data instanceof ArrayBuffer) || ev.data.byteLength < 5) return;
      const bytes = new Uint8Array(ev.data);
      const view = new DataView(ev.data);
      const type = bytes[0];
      const id = view.getUint32(1, true);
      const payload = bytes.subarray(5);

      if (id === 0) {
        if (type === CONTINUE && payload.length >= 4) {
          this.bufferSize = view.getUint32(5, true);
          clearTimeout(openTimer);
          resolveReady();
        } else if (type === CLOSE) {
          this.fail(dialError("transport", `the relay closed the connection: ${reasonText(payload[0] ?? 0)}`));
          this.ws.close();
        }
        return;
      }
      const stream = this.streams.get(id);
      if (!stream) return;
      if (type === DATA) stream.onData(payload);
      else if (type === CONTINUE && payload.length >= 4) stream.onContinue(view.getUint32(5, true));
      else if (type === CLOSE) stream.onClose(payload[0] ?? 0x01);
    };
    this.ws.onclose = (ev) => {
      clearTimeout(openTimer);
      const why = ev.reason ? `: ${ev.reason}` : "";
      this.fail(dialError("transport", `connection to the relay closed (code ${ev.code}${why})`));
    };
    // An error event is always followed by close.
    this.ws.onerror = () => {};
  }

  /** Ends the WebSocket and every stream on it with `err` (the user's Cancel). */
  abort(err: Error) {
    this.fail(err);
    this.ws.close();
  }

  private fail(err: Error) {
    if (this.closed) return;
    this.closed = true;
    this.failure = err;
    this.failReady(err);
    const streams = [...this.streams.values()];
    this.streams.clear();
    for (const s of streams) s.onTransportFailure(err);
  }

  get grace(): number {
    return this.settings.connectGraceMs;
  }

  get connectTimeout(): number {
    return this.settings.connectTimeoutMs;
  }

  open(host: string, port: number): Promise<WispSocket> {
    if (this.closed) return Promise.reject(this.failure ?? dialError("transport", "relay connection closed"));
    const id = this.allocateId();
    const stream = new WispSocket(this, id, host, port, this.bufferSize);
    this.streams.set(id, stream);
    const hostBytes = new TextEncoder().encode(host);
    const payload = new Uint8Array(3 + hostBytes.length);
    payload[0] = STREAM_TCP;
    new DataView(payload.buffer).setUint16(1, port, true);
    payload.set(hostBytes, 3);
    try {
      this.send(packet(CONNECT, id, payload));
    } catch (e) {
      this.streams.delete(id);
      return Promise.reject(e);
    }
    return stream.opened;
  }

  private allocateId(): number {
    for (;;) {
      const id = this.nextId;
      this.nextId = this.nextId === 0xffffffff ? 1 : this.nextId + 1;
      if (!this.streams.has(id)) return id;
    }
  }

  remove(id: number, stream: WispSocket) {
    if (this.streams.get(id) === stream) this.streams.delete(id);
  }

  send(bytes: Uint8Array) {
    if (this.closed || this.ws.readyState !== WebSocket.OPEN) {
      throw this.failure ?? dialError("transport", "relay connection closed");
    }
    this.ws.send(bytes);
  }

  /** Waits while the WebSocket has a lot queued. */
  async drain(): Promise<void> {
    while (this.ws.bufferedAmount > MAX_BUFFERED && this.ws.readyState === WebSocket.OPEN) {
      await sleep(5);
    }
  }
}

type Reader = { resolve: (chunk: Uint8Array | undefined) => void; reject: (err: Error) => void };

/** One Wisp stream: a TCP connection through the relay. */
class WispSocket implements JsSocket {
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

  constructor(conn: WispConnection, id: number, host: string, port: number, credit: number) {
    this.conn = conn;
    this.id = id;
    this.label = `${host.includes(":") ? `[${host}]` : host}:${port}`;
    this.credit = credit;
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

/**
 * A dialer that opens TCP connections through a Wisp server at `url`
 * (ws:// or wss://, e.g. "wss://relay.example.ts.net/wisp/"). All dials share
 * one WebSocket, opened on the first dial and reopened on the next dial after
 * it drops.
 */
export interface WispDialer extends JsDialer {
  /** Fails every connection now (the next dial opens a new WebSocket). */
  cancel(): void;
}

export function wispDialer(url: string, options: WispDialerOptions = {}): WispDialer {
  const settings: Settings = {
    connectGraceMs: options.connectGraceMs ?? 1000,
    connectTimeoutMs: options.connectTimeoutMs ?? 30000,
    openTimeoutMs: options.openTimeoutMs ?? 10000,
  };
  let current: WispConnection | undefined;

  async function connection(): Promise<WispConnection> {
    if (!current || current.closed) {
      try {
        current = new WispConnection(url, settings);
      } catch (e) {
        throw dialError("transport", `can't open ${url}: ${String(e)}`);
      }
    }
    const conn = current;
    await conn.ready;
    return conn;
  }

  return {
    async dial(host: string, port: number): Promise<JsSocket> {
      const conn = await connection();
      return conn.open(host, port);
    },
    cancel() {
      current?.abort(dialError("transport", "cancelled"));
    },
  };
}
