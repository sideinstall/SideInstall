// This iPhone's Wi-Fi address through a shortcut in the Shortcuts app, the
// other way to get it besides the camera (self-ip.ts). The page opens
// shortcuts://run-shortcut with a return address as its input; the
// shortcut gets the local IPv4 ("Get Current IP Address", Local, IPv4),
// appends it and opens the result. The address only ever travels in the
// URL fragment, never to a server.
//
// Safari opens the result in a new tab, so that tab hands the address to
// the tab that asked: over a BroadcastChannel (answered when that tab is
// alive) and through localStorage (read when that tab comes back to the
// front, in case it was suspended).

import { isIpv4 } from "./self-ip";

/** The shortcut's name in the Shortcuts app: the user names it so. */
export const SHORTCUT_NAME = "Sideinstall IP";

const PARAM = "selfip";
const CHANNEL = "siw-selfip";
const STORE_KEY = "siw.selfip";
/** How long a handed-over address stays good. */
const FRESH_MS = 5 * 60_000;
/** This tab, so it doesn't take its own hand-over. */
const TAB = Math.random().toString(36).slice(2);

/** The page address the shortcut appends the IP to (it opens the pairing view). */
export function returnUrl(location: { origin: string; pathname: string }): string {
  return `${location.origin}${location.pathname}#/devices?pair&${PARAM}=`;
}

/** The shortcuts:// address that runs the shortcut with `returnUrl` as its input. */
export function runUrl(back: string): string {
  return `shortcuts://run-shortcut?name=${encodeURIComponent(SHORTCUT_NAME)}&input=text&text=${encodeURIComponent(back)}`;
}

/** The address a shortcut handed back in `hash`, or null. */
export function selfIpInHash(hash: string): string | null {
  const m = new RegExp(`[?&]${PARAM}=([^&]*)`).exec(hash);
  const ip = m ? decodeURIComponent(m[1]).trim() : "";
  return isIpv4(ip) ? ip : null;
}

/** `hash` without the handed-back address. */
export function withoutSelfIp(hash: string): string {
  return hash.replace(new RegExp(`&${PARAM}=[^&]*`), "").replace(new RegExp(`\\?${PARAM}=[^&]*&?`), "?");
}

interface Handed {
  ip: string;
  at: number;
}

/**
 * In the tab the shortcut opened: hand `ip` to the tab that asked. True when
 * a tab took it at once; it is also left in localStorage for a suspended one.
 */
export function handOver(ip: string, waitMs = 700): Promise<boolean> {
  try {
    localStorage.setItem(STORE_KEY, JSON.stringify({ ip, at: Date.now() } satisfies Handed));
  } catch {
    // Private browsing: the channel alone.
  }
  if (typeof BroadcastChannel === "undefined") return Promise.resolve(false);
  const channel = new BroadcastChannel(CHANNEL);
  const id = Math.random().toString(36).slice(2);
  return new Promise((resolve) => {
    const timer = setTimeout(() => finish(false), waitMs);
    function finish(taken: boolean) {
      clearTimeout(timer);
      channel.close();
      resolve(taken);
    }
    channel.onmessage = (e) => {
      if (e.data?.type === "took" && e.data.id === id) finish(true);
    };
    channel.postMessage({ type: "ip", ip, id, from: TAB });
  });
}

/** An address handed over while this tab wasn't listening (it was suspended), once; null if none. */
export function takeStored(now = Date.now()): string | null {
  try {
    const raw = localStorage.getItem(STORE_KEY);
    if (!raw) return null;
    localStorage.removeItem(STORE_KEY);
    const h = JSON.parse(raw) as Handed;
    return isIpv4(h.ip) && now - h.at < FRESH_MS ? h.ip : null;
  } catch {
    return null;
  }
}

/**
 * In the tab that asked: call `got` with each address a shortcut hands
 * back, live or when this tab comes back to the front. Returns the stop.
 */
export function listen(got: (ip: string) => void): () => void {
  const channel = typeof BroadcastChannel === "undefined" ? null : new BroadcastChannel(CHANNEL);
  if (channel) {
    channel.onmessage = (e) => {
      if (e.data?.type !== "ip" || e.data.from === TAB || !isIpv4(e.data.ip)) return;
      channel.postMessage({ type: "took", id: e.data.id });
      try {
        localStorage.removeItem(STORE_KEY);
      } catch {
        // Nothing stored.
      }
      got(e.data.ip);
    };
  }
  const onVisible = () => {
    if (document.visibilityState !== "visible") return;
    const ip = takeStored();
    if (ip) got(ip);
  };
  document.addEventListener("visibilitychange", onVisible);
  return () => {
    channel?.close();
    document.removeEventListener("visibilitychange", onVisible);
  };
}
