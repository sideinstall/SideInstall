// The pairing helper prints a QR code with a link to the Devices page and
// the addresses it can be reached at, so nobody has to type an IPv6 address:
//   https://sideinstall.github.io/#/devices?pair&helper=192.168.1.10,2001:db8::10
// (the port only when it isn't 50891, IPv6 then in brackets).

import type { SubnetRoute } from "../engine-client/protocol";
import { routeFor } from "../worker/tailnet-peers";
import { parseHostPort, type HostPort } from "./host-port";

/** The helper addresses in a link's hash; none when it has no "helper=". */
export function helperLinkAddresses(hash: string, defaultPort: number): HostPort[] {
  const q = hash.indexOf("?");
  if (q < 0) return [];
  const value = new URLSearchParams(hash.slice(q + 1)).get("helper");
  if (!value) return [];
  return value
    .split(",")
    .map((s) => parseHostPort(s, defaultPort))
    .filter((h): h is HostPort => h !== null);
}

/**
 * Which address to try first. Over Tailscale: one a subnet route covers,
 * else IPv6 (an exit node carries it, but doesn't reach its own LAN's IPv4).
 * Over Wisp: IPv4, which the relay on the LAN reaches.
 */
export function pickHelper(list: HostPort[], mode: string | undefined, routes: SubnetRoute[]): HostPort | null {
  if (!list.length) return null;
  const v6 = list.find((h) => h.host.includes(":"));
  const v4 = list.find((h) => !h.host.includes(":"));
  if (mode === "tailscale") return list.find((h) => routeFor(h.host, routes)) ?? v6 ?? list[0];
  return v4 ?? list[0];
}
