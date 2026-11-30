// UI-side handle on the engine Worker.

import type {
  EngineError,
  EngineEvent,
  EngineMethod,
  EngineResponse,
  EngineResults,
  PairingEvent,
  ParamsOf,
} from "./protocol";

export class EngineCallError extends Error {
  code?: string;
  step?: string;
  constructor(e: EngineError) {
    super(e.message);
    this.code = e.code;
    this.step = e.step;
  }
}

type Pending = { resolve: (v: unknown) => void; reject: (e: unknown) => void };

class Engine {
  private worker = new Worker(new URL("../worker/engine.worker.ts", import.meta.url), { type: "module" });
  private nextId = 1;
  private pending = new Map<number, Pending>();
  private logListeners = new Set<(line: string) => void>();
  private pairingListeners = new Set<(event: PairingEvent) => void>();

  constructor() {
    this.worker.onmessage = (ev: MessageEvent<EngineResponse | EngineEvent>) => {
      const msg = ev.data;
      if (msg.type === "log") {
        for (const fn of this.logListeners) fn(msg.line);
        return;
      }
      if (msg.type === "pairing") {
        for (const fn of this.pairingListeners) fn(msg.event);
        return;
      }
      const p = this.pending.get(msg.id);
      if (!p) return;
      this.pending.delete(msg.id);
      if (msg.ok) p.resolve(msg.result);
      else p.reject(new EngineCallError(msg.error));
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

  onLog(fn: (line: string) => void): () => void {
    this.logListeners.add(fn);
    return () => this.logListeners.delete(fn);
  }

  onPairing(fn: (event: PairingEvent) => void): () => void {
    this.pairingListeners.add(fn);
    return () => this.pairingListeners.delete(fn);
  }
}

export const engine = new Engine();
