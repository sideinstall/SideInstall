import { describe, expect, it } from "vitest";
import { wispDialerOver, type WispTransport } from "./wisp-dialer";

// A relay in memory: it sees each packet the dialer sends, and pushes
// packets back through the same transport.
function relay(opts: { v2: boolean; sockets: boolean; info?: boolean }) {
  const sent: Array<{ type: number; id: number; payload: Uint8Array }> = [];
  let transport: WispTransport | undefined;
  const waiters: Array<() => void> = [];

  const push = (type: number, id: number, payload: Uint8Array) => {
    const out = new Uint8Array(5 + payload.length);
    out[0] = type;
    new DataView(out.buffer).setUint32(1, id, true);
    out.set(payload, 5);
    transport!.onmessage(out.buffer);
  };
  const u16 = (n: number) => {
    const b = new Uint8Array(2);
    new DataView(b.buffer).setUint16(0, n, true);
    return b;
  };
  const u32 = (n: number) => {
    const b = new Uint8Array(4);
    new DataView(b.buffer).setUint32(0, n, true);
    return b;
  };
  const cat = (...parts: Uint8Array[]) => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let off = 0;
    for (const p of parts) {
      out.set(p, off);
      off += p.length;
    }
    return out;
  };
  const text = (s: string) => new TextEncoder().encode(s);

  const open = async (): Promise<WispTransport> => {
    transport = {
      send(bytes) {
        const p = { type: bytes[0], id: new DataView(bytes.buffer, bytes.byteOffset).getUint32(1, true), payload: bytes.slice(5) };
        sent.push(p);
        if (p.type === 0x05) push(0x03, 0, u32(128)); // the client's INFO: initial CONTINUE
        for (const w of waiters.splice(0)) w();
      },
      buffered: () => 0,
      close() {},
      onmessage: () => {},
      onclose: () => {},
    };
    // Later, as a real transport delivers: after the dialer has hooked onmessage.
    setTimeout(() => {
      if (!opts.v2) return push(0x03, 0, u32(128));
      const exts = [cat(Uint8Array.of(0x05), u32(0))];
      if (opts.sockets) exts.push(cat(Uint8Array.of(0xf0), u32(1), Uint8Array.of(1)));
      if (opts.info) exts.push(cat(Uint8Array.of(0xf1), u32(1), Uint8Array.of(1)));
      push(0x05, 0, cat(Uint8Array.of(2, 0), ...exts));
    }, 0);
    return transport;
  };

  /** Waits until the dialer has sent a packet matching `pred`. */
  const expectSent = async (pred: (p: { type: number; id: number; payload: Uint8Array }) => boolean) => {
    for (let i = 0; i < 50; i++) {
      const hit = sent.find(pred);
      if (hit) return hit;
      await new Promise<void>((r) => {
        waiters.push(r);
        setTimeout(r, 10);
      });
    }
    throw new Error("expected packet not sent");
  };

  return { open, push, sent, expectSent, u16, u32, cat, text };
}

