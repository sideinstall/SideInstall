import { describe, expect, it } from "vitest";
import { modelFamily, osFamily, parseStatusLine, pickList, routeFor, subnetRoutes, suggestHost, tailnetPeers } from "./tailnet-peers";

// Shaped like `tailscale status`: IP, name, owner, OS, detail.
const STATUS = [
  "100.100.1.1     sideinstall-web      me@          js      -",
  "100.100.1.2     my-iphone            me@          iOS     active; relay \"tok\", tx 1200 rx 3400",
  "100.100.1.3     home-mac             me@          macOS   idle; offers exit node",
  "100.100.1.4     old-ipad             me@          iOS     offline",
  "100.100.1.5     router               tagged-devices linux idle; offers exit node; offline",
  "fd7a:115c:a1e0::9 v6-only           me@          linux   -",
  "",
  "# Health check:",
  "#     - not connected to home DERP region 1",
].join("\n");

const ROUTES = [
  { prefix: "0.0.0.0/0", via: "home-mac.tail1234.ts.net." },
  { prefix: "100.100.1.1/32", via: "self" },
  { prefix: "100.100.1.2/32", via: "my-iphone.tail1234.ts.net." },
  { prefix: "100.100.1.3/32", via: "home-mac.tail1234.ts.net." },
  { prefix: "100.100.1.4/32", via: "old-ipad.tail1234.ts.net." },
  { prefix: "100.100.1.5/32", via: "router.tail1234.ts.net." },
  { prefix: "192.168.1.0/24", via: "router.tail1234.ts.net." },
  { prefix: "fd7a:115c:a1e0::2/128", via: "my-iphone.tail1234.ts.net." },
  { prefix: "100.100.1.6/32", via: "new-phone.tail1234.ts.net." },
];

describe("parseStatusLine", () => {
  it("reads IP, short name, OS and online state", () => {
    expect(parseStatusLine(STATUS.split("\n")[1])).toEqual({ ip: "100.100.1.2", name: "my-iphone", os: "iOS", online: true });
    expect(parseStatusLine(STATUS.split("\n")[3])).toMatchObject({ os: "iOS", online: false });
    expect(parseStatusLine(STATUS.split("\n")[4])).toMatchObject({ os: "linux", online: false });
  });

  it("takes quoted names and full DNS names", () => {
    expect(parseStatusLine('100.100.1.7  "Jo\'s iPhone"  me@  iOS  -')).toMatchObject({ name: "Jo's iPhone", os: "iOS" });
    expect(parseStatusLine("100.100.1.8  phone.tail1234.ts.net.  me@  iOS  -")).toMatchObject({ name: "phone" });
  });

  it("skips headers, health warnings and blanks", () => {
    expect(parseStatusLine("")).toBeNull();
    expect(parseStatusLine("# Health check:")).toBeNull();
    expect(parseStatusLine("IP  HOSTNAME  OWNER  OS  STATUS")).toBeNull();
  });

  it("leaves the OS empty when no column names one", () => {
    expect(parseStatusLine("100.100.1.9  thing  me@  -")).toMatchObject({ os: "", online: true });
  });
});

describe("tailnetPeers", () => {
  it("lists peers from the routes with OS and state from the status text", () => {
    const peers = tailnetPeers(ROUTES, STATUS, ["100.100.1.1", "fd7a:115c:a1e0::1"]);
    expect(peers).toEqual([
      { ip: "100.100.1.3", name: "home-mac", os: "macOS", online: true },
      { ip: "100.100.1.2", name: "my-iphone", os: "iOS", online: true },
      // In the routes but not (yet) in the status text: unknown OS, assumed online.
      { ip: "100.100.1.6", name: "new-phone", os: "", online: true },
      { ip: "100.100.1.4", name: "old-ipad", os: "iOS", online: false },
      { ip: "100.100.1.5", name: "router", os: "linux", online: false },
    ]);
  });

  it("falls back to the status text alone", () => {
    const peers = tailnetPeers([], STATUS, ["100.100.1.1"]);
    expect(peers.map((p) => p.name)).toEqual(["home-mac", "my-iphone", "old-ipad", "router"]);
  });

  it("is empty before the node runs", () => {
    expect(tailnetPeers([], "", [])).toEqual([]);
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
    ...tailnetPeers(ROUTES, STATUS, ["100.100.1.1"]),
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
    { prefix: "192.168.66.0/24", via: "vm.tail1234.ts.net.", isPrimary: true, isExitRoute: false },
    { prefix: "192.168.66.0/24", via: "backup.tail1234.ts.net.", isPrimary: false, isExitRoute: false },
    { prefix: "192.168.66.96/28", via: "lab.tail1234.ts.net.", isPrimary: true, isExitRoute: false },
    { prefix: "fd00::/64", via: "vm.tail1234.ts.net.", isPrimary: true, isExitRoute: false },
  ]);

  it("keeps the active IPv4 subnet routes only", () => {
    expect(routes).toEqual([
      { prefix: "192.168.66.0/24", via: "vm" },
      { prefix: "192.168.66.96/28", via: "lab" },
    ]);
  });

  it("finds the longest prefix that covers an address", () => {
    expect(routeFor("192.168.66.102", routes)).toEqual({ prefix: "192.168.66.96/28", via: "lab" });
    expect(routeFor("192.168.66.20", routes)).toEqual({ prefix: "192.168.66.0/24", via: "vm" });
    expect(routeFor("192.168.67.1", routes)).toBeNull();
    expect(routeFor("not an ip", routes)).toBeNull();
  });
});
