import { beforeAll, describe, expect, it, vi } from "vitest";

// A stand-in for our tailscale-web build (./tsweb): no WASM, scripted connections.
interface FakeConn {
  addr: string;
  writes: Uint8Array[];
  closed: boolean;
  emit(data: Uint8Array): void;
  end(error: string | null): void;
}

const fake = vi.hoisted(() => {
  const state = {
    conns: [] as FakeConn[],
    dialBehavior: "ok" as "ok" | "refused" | "hang",
    storageSeen: null as null | { get(k: string): string | null; set(k: string, v: string): void },
    /** Stops the fake Go program (what tsweb.onExit listeners hear). */
    exit: null as null | (() => void),
  };
  return state;
});

vi.mock("./tsweb", () => {
  function connection(addr: string) {
    let onData: ((d: Uint8Array) => void) | null = null;
    let onClose: ((e: string | null) => void) | null = null;
    const conn: FakeConn = {
      addr,
      writes: [],
      closed: false,
      emit: (d) => onData?.(d),
      end: (e) => onClose?.(e),
    };
    fake.conns.push(conn);
    return {
      onData: (fn: (d: Uint8Array) => void) => (onData = fn),
      onClose: (fn: (e: string | null) => void) => (onClose = fn),
      write: async (d: Uint8Array) => {
        if (conn.closed) throw new Error("connection closed");
        conn.writes.push(d.slice());
      },
      close: () => (conn.closed = true),
    };
  }
  async function dial(addr: string) {
    if (fake.dialBehavior === "refused") throw new Error(`dial tcp ${addr}: connect: connection refused`);
    if (fake.dialBehavior === "hang") return new Promise(() => {});
    return connection(addr);
  }
  const exitListeners = new Set<() => void>();
  fake.exit = () => {
    for (const fn of [...exitListeners]) fn();
  };
  return {
    onExit: (fn: () => void) => {
      exitListeners.add(fn);
      return () => exitListeners.delete(fn);
    },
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
        opts.onAuthComplete();
      },
      localIPv4: () => "100.64.0.9",
      localIPv6: () => "fd7a:115c:a1e0::9",
      getPrefs: () => ({ acceptRoutes: false, exitNodeId: "" }),
      getRoutes: () => [{ prefix: "192.168.1.0/24", via: "vm.tail.ts.net.", isPrimary: true, isExitRoute: false }],
      peers: () => [
        {
          id: "n1",
          hostName: "localhost",
          dnsName: "iphone171.tail.ts.net.",
          os: "iOS",
          ips: ["100.64.0.2", "fd7a:115c:a1e0::2"],
          primaryRoutes: [],
          online: true,
          active: true,
          exitNode: true,
          exitNodeOption: true,
          curAddr: "",
          relay: "tok",
        },
      ],
      listExitNodes: () => [],
      async setExitNode() {},
      async setAcceptRoutes() {},
      dialTCP: dial,
      dialUDP: dial,
      async icmpEcho(ip: string, ttl: number) {
        return ttl === 1
          ? { kind: "timeout", from: "", rttMs: 0, icmpType: 0, icmpCode: 0 }
          : { kind: "reply", from: ip, rttMs: 12.5, icmpType: 0, icmpCode: 0 };
      },
      async udpProbe(ip: string, _port: number, ttl: number) {
        return ttl < 3
          ? { kind: "time_exceeded", from: `10.0.0.${ttl}`, rttMs: ttl * 5, icmpType: 11, icmpCode: 0 }
          : { kind: "port_unreachable", from: ip, rttMs: 20, icmpType: 3, icmpCode: 3 };
      },
    },
  };
});

let ts: typeof import("./tailscale-dialer");
const states: string[] = [];
const loginUrls: string[] = [];

