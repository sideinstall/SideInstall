// JsDialer backed by the development bridge (tools/dev-bridge): one WebSocket
// per TCP connection. Spike S1 only; M0 replaces it with a Wisp dialer.

import type { JsDialer, JsSocket } from "../engine-pkg/siw_engine";

const CLOSE_CODES: Record<number, string> = {
  4001: "refused",
  4002: "timeout",
  4003: "blocked",
  4004: "unreachable",
};

/** Writes wait while this much is still queued in the WebSocket. */
const MAX_BUFFERED = 4 * 1024 * 1024;

function dialError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

class BridgeSocket implements JsSocket {
  private queue: Uint8Array[] = [];
  private waiting: Array<(chunk: Uint8Array | undefined) => void> = [];
  private ended = false;

  constructor(private ws: WebSocket) {
    ws.onmessage = (ev) => {
      if (typeof ev.data === "string") return;
      this.push(new Uint8Array(ev.data as ArrayBuffer));
    };
    ws.onclose = () => {
      this.ended = true;
      for (const resolve of this.waiting.splice(0)) resolve(undefined);
    };
  }

  private push(chunk: Uint8Array) {
    const resolve = this.waiting.shift();
    if (resolve) resolve(chunk);
    else this.queue.push(chunk);
  }

  read(): Promise<Uint8Array | undefined> {
    const chunk = this.queue.shift();
    if (chunk) return Promise.resolve(chunk);
    if (this.ended) return Promise.resolve(undefined);
    return new Promise((resolve) => this.waiting.push(resolve));
  }

  async write(chunk: Uint8Array): Promise<void> {
    if (this.ws.readyState !== WebSocket.OPEN) throw dialError("transport", "socket closed");
    this.ws.send(chunk);
    while (this.ws.bufferedAmount > MAX_BUFFERED && this.ws.readyState === WebSocket.OPEN) {
      await new Promise((r) => setTimeout(r, 5));
    }
  }

  close(): void {
    this.ws.close();
  }
}

export function bridgeDialer(bridgeUrl: string): JsDialer {
  return {
    dial(host: string, port: number): Promise<JsSocket> {
      return new Promise((resolve, reject) => {
        const url = new URL(bridgeUrl);
        url.searchParams.set("host", host);
        url.searchParams.set("port", String(port));
        let ws: WebSocket;
        try {
          ws = new WebSocket(url);
        } catch (e) {
          reject(dialError("transport", String(e)));
          return;
        }
        ws.binaryType = "arraybuffer";
        let settled = false;
        ws.onmessage = (ev) => {
          if (!settled && ev.data === "ok") {
            settled = true;
            resolve(new BridgeSocket(ws));
          }
        };
        ws.onclose = (ev) => {
          if (settled) return;
          settled = true;
          const code = CLOSE_CODES[ev.code] ?? "transport";
          reject(dialError(code, `${host}:${port} ${ev.reason || code} (close ${ev.code})`));
        };
      });
    },
  };
}
