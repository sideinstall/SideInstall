// The tailnet's other nodes, for picking a device's address, and the
// tailnet's subnet routes. Our tailscale-web build reports peers as data
// (peers(), with OS and online state); routes come from getRoutes().

import type { NetworkPeer, SubnetRoute } from "../engine-client/protocol";
import type { PeerInfo } from "./tsweb";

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

/** Node name without the tailnet's domain: "my-iphone.tail1234.ts.net." → "my-iphone". */
function shortName(name: string): string {
  return name.replace(/\.$/, "").split(".")[0] || name;
}

/** The peers with an IPv4 tailnet address, named by their machine name, sorted by name. */
export function peersFromInfo(infos: PeerInfo[]): NetworkPeer[] {
  const out: NetworkPeer[] = [];
  for (const p of infos) {
    const ip = p.ips.find(isTailnetIPv4) ?? p.ips.find((a) => /^\d+\.\d+\.\d+\.\d+$/.test(a));
    if (!ip) continue;
    out.push({ ip, name: shortName(p.dnsName) || p.hostName || ip, os: p.os ?? "", online: !!p.online });
  }
  return out.sort((a, b) => a.name.localeCompare(b.name));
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

// --- can a dial go anywhere? ---------------------------------------------------------

/** Tailscale's IPv6 ULA, fd7a:115c:a1e0::/48. */
function isTailnetIPv6(ip: string): boolean {
  return /^fd7a:115c:a1e0:/i.test(ip);
}

/**
 * Why a dial to `host` can't get anywhere right now, or null: the tailnet
 * node it needs (the node with that address, the subnet router, or the exit
 * node) is offline or missing, or there's no exit node for an address
 * outside the tailnet. Checked before dialing, so a connection the user
 * forgot to turn on (Tailscale on the iPhone that is the exit node, say)
 * fails at once instead of after the dial timeout. Online states are only
 * trusted when the control server reports them (some node is online).
 */
export function routeProblem(
  host: string,
  peers: PeerInfo[],
  routes: SubnetRoute[],
  exit: { id: string; nodes: Array<{ id: string; dnsName: string; hostName: string; online: boolean }> },
): string | null {
  const h = host.replace(/^\[|\]$/g, "").toLowerCase();
  const knowsOnline = peers.some((p) => p.online) || exit.nodes.some((n) => n.online);
  const offline = (online: boolean) => knowsOnline && !online;
  const tailnetAddress = isTailnetIPv4(h) || isTailnetIPv6(h);
  const byAddress = peers.find((p) => p.ips.some((ip) => ip.toLowerCase() === h));
  const magicDns = h.endsWith(".ts.net") || h.endsWith(".ts.net.") || !h.includes(".") && !h.includes(":");
  const byName = magicDns ? peers.find((p) => shortName(p.dnsName).toLowerCase() === h.split(".")[0]) : undefined;
  const peer = byAddress ?? byName;
  if (tailnetAddress || peer) {
    if (!peer) return `no node on the tailnet has the address ${host}`;
    return offline(peer.online) ? `${shortName(peer.dnsName) || peer.hostName} is offline on the tailnet` : null;
  }
  const subnet = routeFor(h, routes);
  if (subnet) {
    const router = peers.find((p) => shortName(p.dnsName) === subnet.via);
    return router && offline(router.online) ? `the subnet router ${subnet.via} is offline` : null;
  }
  if (!exit.id) return `nothing on the tailnet routes to ${host}: pick an exit node in Settings › Connection`;
  const node = exit.nodes.find((n) => n.id === exit.id);
  if (node && offline(node.online)) {
    return `the exit node ${shortName(node.dnsName) || node.hostName} is offline: is Tailscale on on that device?`;
  }
  return null;
}
