import { describe, expect, it } from "vitest";
import { modelFamily, osFamily, peersFromInfo, pickList, routeFor, routeProblem, subnetRoutes, suggestHost } from "./tailnet-peers";
import type { PeerInfo } from "./tsweb";

const info = (p: Partial<PeerInfo> & { dnsName: string; ips: string[] }): PeerInfo => ({
  id: p.dnsName,
  hostName: "localhost",
  os: "",
  primaryRoutes: [],
  online: true,
  active: false,
  exitNode: false,
  exitNodeOption: false,
  curAddr: "",
  relay: "",
  ...p,
});

describe("peersFromInfo", () => {
  it("names peers by machine name and takes their tailnet IPv4", () => {
    expect(
      peersFromInfo([
        info({ dnsName: "my-iphone.tail1234.ts.net.", ips: ["fd7a:115c:a1e0::2", "100.100.1.2"], os: "iOS" }),
        info({ dnsName: "home-mac.tail1234.ts.net.", ips: ["100.100.1.3"], os: "macOS", online: false }),
        info({ dnsName: "", hostName: "nas", ips: ["100.100.1.5"], os: "linux" }),
        info({ dnsName: "v6only.tail1234.ts.net.", ips: ["fd7a:115c:a1e0::9"] }),
      ]),
    ).toEqual([
      { ip: "100.100.1.3", name: "home-mac", os: "macOS", online: false },
      { ip: "100.100.1.2", name: "my-iphone", os: "iOS", online: true },
      { ip: "100.100.1.5", name: "nas", os: "linux", online: true },
    ]);
  });

  it("is empty before the node runs", () => {
    expect(peersFromInfo([])).toEqual([]);
  });
});

describe("osFamily and modelFamily", () => {
  it("knows the OS names Tailscale reports for Apple devices", () => {
    expect(["iOS", "ios", "iPadOS"].map(osFamily)).toEqual(["ios", "ios", "ios"]);
    expect(osFamily("tvOS")).toBe("tvos");
    expect(["macOS", "linux", "android", "js", ""].map(osFamily)).toEqual([null, null, null, null, null]);
  });

  it("maps device models to the same families", () => {
    expect(["iPhone17,1", "iPad16,3", "iPod9,1"].map(modelFamily)).toEqual(["ios", "ios", "ios"]);
    expect(modelFamily("AppleTV14,1")).toBe("tvos");
    expect(["", "Watch7,1", "AudioAccessory6,1"].map(modelFamily)).toEqual([null, null, null]);
  });
});

describe("pickList", () => {
  const peers = [
    { ip: "100.100.1.3", name: "home-mac", os: "macOS", online: true },
    { ip: "100.100.1.2", name: "my-iphone", os: "iOS", online: true },
    { ip: "100.100.1.6", name: "new-phone", os: "", online: true },
    { ip: "100.100.1.4", name: "old-ipad", os: "iOS", online: false },
    { ip: "100.100.1.5", name: "router", os: "linux", online: false },
    { ip: "100.100.1.7", name: "work-phone", os: "iOS", online: true },
    { ip: "100.100.1.9", name: "living-room", os: "tvOS", online: true },
  ];
  const names = (list: { name: string }[]) => list.map((p) => p.name);

  it("offers an iPhone the iOS nodes: current address, then online, then closest name", () => {
    expect(names(pickList(peers, { name: "My iPhone", model: "iPhone17,1", host: "" }))).toEqual([
      "my-iphone",
      "work-phone",
      "old-ipad",
    ]);
    expect(names(pickList(peers, { name: "My iPhone", model: "iPhone17,1", host: "100.100.1.4" }))[0]).toBe("old-ipad");
  });

  it("offers an Apple TV the tvOS nodes", () => {
    expect(names(pickList(peers, { name: "TV", model: "AppleTV14,1", host: "" }))).toEqual(["living-room"]);
  });

  it("offers both when the model is unknown", () => {
    expect(names(pickList(peers, { name: "iPhone", model: "", host: "" }))).toEqual([
      "my-iphone",
      "living-room",
      "work-phone",
      "old-ipad",
    ]);
  });

  it("offers every node when no OS is known", () => {
    const noOs = peers.map((p) => ({ ...p, os: "" }));
    expect(pickList(noOs, { name: "x", model: "iPhone17,1", host: "" })).toHaveLength(peers.length);
  });
});

describe("suggestHost", () => {
  const peers = [
    { ip: "100.100.1.2", name: "iphone171", os: "iOS", online: true },
    { ip: "100.100.1.3", name: "home-mac", os: "macOS", online: true },
    { ip: "100.100.1.7", name: "work-phone", os: "iOS", online: false },
    { ip: "100.100.1.9", name: "living-room", os: "tvOS", online: true },
  ];
  const iphone = { name: "My iPhone", model: "iPhone17,1" };

  it("takes the exit node when it is an Apple device of the device's kind", () => {
    expect(suggestHost(peers, iphone, "100.100.1.2")).toBe("100.100.1.2");
    expect(suggestHost(peers, { name: "TV", model: "AppleTV14,1" }, "100.100.1.9")).toBe("100.100.1.9");
  });

  it("does not take a non-Apple exit node; falls back to an online Apple node", () => {
    expect(suggestHost(peers, iphone, "100.100.1.3")).toBe("100.100.1.2");
    expect(suggestHost(peers, iphone)).toBe("100.100.1.2");
  });

  it("guesses nothing when no node is known to be an Apple device", () => {
    expect(suggestHost(peers.map((p) => ({ ...p, os: "" })), iphone, "100.100.1.3")).toBe("");
    expect(suggestHost([], iphone)).toBe("");
  });

  it("accepts any Apple kind when the model is unknown", () => {
    expect(suggestHost(peers, { name: "", model: "" }, "100.100.1.9")).toBe("100.100.1.9");
  });
});

