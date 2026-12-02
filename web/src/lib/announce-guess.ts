// Which way to announce "Pair with …" by default, and where to: guessed from
// what the relay says about its session (its own address, and the page's)
// and the iPhone's Wi-Fi address if the page knows it (camera, shortcut,
// typed). The user can always switch; this only picks the starting point.
//
// - broadcast: the mDNS group, from a relay that can send multicast (a
//   computer on the iPhone's Wi-Fi). iOS takes it at any time.
// - unicast: the iPhone's own Wi-Fi address, port 5353, every second. iOS
//   takes it only from its own subnet and within 2 s of asking, but it needs
//   no multicast: it works from an iPad playground or from iSH on the
//   iPhone itself.

import type { AnnounceMode, Endpoints } from "../engine-client/protocol";
import { isCgnat, isIpv4, isLoopback, isPrivateIpv4 } from "./self-ip";

export type Situation =
  /** Tailscale in the page: no relay, nothing to ask. */
  | "no_relay"
  /** Not connected to a relay yet. */
  | "pending"
  /** The relay runs on this iPhone (iSH): it reaches itself. */
  | "same_device"
  /** The relay is another machine on the iPhone's Wi-Fi. */
  | "lan_relay"
  /** The page reaches the relay through a tailnet or the internet. */
  | "remote_relay"
  /** The relay doesn't say (an older one). */
  | "unknown_relay"
  /** Manual Relay on this iPhone (its address is the iPhone's). */
  | "manual_same"
  /** Manual Relay on another device. */
  | "manual_other";

/**
 * ok: works as far as the page can tell. warn: selectable, likely to fail.
 * needs_ip: selectable, but the iPhone's Wi-Fi address is missing. off: not
 * possible on this connection.
 */
export type Availability = "ok" | "warn" | "needs_ip" | "off";

export interface GuessInput {
  method: "relay" | "manual" | "direct";
  /** Direct over Tailscale in the page (no relay). */
  tailscale: boolean;
  /** What the relay said; null until asked. */
  endpoints: Endpoints | null;
  /** The iPhone's Wi-Fi IPv4 the page found or was given (not one guessed from the relay). */
  selfIp: string | null;
  /** Manual Relay: the relay's address the user typed. */
  manualHost?: string | null;
}

export interface Guess {
  situation: Situation;
  broadcast: Availability;
  unicast: Availability;
  preferred: AnnounceMode;
  /** Where unicast goes, and where that came from. */
  target: string | null;
  targetFrom: "relay" | "self" | null;
  /** The page's own address and the one the relay saw differ. */
  mismatch: boolean;
}

function usable(ip: string | null | undefined): ip is string {
  return !!ip && isIpv4(ip) && !isLoopback(ip) && ip !== "0.0.0.0";
}

/** a and b in one network of `prefix` bits (/24 when unknown). */
function sameNetwork(a: string, b: string, prefix: number | null): boolean {
  const bits = prefix && prefix > 0 && prefix <= 32 ? prefix : 24;
  const n = (ip: string) => ip.split(".").reduce((acc, o) => (acc << 8) + Number(o), 0) >>> 0;
  const mask = bits === 32 ? 0xffffffff : (~((1 << (32 - bits)) - 1) >>> 0);
  return ((n(a) & mask) >>> 0) === ((n(b) & mask) >>> 0);
}

function fromSelf(self: string | null): Pick<Guess, "unicast" | "target" | "targetFrom"> {
  return self ? { unicast: "ok", target: self, targetFrom: "self" } : { unicast: "needs_ip", target: null, targetFrom: null };
}

export function guessAnnounce(input: GuessInput): Guess {
  const self = usable(input.selfIp) ? input.selfIp : null;
  const base = { mismatch: false };

  if (input.method === "manual") {
    const host = input.manualHost?.trim() ?? "";
    if (self && host === self) {
      // A relay app on this iPhone: it has no multicast unless it has the entitlement.
      return { ...base, situation: "manual_same", broadcast: "warn", ...fromSelf(self), preferred: "unicast" };
    }
    return { ...base, situation: "manual_other", broadcast: "ok", ...fromSelf(self), preferred: "broadcast" };
  }

  if (input.method === "direct" && input.tailscale) {
    return { ...base, situation: "no_relay", broadcast: "ok", unicast: "off", preferred: "broadcast", target: null, targetFrom: null };
  }

  const ends = input.endpoints;
  if (!ends) return { ...base, situation: "pending", broadcast: "ok", ...fromSelf(self), preferred: "broadcast" };
  if (!ends.relay) {
    return { ...base, situation: "no_relay", broadcast: "ok", unicast: "off", preferred: "broadcast", target: null, targetFrom: null };
  }

  const relayIp = usable(ends.relayIp) ? ends.relayIp : null;
  const peerIp = usable(ends.peerIp) ? ends.peerIp : null;

  if (relayIp && (peerIp === relayIp || self === relayIp)) {
    // The page reached a relay on its own address: iSH on this iPhone. No multicast there.
    return {
      situation: "same_device",
      broadcast: "warn",
      unicast: "ok",
      preferred: "unicast",
      target: relayIp,
      targetFrom: "relay",
      mismatch: !!self && self !== relayIp,
    };
  }

  if (relayIp && peerIp && isPrivateIpv4(relayIp) && isPrivateIpv4(peerIp) && sameNetwork(relayIp, peerIp, ends.relayPrefix)) {
    // Another machine on the iPhone's Wi-Fi: the page came from the iPhone's Wi-Fi address.
    return {
      situation: "lan_relay",
      broadcast: "ok",
      unicast: "ok",
      preferred: "broadcast",
      target: self ?? peerIp,
      targetFrom: self ? "self" : "relay",
      mismatch: !!self && self !== peerIp,
    };
  }

  if (peerIp && (isCgnat(peerIp) || !isPrivateIpv4(peerIp) || (relayIp && !sameNetwork(relayIp, peerIp, ends.relayPrefix)))) {
    // Through a tailnet or the internet: the address the relay saw isn't the iPhone's Wi-Fi one.
    return { ...base, situation: "remote_relay", broadcast: "ok", ...fromSelf(self), preferred: "broadcast" };
  }

  return { ...base, situation: "unknown_relay", broadcast: "ok", ...fromSelf(self), preferred: "broadcast" };
}
