// The pairing helper prints a QR code with a link to the Devices page, the
// addresses it can be reached at, and what the page needs to connect to it
// over WebRTC (src/rtc in https://github.com/sideinstall/PairingHelper):
//   https://sideinstall.github.io/#/devices?pair&helper=192.168.1.10,2001:db8::10&rtc=<ufrag>.<password>.<fingerprint>
// (the port only when it isn't 50891, IPv6 then in brackets; the fingerprint
// is the base64url SHA-256 of the helper's DTLS certificate).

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
 * Which address to type in, when not connecting over WebRTC. Over Tailscale:
 * one a subnet route covers, else IPv6 (an exit node never forwards to private
 * IPv4, nor to its own subnets, IPv6 ones included: this works only when the
 * helper is on another IPv6 prefix than the exit node). Over Wisp: IPv4,
 * which the relay on the LAN reaches.
 */
export function pickHelper(list: HostPort[], mode: string | undefined, routes: SubnetRoute[]): HostPort | null {
  if (!list.length) return null;
  const v6 = list.find((h) => h.host.includes(":"));
  const v4 = list.find((h) => !h.host.includes(":"));
  if (mode === "tailscale") return list.find((h) => routeFor(h.host, routes)) ?? v6 ?? list[0];
  return v4 ?? list[0];
}

/** The helper's WebRTC offer, from the QR code. */
export interface RtcOffer {
  ufrag: string;
  pwd: string;
  /** "AB:CD:…", as SDP has it. */
  fingerprint: string;
}

/** The "rtc=" part of a link's hash; null when absent or malformed. */
export function helperLinkOffer(hash: string): RtcOffer | null {
  const q = hash.indexOf("?");
  if (q < 0) return null;
  const value = new URLSearchParams(hash.slice(q + 1)).get("rtc");
  const m = value && /^([A-Za-z0-9]{4,32})\.([A-Za-z0-9]{22,64})\.([A-Za-z0-9_-]{43})$/.exec(value);
  if (!m) return null;
  const bin = atob(m[3].replace(/-/g, "+").replace(/_/g, "/") + "=");
  const hex = Array.from(bin, (c) => c.charCodeAt(0).toString(16).toUpperCase().padStart(2, "0"));
  return { ufrag: m[1], pwd: m[2], fingerprint: hex.join(":") };
}