beforeAll(async () => {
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
    expect(ts.status()).toMatchObject({ phase: "running", ipv4: "100.64.0.9", exitNodeId: "" });
  });

  it("dials (IPv6 in brackets), reads in order and ends reads on close", async () => {
    fake.dialBehavior = "ok";
    const sock = await ts.tailscaleDialer().dial("fd7a:115c:a1e0::2", 49152);
    const conn = fake.conns.at(-1)!;
    expect(conn.addr).toBe("[fd7a:115c:a1e0::2]:49152");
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

  it("writes in order and waits for each write", async () => {
    const sock = await ts.tailscaleDialer().dial("100.64.0.2", 49152);
    const conn = fake.conns.at(-1)!;
    await sock.write(new Uint8Array([1]));
    await sock.write(new Uint8Array([2, 3]));
    expect(conn.writes).toEqual([new Uint8Array([1]), new Uint8Array([2, 3])]);
  });

  it("ends reads when the peer closes, and reports a reset as an error", async () => {
    const clean = await ts.tailscaleDialer().dial("100.64.0.2", 49152);
    const a = fake.conns.at(-1)!;
    a.emit(new Uint8Array([7]));
    a.end(null);
    expect(await clean.read()).toEqual(new Uint8Array([7]));
    expect(await clean.read()).toBeUndefined();

    const reset = await ts.tailscaleDialer().dial("100.64.0.2", 49153);
    const b = fake.conns.at(-1)!;
    const waiting = reset.read();
    b.end("read tcp 100.64.0.9:1->100.64.0.2:49153: connection reset by peer");
    await expect(waiting).rejects.toMatchObject({ code: "reset" });
  });

  it("maps dial errors and times out", async () => {
    fake.dialBehavior = "refused";
    await expect(ts.tailscaleDialer().dial("100.64.0.2", 49152)).rejects.toMatchObject({ code: "refused" });
    fake.dialBehavior = "hang";
    await expect(ts.tailscaleDialer({ timeoutMs: 20 }).dial("100.64.0.2", 49152)).rejects.toMatchObject({
      code: "timeout",
    });
    fake.dialBehavior = "ok";
  });

  it("fails at once when nothing routes to the address", async () => {
    // No exit node in this tailnet: the internet isn't reachable.
    await expect(ts.tailscaleDialer().dial("gsa.apple.com", 443)).rejects.toMatchObject({ code: "unreachable" });
    await expect(ts.tailscaleDialer().dial("gsa.apple.com", 443)).rejects.toThrow(/pick an exit node/);
  });

  it("cancels: open connections and dials in flight fail at once", async () => {
    fake.dialBehavior = "ok";
    const sock = await ts.tailscaleDialer().dial("100.64.0.2", 49152);
    const waiting = sock.read();
    fake.dialBehavior = "hang";
    const dialing = ts.tailscaleDialer().dial("100.64.0.2", 49153);
    ts.cancelAll();
    await expect(waiting).rejects.toThrow("cancelled");
    await expect(dialing).rejects.toThrow("cancelled");
    await expect(sock.write(new Uint8Array([1]))).rejects.toThrow("cancelled");
    fake.dialBehavior = "ok";
    // Later dials work as before.
    const again = await ts.tailscaleDialer().dial("100.64.0.2", 49154);
    again.close();
  });

  it("opens UDP sockets, lists peers and routes, and probes", async () => {
    const udp = await ts.dialUdp("2001:db8::5", 5353);
    expect(fake.conns.at(-1)!.addr).toBe("[2001:db8::5]:5353");
    udp.close();
    expect(ts.listPeers()).toEqual([{ ip: "100.64.0.2", name: "iphone171", os: "iOS", online: true }]);
    expect(ts.listSubnetRoutes()).toEqual([{ prefix: "192.168.1.0/24", via: "vm" }]);
    expect(await ts.icmpEcho("2001:db8::5", 0, 1000, 1)).toMatchObject({ kind: "reply", from: "2001:db8::5" });
    expect(await ts.udpProbe("192.0.2.9", 33434, 1, 1000)).toMatchObject({ kind: "time_exceeded", from: "10.0.0.1" });
  });

  // Last: it stops the node.
  it("fails everything, and later dials, when tailscale-web stops", async () => {
    fake.dialBehavior = "ok";
    const sock = await ts.tailscaleDialer().dial("100.64.0.2", 49152);
    const waiting = sock.read();
    fake.dialBehavior = "hang";
    const dialing = ts.tailscaleDialer().dial("100.64.0.2", 49153);
    fake.exit!();
    await expect(waiting).rejects.toThrow(/Tailscale disconnected/);
    await expect(dialing).rejects.toThrow(/Tailscale disconnected/);
    await expect(ts.tailscaleDialer().dial("100.64.0.2", 49155)).rejects.toThrow(/not connected/);
    expect(ts.status()).toMatchObject({ phase: "error" });
    expect(states.at(-1)).toBe("error");
  });
});
