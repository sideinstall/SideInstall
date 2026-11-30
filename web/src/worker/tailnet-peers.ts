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

import type { TailnetPeer } from "../engine-client/protocol";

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
export function tailnetPeers(routes: RouteEntry[], statusText: string, selfIps: string[]): TailnetPeer[] {
  const self = new Set(selfIps.filter(Boolean));
  const byIp = new Map<string, StatusLine>();
  for (const line of statusText.split("\n")) {
    const s = parseStatusLine(line);
    if (s && !self.has(s.ip)) byIp.set(s.ip, s);
  }

  const peers = new Map<string, TailnetPeer>();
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

/** iOS and iPadOS nodes (Tailscale reports both as "iOS"). */
export function isApplePhoneOs(os: string): boolean {
  return /^(ios|ipados)$/i.test(os);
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
 * Where to look for an iPhone: the online iPhone/iPad nodes (all online
 * nodes when the status gave no OS at all), the remembered address first,
 * then names closest to the device's.
 */
export function rankCandidates(peers: TailnetPeer[], deviceName: string, currentHost: string): TailnetPeer[] {
  const online = peers.filter((p) => p.online);
  const anyOs = peers.some((p) => p.os);
  const pool = anyOs ? online.filter((p) => isApplePhoneOs(p.os)) : online;
  const score = (p: TailnetPeer) => (p.ip === currentHost ? 10 : 0) + nameScore(deviceName, p.name);
  return [...pool].sort((a, b) => score(b) - score(a));
}
