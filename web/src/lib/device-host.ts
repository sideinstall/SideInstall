// Where to reach the iPhone (or iPad) the page runs on, through the page's
// own relay, from what the relay says about the connection (STATUS
// `session`). A device's services take connections from "outside" only, so:
//
// - The relay runs on this device (iSH, or a Swift Playgrounds relay on this
//   iPad): it reaches the device through LocalDevVPN, which loops 10.7.0.1
//   back to the device through its tunnel.
// - The relay is another machine on the same Wi-Fi: the device's Wi-Fi
//   address, which is where the page comes from.
// - The page reaches the relay through a tailnet: the device's tailnet
//   address, which again is where the page comes from.
// - Otherwise (no relay, or one that doesn't say): the address on record.

import type { Endpoints } from "../engine-client/protocol";
import { isCgnat, isIpv4, isLoopback, isPrivateIpv4, sameNetwork } from "./self-ip";

/** LocalDevVPN's address for the device it runs on. */
export const LOCALDEVVPN = "10.7.0.1";

export type HostVia = "localdevvpn" | "lan" | "tailnet" | "stored";

function usable(ip: string | null | undefined): ip is string {
  return !!ip && isIpv4(ip) && !isLoopback(ip) && ip !== "0.0.0.0";
}

/**
 * Whether the relay and the page are on one LAN: the same network, by the
 * prefix the relay lists for its address (public addresses too, as a campus
 * Wi-Fi hands out), or without one, two private addresses in one /24. Not
 * a tailnet's addresses.
 */
export function onOneLan(relayIp: string, peerIp: string, prefix: number | null): boolean {
  if (isCgnat(peerIp) || isCgnat(relayIp) || !sameNetwork(relayIp, peerIp, prefix)) return false;
  return prefix !== null || (isPrivateIpv4(relayIp) && isPrivateIpv4(peerIp));
}

export function thisDeviceHost(ends: Endpoints | null, stored: string): { host: string; via: HostVia } {
  if (!ends?.relay) return { host: stored, via: "stored" };
  const relayIp = usable(ends.relayIp) ? ends.relayIp : null;
  const peerIp = usable(ends.peerIp) ? ends.peerIp : null;
  // The page reached the relay at its own address, or at 10.7.0.1 through
  // LocalDevVPN: the relay runs on this device.
  if (peerIp === LOCALDEVVPN || (relayIp && peerIp === relayIp)) return { host: LOCALDEVVPN, via: "localdevvpn" };
  if (peerIp && isCgnat(peerIp)) return { host: peerIp, via: "tailnet" };
  if (peerIp && relayIp && onOneLan(relayIp, peerIp, ends.relayPrefix)) {
    return { host: peerIp, via: "lan" };
  }
  return { host: stored, via: "stored" };
}
