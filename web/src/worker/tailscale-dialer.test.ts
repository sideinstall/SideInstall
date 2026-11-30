import { beforeAll, describe, expect, it, vi } from "vitest";

// A stand-in for the tailscale-web package: no WASM, scripted connections.
interface FakeConn {
  writes: Uint8Array[];
  closed: boolean;
  emit(data: Uint8Array): void;
}

const fake = vi.hoisted(() => {
  const state = {
    conns: [] as FakeConn[],
    dialBehavior: "ok" as "ok" | "refused" | "hang",
    derp: null as null | { send(data: Uint8Array): void; bufferedAmount: number },
    storageSeen: null as null | { get(k: string): string | null; set(k: string, v: string): void },
  };
  return state;
});

vi.mock("tailscale-web", () => ({
  network: {
    async init(opts: {
      storage: { get(k: string): string | null; set(k: string, v: string): void };
      onAuthRequired(url: string): void;
      onAuthComplete(): void;
    }) {
      // Go calls the adapter's functions unbound.
      const { get, set } = opts.storage;
      set("_machinekey", '"a2V5"');
      fake.storageSeen = { get, set };
      opts.onAuthRequired("https://login.example/a/123");
      // tailscale-web opens its DERP WebSocket while starting.
      fake.derp = new (globalThis as unknown as { WebSocket: new (u: string, p: string[]) => never }).WebSocket(
        "wss://derp1.example/derp",
        ["derp"],
      );
      opts.onAuthComplete();
    },
    localIPv4: () => "100.64.0.9",
    localIPv6: () => "fd7a:115c:a1e0::9",
    getPrefs: () => ({ acceptRoutes: false, exitNodeId: "" }),
    status: () => "100.64.0.9 probe",
    listExitNodes: () => [],
    async setExitNode() {},
    async setAcceptRoutes() {},
    async dialTCP(addr: string) {
      if (fake.dialBehavior === "refused") throw new Error(`dial tcp ${addr}: connect: connection refused`);
      if (fake.dialBehavior === "hang") return new Promise(() => {});
      let onData: ((d: Uint8Array) => void) | null = null;
      const conn: FakeConn = {
        writes: [],
        closed: false,
        emit: (d) => onData?.(d),
      };
      fake.conns.push(conn);
      return {
        onData: (fn: (d: Uint8Array) => void) => (onData = fn),
        write: (d: Uint8Array) => conn.writes.push(d.slice()),
        close: () => (conn.closed = true),
      };
    },
  },
}));

/** Minimal WebSocket: everything sent leaves at once unless bufferedAmount is set. */
class FakeWebSocket extends EventTarget {
  bufferedAmount = 0;
  constructor(
    public url: string,
    public protocols?: string | string[],
  ) {
    super();
  }
  send(_data: unknown): void {}
  close(): void {
    this.dispatchEvent(new Event("close"));
  }
}

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));

let ts: typeof import("./tailscale-dialer");
const states: string[] = [];
const loginUrls: string[] = [];

beforeAll(async () => {
  vi.stubGlobal("WebSocket", FakeWebSocket);
  ts = await import("./tailscale-dialer");
  const storage = await ts.openNodeStateStorage({ dbName: null, initial: { other: "x" } });
  await ts.initTailscale({
    hostname: "probe",
    storage,
    onLoginUrl: (u) => loginUrls.push(u),
    onState: (s) => states.push(s.phase),
  });
  expect(storage.snapshot()).toEqual({ other: "x", _machinekey: '"a2V5"' });
});

describe("tailscale-dialer", () => {
  it("starts, reports the login URL and states, and passes storage through", () => {
    expect(loginUrls).toEqual(["https://login.example/a/123"]);
    expect(states).toEqual(["loading", "starting", "needs-login", "starting", "running"]);
    expect(fake.storageSeen?.get("other")).toBe("x");
    expect(ts.status()).toMatchObject({ phase: "running", ipv4: "100.64.0.9", exitNodeId: "", text: "100.64.0.9 probe" });
  });

  it("dials, reads in order and ends reads on close", async () => {
    fake.dialBehavior = "ok";
    const sock = await ts.tailscaleDialer().dial("fd7a::1", 49152);
    const conn = fake.conns.at(-1)!;
    conn.emit(new Uint8Array([1, 2]));
    expect(await sock.read()).toEqual(new Uint8Array([1, 2]));
    const pending = sock.read();
    conn.emit(new Uint8Array([3]));
    expect(await pending).toEqual(new Uint8Array([3]));
    const waiting = sock.read();
    sock.close();
    expect(await waiting).toBeUndefined();
    expect(conn.closed).toBe(true);
    await expect(sock.write(new Uint8Array([9]))).rejects.toMatchObject({ code: "transport" });
  });

  it("maps dial errors and times out", async () => {
    fake.dialBehavior = "refused";
    await expect(ts.tailscaleDialer().dial("100.64.0.2", 49152)).rejects.toMatchObject({ code: "refused" });
    fake.dialBehavior = "hang";
    await expect(ts.tailscaleDialer({ timeoutMs: 20 }).dial("100.64.0.2", 49152)).rejects.toMatchObject({
      code: "timeout",
    });
  });

  it("paces writes against what left on the DERP socket, keeping order", async () => {
    fake.dialBehavior = "ok";
    const sock = await ts.tailscaleDialer().dial("100.64.0.2", 49152);
    const conn = fake.conns.at(-1)!;
    const data = new Uint8Array(600 * 1024).map((_, i) => (i * 31) & 0xff);
    const done = sock.write(data);
    await tick();
    // 256 KiB window, 16 KiB slices.
    expect(conn.writes.length).toBe(16);
    // 200 KiB leave the browser: ~180 KiB of payload drained.
    fake.derp!.send(new Uint8Array(200 * 1024));
    await tick();
    expect(conn.writes.length).toBe(27);
    // Buffered bytes have not left yet: no progress.
    fake.derp!.bufferedAmount = 4 * 1024 * 1024;
    fake.derp!.send(new Uint8Array(4 * 1024 * 1024));
    await tick();
    expect(conn.writes.length).toBe(27);
    fake.derp!.bufferedAmount = 0;
    await done;
    expect(conn.writes.length).toBe(38);
    const joined = new Uint8Array(conn.writes.reduce((n, w) => n + w.length, 0));
    let off = 0;
    for (const w of conn.writes) {
      joined.set(w, off);
      off += w.length;
    }
    // Not toEqual: deep-comparing 600 KiB element by element takes seconds
    // and made this test time out under load.
    expect(joined.length).toBe(data.length);
    expect(joined.findIndex((b, i) => b !== data[i])).toBe(-1);
  });
});
