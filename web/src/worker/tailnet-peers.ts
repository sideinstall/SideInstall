// The tailnet's other nodes, for finding the iPhone's 100.x address.
//
// tailscale-web 0.1.18 has no structured peer list. Two calls together give
// one:
// - getRoutes(): every peer's AllowedIPs with the peer's node name, which
//   includes its own 100.x/32. Structured, so it is the base list.
// - status(): `tailscale status`-style text, one line per node: IP, name,
//   owner, OS, then the connection detail (active/idle/offline, …). It is the
//   only place with the OS and whether the node is online. Text, so it is
//   read loosely: the IP is the first column and the OS is whichever column
//   names a known OS.

import type { NetworkPeer, SubnetRoute } from "../engine-client/protocol";

export interface RouteEntry {
  prefix: string;
  via: string;
}

/** Tailscale's CGNAT range, 100.64.0.0/10. */
function isTailnetIPv4(ip: string): boolean {
  const m = /^100\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(ip);
  if (!m) return false;
  const [b, c, d] = m.slice(1).map(Number);
  return b >= 64 && b <= 127 && c <= 255 && d <= 255;
}

const IPV4 = /^\d{1,3}(\.\d{1,3}){3}$/;
const IPV6 = /^[0-9a-f:]+:[0-9a-f:]*$/i;

const KNOWN_OS = /^(ios|ipados|tvos|macos|darwin|linux|windows|android|freebsd|openbsd|illumos|plan9|js|wasm)$/i;

/** Node name without the tailnet's domain: "my-iphone.tail1234.ts.net." → "my-iphone". */
function shortName(name: string): string {
  const unquoted = name.replace(/^"(.*)"$/, "$1");
  return unquoted.replace(/\.$/, "").split(".")[0] || unquoted;
}

interface StatusLine {
  ip: string;
  name: string;
  os: string;
  online: boolean;
}

/** One line of the status text, or null for headers, health warnings and blanks. */
export function parseStatusLine(line: string): StatusLine | null {
  const m = /^\s*(\S+)\s+("(?:[^"\\]|\\.)*"|\S+)\s*(.*)$/.exec(line);
  if (!m) return null;
  const [, ip, name, rest] = m;
  if (!IPV4.test(ip) && !IPV6.test(ip)) return null;
  const tokens = rest.split(/\s+/).filter(Boolean);
  // The OS is the second column after the name (after the owner); allow it
  // anywhere in the first few in case the layout differs.
  const os = tokens.slice(0, 3).find((t) => KNOWN_OS.test(t)) ?? "";
  return { ip, name: shortName(name), os, online: !/\boffline\b/.test(rest) };
}

/**
 * The peers, each with its first tailnet IPv4. `selfIps` are this node's own
 * addresses (left out). Peers only in the status text are kept too.
 */
export function tailnetPeers(routes: RouteEntry[], statusText: string, selfIps: string[]): NetworkPeer[] {
  const self = new Set(selfIps.filter(Boolean));
  const byIp = new Map<string, StatusLine>();
  for (const line of statusText.split("\n")) {
    const s = parseStatusLine(line);
    if (s && !self.has(s.ip)) byIp.set(s.ip, s);
  }

  const peers = new Map<string, NetworkPeer>();
  for (const r of routes) {
    if (r.via === "self") continue;
    const [ip, bits] = r.prefix.split("/");
    if (bits !== "32" || !isTailnetIPv4(ip) || self.has(ip) || peers.has(ip)) continue;
    const s = byIp.get(ip);
    peers.set(ip, { ip, name: s?.name || shortName(r.via), os: s?.os ?? "", online: s?.online ?? true });
  }
  for (const s of byIp.values()) {
    if (!peers.has(s.ip) && isTailnetIPv4(s.ip)) peers.set(s.ip, { ...s });
  }
  return [...peers.values()].sort((a, b) => a.name.localeCompare(b.name));
}

// --- which nodes to offer -------------------------------------------------------
//
// The only device type a tailnet node shows is the OS its Tailscale reports
// (Hostinfo.OS): "iOS" for iPhones and iPads alike (the iOS app runs on
// both), "tvOS" for Apple TV. Apple Watch, HomePod and other Apple devices
// without the Tailscale app never join a tailnet, so they never show up.
// The device record knows its own type: pairing gives its model
// ("iPhone17,1", "iPad16,3", "AppleTV14,1").

export type AppleOsFamily = "ios" | "tvos";

/** The Apple OS family of a node's reported OS, or null for anything else. */
export function osFamily(os: string): AppleOsFamily | null {
  if (/^(ios|ipados)$/i.test(os)) return "ios";
  if (/^tvos$/i.test(os)) return "tvos";
  return null;
}