describe("subnetRoutes and routeFor", () => {
  const routes = subnetRoutes([
    { prefix: "0.0.0.0/0", via: "iphone171.tail1234.ts.net.", isPrimary: true, isExitRoute: true },
    { prefix: "100.100.1.1/32", via: "self", isPrimary: true, isExitRoute: false },
    { prefix: "100.100.1.5/32", via: "nas.tail1234.ts.net.", isPrimary: true, isExitRoute: false },
    { prefix: "192.168.1.0/24", via: "vm.tail1234.ts.net.", isPrimary: true, isExitRoute: false },
    { prefix: "192.168.1.0/24", via: "backup.tail1234.ts.net.", isPrimary: false, isExitRoute: false },
    { prefix: "192.168.1.96/28", via: "lab.tail1234.ts.net.", isPrimary: true, isExitRoute: false },
    { prefix: "fd00::/64", via: "vm.tail1234.ts.net.", isPrimary: true, isExitRoute: false },
  ]);

  it("keeps the active IPv4 subnet routes only", () => {
    expect(routes).toEqual([
      { prefix: "192.168.1.0/24", via: "vm" },
      { prefix: "192.168.1.96/28", via: "lab" },
    ]);
  });

  it("finds the longest prefix that covers an address", () => {
    expect(routeFor("192.168.1.102", routes)).toEqual({ prefix: "192.168.1.96/28", via: "lab" });
    expect(routeFor("192.168.1.20", routes)).toEqual({ prefix: "192.168.1.0/24", via: "vm" });
    expect(routeFor("192.168.2.1", routes)).toBeNull();
    expect(routeFor("not an ip", routes)).toBeNull();
  });
});

describe("routeProblem", () => {
  const node = (name: string, ip: string, online: boolean, id = name): PeerInfo => ({
    id,
    hostName: name,
    dnsName: `${name}.tail1234.ts.net.`,
    os: "linux",
    ips: [ip, `fd7a:115c:a1e0::${ip.split(".")[3]}`],
    primaryRoutes: [],
    online,
    active: false,
    exitNode: false,
    exitNodeOption: false,
    curAddr: "",
    relay: "",
  });
  const iphone = node("iphone", "100.64.0.2", false, "nIPHONE");
  const vm = node("vm", "100.64.0.3", true);
  const peers = [iphone, vm];
  const routes = [{ prefix: "192.168.1.0/24", via: "vm" }];
  const exitOff = { id: "nIPHONE", nodes: [{ id: "nIPHONE", dnsName: iphone.dnsName, hostName: "iphone", online: false }] };
  const exitOn = { id: "nIPHONE", nodes: [{ ...exitOff.nodes[0], online: true }] };

  it("says why a dial can't get anywhere", () => {
    // The exit node (the iPhone's Tailscale) is off: the internet and its LAN aren't reachable.
    expect(routeProblem("gsa.apple.com", peers, routes, exitOff)).toMatch(/exit node iphone is offline/);
    expect(routeProblem("10.0.0.9", peers, routes, exitOff)).toMatch(/exit node iphone is offline/);
    // A tailnet node that's off, by address or by name.
    expect(routeProblem("100.64.0.2", peers, routes, exitOn)).toMatch(/iphone is offline/);
    expect(routeProblem("fd7a:115c:a1e0::2", peers, routes, exitOn)).toMatch(/iphone is offline/);
    expect(routeProblem("iphone.tail1234.ts.net", peers, routes, exitOn)).toMatch(/iphone is offline/);
    expect(routeProblem("100.64.0.99", peers, routes, exitOn)).toMatch(/no node on the tailnet/);
    // No exit node at all.
    expect(routeProblem("gsa.apple.com", peers, routes, { id: "", nodes: [] })).toMatch(/pick an exit node/);
  });

  it("lets dials through when the way is up", () => {
    expect(routeProblem("gsa.apple.com", peers, routes, exitOn)).toBeNull();
    expect(routeProblem("100.64.0.3", peers, routes, exitOff)).toBeNull();
    // A subnet route whose router is online, even with the exit node off.
    expect(routeProblem("192.168.1.20", peers, routes, exitOff)).toBeNull();
    // Online states unknown (the control server doesn't report them): don't guess.
    const unknown = peers.map((p) => ({ ...p, online: false }));
    expect(routeProblem("100.64.0.3", unknown, routes, { ...exitOff })).toBeNull();
    expect(routeProblem("gsa.apple.com", unknown, routes, exitOff)).toBeNull();
  });
});
