import { describe, expect, it } from "vitest";
import { isApplePhoneOs, parseStatusLine, rankCandidates, tailnetPeers } from "./tailnet-peers";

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

describe("isApplePhoneOs", () => {
  it("matches iOS and iPadOS only", () => {
    expect(["iOS", "ios", "iPadOS"].every(isApplePhoneOs)).toBe(true);
    expect(["macOS", "tvOS", "", "linux"].some(isApplePhoneOs)).toBe(false);
  });
});

describe("rankCandidates", () => {
  const peers = tailnetPeers(ROUTES, STATUS, ["100.100.1.1"]);

  it("keeps online iPhones and iPads, closest name first", () => {
    expect(rankCandidates(peers, "My iPhone", "").map((p) => p.name)).toEqual(["my-iphone"]);
  });

  it("puts the remembered address first", () => {
    const more = [...peers, { ip: "100.100.1.7", name: "work-phone", os: "iOS", online: true }];
    expect(rankCandidates(more, "My iPhone", "100.100.1.7").map((p) => p.name)).toEqual(["work-phone", "my-iphone"]);
  });

  it("tries every online node when no OS is known", () => {
    const noOs = peers.map((p) => ({ ...p, os: "" }));
    expect(rankCandidates(noOs, "iPhone", "").map((p) => p.name)).toEqual(["my-iphone", "home-mac", "new-phone"]);
  });
});