/** The OS family a device model runs; null when the model is unknown (e.g. an imported pairing file). */
export function modelFamily(model: string): AppleOsFamily | null {
  if (/^(iPhone|iPad|iPod)/.test(model)) return "ios";
  if (/^AppleTV/.test(model)) return "tvos";
  return null;
}

/** How alike a device name and a node name are ("Jo's iPhone" and "jos-iphone": very). */
function nameScore(device: string, node: string): number {
  const norm = (x: string) => x.toLowerCase().replace(/[^a-z0-9]/g, "");
  const a = norm(device);
  const b = norm(node);
  if (!a || !b) return 0;
  if (a === b) return 2;
  return a.includes(b) || b.includes(a) ? 1 : 0;
}

/**
 * Nodes to offer as a device's address: those running its OS family (iOS
 * and tvOS when its model is unknown), or every node when the status text
 * gave no OS at all. The current address first, then online before
 * offline, then the closest names.
 */
export function pickList(peers: NetworkPeer[], device: { name: string; model: string; host: string }): NetworkPeer[] {
  const family = modelFamily(device.model);
  const anyOs = peers.some((p) => p.os);
  const pool = anyOs
    ? peers.filter((p) => {
        const f = osFamily(p.os);
        return f !== null && (family === null || f === family);
      })
    : peers;
  const score = (p: NetworkPeer) =>
    (p.ip === device.host ? 100 : 0) + (p.online ? 10 : 0) + nameScore(device.name, p.name);
  return [...pool].sort((a, b) => score(b) - score(a) || a.name.localeCompare(b.name));
}

/**
 * The address to fill in when a device has none: the Tailscale exit node
 * when it is an Apple device of the right kind (an iPhone used as its own
 * exit node, the usual Mode A setup), else the likeliest online Apple node.
 * Empty when nothing is known to be an Apple device: better no guess than
 * a router's address.
 */
export function suggestHost(peers: NetworkPeer[], device: { name: string; model: string }, exitNodeIp = ""): string {
  const family = modelFamily(device.model);
  const fits = (p: NetworkPeer) => {
    const f = osFamily(p.os);
    return f !== null && (family === null || f === family);
  };
  const exit = exitNodeIp ? peers.find((p) => p.ip === exitNodeIp) : undefined;
  if (exit && fits(exit)) return exit.ip;
  return pickList(peers, { ...device, host: "" }).find((p) => p.online && fits(p))?.ip ?? "";
}

// --- subnet routes ---------------------------------------------------------------

function ipv4ToInt(ip: string): number | null {
  const parts = ip.split(".");
  if (parts.length !== 4) return null;
  let n = 0;
  for (const p of parts) {
    if (!/^\d{1,3}$/.test(p) || Number(p) > 255) return null;
    n = n * 256 + Number(p);
  }
  return n;
}

function cidrContains(prefix: string, ip: string): boolean {
  const [net, bitsText] = prefix.split("/");
  const bits = Number(bitsText);
  const a = ipv4ToInt(net);
  const b = ipv4ToInt(ip);
  if (a === null || b === null || !Number.isInteger(bits) || bits < 0 || bits > 32) return false;
  const size = 2 ** (32 - bits);
  return Math.floor(a / size) === Math.floor(b / size);
}

/**
 * The tailnet's IPv4 subnet routes (what subnet routers advertise and the
 * admin console approved), from getRoutes(): not exit routes, not a node's
 * own 100.x, only the active (primary) router for each prefix.
 */
export function subnetRoutes(routes: Array<RouteEntry & { isPrimary?: boolean; isExitRoute?: boolean }>): SubnetRoute[] {
  return routes
    .filter((r) => r.via !== "self" && !r.isExitRoute && r.isPrimary !== false)
    .filter((r) => /^\d{1,3}(\.\d{1,3}){3}\/\d{1,2}$/.test(r.prefix) && !isTailnetIPv4(r.prefix.split("/")[0]))
    .map((r) => ({ prefix: r.prefix, via: shortName(r.via) }));
}

/** The subnet route that reaches this IPv4 address (the longest prefix), if any. */
export function routeFor(ip: string, routes: SubnetRoute[]): SubnetRoute | null {
  let best: SubnetRoute | null = null;
  for (const r of routes) {
    if (!cidrContains(r.prefix, ip)) continue;
    if (!best || Number(r.prefix.split("/")[1]) > Number(best.prefix.split("/")[1])) best = r;
  }
  return best;
}