describe("wisp dialer: socket extension", () => {
  it("takes up the extensions the relay offers", async () => {
    const r = relay({ v2: true, sockets: true });
    const d = wispDialerOver(r.open, "test");
    expect(await d.hasSockets()).toBe(true);
    const info = r.sent.find((p) => p.type === 0x05)!;
    expect(info.id).toBe(0);
    expect([...info.payload]).toEqual([2, 0, 0x05, 0, 0, 0, 0, 0xf0, 1, 0, 0, 0, 1]);
  });

  it("listens and accepts connections the relay opens", async () => {
    const r = relay({ v2: true, sockets: true });
    const d = wispDialerOver(r.open, "test");
    const pending = d.listen("", 50890);
    const connect = await r.expectSent((p) => p.type === 0x01);
    expect(connect.payload[0]).toBe(0xf1);
    expect(new DataView(connect.payload.buffer).getUint16(1, true)).toBe(50890);
    r.push(0xf1, connect.id, r.cat(r.u16(50890), r.text("192.0.2.10,198.51.100.7")));
    const listener = await pending;
    expect(listener.port).toBe(50890);
    expect(listener.addresses).toEqual(["192.0.2.10", "198.51.100.7"]);

    const sid = 0x80000001;
    r.push(0xf2, connect.id, r.cat(r.u32(sid), r.u16(51000), r.text("192.0.2.20")));
    r.push(0x03, sid, r.u32(128));
    r.push(0x02, sid, r.text("hello"));
    const accepted = await listener.accept();
    expect(accepted.address).toBe("192.0.2.20");
    expect(accepted.port).toBe(51000);
    expect(new TextDecoder().decode(await accepted.socket.read())).toBe("hello");
    await accepted.socket.write(r.text("back"));
    const data = await r.expectSent((p) => p.type === 0x02 && p.id === sid);
    expect(new TextDecoder().decode(data.payload)).toBe("back");

    listener.close();
    await r.expectSent((p) => p.type === 0x04 && p.id === connect.id);
    await expect(listener.accept()).rejects.toThrow(/closed/);
  });

  it("sends and receives datagrams with their addresses", async () => {
    const r = relay({ v2: true, sockets: true });
    const d = wispDialerOver(r.open, "test");
    const pending = d.udp("", 0);
    const connect = await r.expectSent((p) => p.type === 0x01);
    expect(connect.payload[0]).toBe(0xf2);
    r.push(0xf1, connect.id, r.cat(r.u16(40000), r.text("192.0.2.10")));
    r.push(0x03, connect.id, r.u32(8));
    const udp = await pending;
    expect(udp.port).toBe(40000);

    udp.setMulticastInterface("eth0");
    const opt = await r.expectSent((p) => p.type === 0xf3);
    expect(opt.payload[0]).toBe(0x01);
    expect(new TextDecoder().decode(opt.payload.subarray(1))).toBe("eth0");

    await udp.sendTo("224.0.0.251", 5353, Uint8Array.of(9, 8, 7));
    const dgram = await r.expectSent((p) => p.type === 0x02 && p.id === connect.id);
    expect(new DataView(dgram.payload.buffer).getUint16(0, true)).toBe(5353);
    expect(dgram.payload[2]).toBe("224.0.0.251".length);
    expect(new TextDecoder().decode(dgram.payload.subarray(3, 3 + dgram.payload[2]))).toBe("224.0.0.251");
    expect([...dgram.payload.subarray(3 + dgram.payload[2])]).toEqual([9, 8, 7]);

    r.push(0x02, connect.id, r.cat(r.u16(5353), Uint8Array.of(10), r.text("192.0.2.20"), Uint8Array.of(1, 2)));
    const got = await udp.recv();
    expect(got).toEqual({ address: "192.0.2.20", port: 5353, data: Uint8Array.of(1, 2) });

    r.push(0x04, connect.id, Uint8Array.of(0x48));
    await expect(udp.recv()).rejects.toMatchObject({ code: "blocked" });
  });

  it("asks for the relay's interfaces", async () => {
    const r = relay({ v2: true, sockets: true });
    const d = wispDialerOver(r.open, "test");
    const pending = d.interfaces();
    await r.expectSent((p) => p.type === 0xf4 && p.id === 0);
    r.push(0xf4, 0, r.text(JSON.stringify([{ name: "eth0", index: 2, lan: true, addrs: ["192.0.2.10/24"] }])));
    expect(await pending).toEqual([{ name: "eth0", index: 2, lan: true, addrs: ["192.0.2.10/24"] }]);
  });

  it("refuses socket calls when the relay has no extension", async () => {
    for (const opts of [{ v2: false, sockets: false }, { v2: true, sockets: false }]) {
      const d = wispDialerOver(relay(opts).open, "test");
      expect(await d.hasSockets()).toBe(false);
      await expect(d.listen("", 0)).rejects.toMatchObject({ code: "unsupported" });
      await expect(d.udp("", 0)).rejects.toMatchObject({ code: "unsupported" });
    }
  });

  it("reports a refused listener", async () => {
    const r = relay({ v2: true, sockets: true });
    const d = wispDialerOver(r.open, "test");
    const pending = d.listen("", 22);
    const connect = await r.expectSent((p) => p.type === 0x01);
    r.push(0x04, connect.id, Uint8Array.of(0x48));
    await expect(pending).rejects.toMatchObject({ code: "blocked" });
  });

  it("asks the relay for its hosts and status over the connection", async () => {
    const r = relay({ v2: true, sockets: true, info: true });
    const d = wispDialerOver(r.open, "test");
    expect(await d.hasInfo()).toBe(true);
    const info = r.sent.find((p) => p.type === 0x05)!;
    expect([...info.payload.subarray(-6)]).toEqual([0xf1, 1, 0, 0, 0, 1]);

    const peers = d.peers();
    const status = d.status();
    await r.expectSent((p) => p.type === 0xf5 && p.id === 0);
    await r.expectSent((p) => p.type === 0xf6 && p.id === 0);
    r.push(0xf5, 0, r.text(JSON.stringify({ source: "mdns", peers: [{ ip: "192.0.2.23", name: "iPhone", os: "iOS", online: true }] })));
    r.push(0xf6, 0, r.text(JSON.stringify({ name: "wispproxy", version: "0.2.0", profile: "pairing" })));
    expect((await peers).peers[0].ip).toBe("192.0.2.23");
    expect((await status).profile).toBe("pairing");
  });

  it("refuses hosts and status without the information extension", async () => {
    const d = wispDialerOver(relay({ v2: true, sockets: true }).open, "test");
    expect(await d.hasInfo()).toBe(false);
    await expect(d.peers()).rejects.toMatchObject({ code: "unsupported" });
  });
});
