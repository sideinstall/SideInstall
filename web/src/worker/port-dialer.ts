// JsDialer over a MessagePort that the page already connected: the WebRTC
// data channel to the pairing helper (lib/helper-rtc.ts). It dials once, to
// wherever: the channel already leads to the helper.

import type { JsDialer, JsSocket } from "../engine-pkg/siw_engine";

function dialError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

class PortSocket implements JsSocket {
  private queue: Uint8Array[] = [];
  private waiting: Array<(chunk: Uint8Array | undefined) => void> = [];
  private ended = false;

  constructor(private port: MessagePort) {
    port.onmessage = (ev) => {
      if (ev.data === null) {
        this.ended = true;
        for (const resolve of this.waiting.splice(0)) resolve(undefined);
        return;
      }
      const chunk = new Uint8Array(ev.data as ArrayBuffer);
      const resolve = this.waiting.shift();
      if (resolve) resolve(chunk);
      else this.queue.push(chunk);
    };
  }

  read(): Promise<Uint8Array | undefined> {
    const chunk = this.queue.shift();
    if (chunk) return Promise.resolve(chunk);
    if (this.ended) return Promise.resolve(undefined);
    return new Promise((resolve) => this.waiting.push(resolve));
  }

  async write(chunk: Uint8Array): Promise<void> {
    if (this.ended) throw dialError("transport", "the helper's channel closed");
    // A copy: the chunk may be a view into the engine's memory.
    const buf = chunk.slice().buffer;
    this.port.postMessage(buf, [buf]);
  }

  close(): void {
    if (!this.ended) this.port.postMessage(null);
    this.ended = true;
    this.port.close();
  }
}

export function portDialer(port: MessagePort): JsDialer {
  let used = false;
  return {
    async dial(): Promise<JsSocket> {
      if (used) throw dialError("refused", "the helper's channel was already used");
      used = true;
      return new PortSocket(port);
    },
  };
}
