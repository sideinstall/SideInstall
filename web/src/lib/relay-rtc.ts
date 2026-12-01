// A Wisp relay's WebRTC entry (WISPProxy --rtc, docs/sockets.md there): for a
// relay on the LAN with no certificate Safari trusts. The relay prints a link
// with its addresses and what WebRTC needs, as the pairing helper does:
//   https://sideinstall.github.io/#/settings?relay=192.0.2.10:8791,…&rtc=<ufrag>.<password>.<fingerprint>
// The DTLS certificate's fingerprint is in the link, so no CA is involved;
// the link's password is the credential.
//
// The relay is ICE-lite, so the page answers the offer built from the link
// and the answer never travels back (lib/helper-rtc.ts). Unlike the helper's
// byte stream, each data channel message here is one Wisp packet. The
// channel goes to the engine Worker as a MessagePort: ArrayBuffers both ways,
// null for the end. This side paces the channel: the Worker can't see its
// buffer.

import { helperLinkOffer, type RtcOffer } from "./helper-link";
import { offerSdp } from "./helper-rtc";
import { parseHostPort, type HostPort } from "./host-port";

/** Packets queue here while the channel holds more than this. */
const HIGH_WATER = 4 * 1024 * 1024;
const LOW_WATER = 1024 * 1024;

export interface RelayLink {
  candidates: HostPort[];
  offer: RtcOffer;
}

/** A relay's WebRTC link ("…?relay=ip:port,…&rtc=…", any site's), or null. */
export function parseRelayLink(text: string): RelayLink | null {
  const t = text.trim();
  const q = t.indexOf("?");
  if (q < 0) return null;
  const hash = t.includes("#") ? t.slice(t.indexOf("#")) : t.slice(q);
  const query = hash.slice(hash.indexOf("?") + 1);
  const relay = new URLSearchParams(query).get("relay");
  const offer = helperLinkOffer(hash);
  if (!relay || !offer) return null;
  const candidates = relay
    .split(",")
    .map((s) => parseHostPort(s, 0))
    .filter((h): h is HostPort => h !== null && h.port > 0);
  return candidates.length ? { candidates, offer } : null;
}

function rtcError(message: string): Error {
  return Object.assign(new Error(message), { code: "rtc_failed" });
}

/** Connections in use, so nothing collects them while only the port is held. */
const live = new Set<RTCPeerConnection>();

/**
 * Connects to the relay at `link`. Resolves with the Worker's end of the
 * channel (to transfer) once it is open; rejects with code "rtc_failed".
 */
export async function openRelayChannel(link: string, timeoutMs = 20_000): Promise<MessagePort> {
  const parsed = parseRelayLink(link);
  if (!parsed) throw rtcError("not a relay link: it needs relay=<address:port> and rtc=<…>");
  if (typeof RTCPeerConnection === "undefined") throw rtcError("this browser has no WebRTC");
  const pc = new RTCPeerConnection({ iceServers: [] });
  live.add(pc);
  const dc = pc.createDataChannel("wisp", { negotiated: true, id: 0, ordered: true });
  dc.binaryType = "arraybuffer";
  dc.bufferedAmountLowThreshold = LOW_WATER;
  const close = () => {
    dc.close();
    pc.close();
    live.delete(pc);
  };
  try {
    await pc.setRemoteDescription({ type: "offer", sdp: offerSdp(parsed.offer, parsed.candidates) });
    await pc.setLocalDescription(await pc.createAnswer());
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(
        () => reject(rtcError(`no connection to the relay in ${timeoutMs / 1000} s (ICE ${pc.iceConnectionState})`)),
        timeoutMs,
      );
      dc.onopen = () => {
        clearTimeout(timer);
        resolve();
      };
      pc.onconnectionstatechange = () => {
        if (pc.connectionState === "failed") {
          clearTimeout(timer);
          reject(rtcError(`the connection to the relay failed (ICE ${pc.iceConnectionState})`));
        }
      };
    });
  } catch (e) {
    close();
    throw (e as { code?: string }).code ? e : rtcError(String(e));
  }

  const { port1, port2 } = new MessageChannel();
  let ended = false;
  const queue: ArrayBuffer[] = [];
  const end = () => {
    if (ended) return;
    ended = true;
    queue.length = 0;
    port1.postMessage(null);
    close();
  };
  const flush = () => {
    while (queue.length && dc.readyState === "open" && dc.bufferedAmount < HIGH_WATER) {
      dc.send(queue.shift()!);
    }
  };
  dc.onbufferedamountlow = flush;
  dc.onmessage = (ev) => {
    const data = ev.data as ArrayBuffer | string;
    const buf = typeof data === "string" ? new TextEncoder().encode(data).buffer : data;
    port1.postMessage(buf, [buf as ArrayBuffer]);
  };
  dc.onclose = end;
  pc.onconnectionstatechange = () => {
    if (pc.connectionState === "failed" || pc.connectionState === "closed") end();
  };
  port1.onmessage = (ev) => {
    if (ev.data === null) {
      ended = true;
      close();
      return;
    }
    if (dc.readyState !== "open") return;
    if (queue.length || dc.bufferedAmount >= HIGH_WATER) queue.push(ev.data as ArrayBuffer);
    else dc.send(ev.data as ArrayBuffer);
  };
  return port2;
}
