// A Wisp relay's WebRTC entry (WISPProxy --rtc or --pairing, or the Swift
// relay; docs/sockets.md in WISPProxy): for a relay on the LAN with no
// certificate Safari trusts. The relay prints a link with its addresses and
// what WebRTC needs:
//   https://sideinstall.github.io/#/settings?relay=192.0.2.10:8791,…&rtc=<ufrag>.<password>.<fingerprint>
//   https://sideinstall.github.io/#/devices?pair&relay=192.0.2.10:50891,…&rtc=…   (pairing only)
// The DTLS certificate's fingerprint is in the link (base64url SHA-256), so
// no CA is involved; the link's password is the credential.
//
// The relay is ICE-lite: the page builds its offer from the link, answers it
// and checks in, and the answer never has to travel back (an ICE-lite peer
// only answers checks, which are signed with its password). Each data
// channel message is one Wisp packet. The channel goes to the engine Worker
// as a MessagePort: ArrayBuffers both ways, null for the end. This side
// paces the channel: the Worker can't see its buffer.

import { parseHostPort, type HostPort } from "./host-port";

/** What WebRTC needs from the link: the relay's ICE credentials and certificate. */
export interface RtcOffer {
  ufrag: string;
  pwd: string;
  /** "AB:CD:…", as SDP has it. */
  fingerprint: string;
}

/** The "rtc=" part of a link's hash; null when absent or malformed. */
export function linkOffer(hash: string): RtcOffer | null {
  const q = hash.indexOf("?");
  if (q < 0) return null;
  const value = new URLSearchParams(hash.slice(q + 1)).get("rtc");
  const m = value && /^([A-Za-z0-9]{4,32})\.([A-Za-z0-9]{22,64})\.([A-Za-z0-9_-]{43})$/.exec(value);
  if (!m) return null;
  const bin = atob(m[3].replace(/-/g, "+").replace(/_/g, "/") + "=");
  const hex = Array.from(bin, (c) => c.charCodeAt(0).toString(16).toUpperCase().padStart(2, "0"));
  return { ufrag: m[1], pwd: m[2], fingerprint: hex.join(":") };
}

/** The relay's offer, as SDP. */
export function offerSdp(offer: RtcOffer, candidates: HostPort[], session = Date.now()): string {
  const lines = [
    "v=0",
    `o=- ${session} 2 IN IP4 127.0.0.1`,
    "s=-",
    "t=0 0",
    "a=group:BUNDLE 0",
    "a=ice-lite",
    "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
    "c=IN IP4 0.0.0.0",
    `a=ice-ufrag:${offer.ufrag}`,
    `a=ice-pwd:${offer.pwd}`,
    `a=fingerprint:sha-256 ${offer.fingerprint}`,
    "a=setup:passive",
    "a=mid:0",
    "a=sctp-port:5000",
    "a=max-message-size:262144",
    ...candidates.map((c, i) => `a=candidate:${i + 1} 1 udp ${2130706431 - i} ${c.host} ${c.port} typ host`),
    "a=end-of-candidates",
  ];
  return lines.join("\r\n") + "\r\n";
}

// When the relay's host lets nothing in (a firewall), the page's checks
// never arrive. Then the page shows its answer, short enough to type or
// scan: the relay sends signed checks to the page's candidates, which opens
// its firewall for them, and the page's own checks get through (WISPProxy's
// docs/sockets.md, "Answer"):
//   siw-answer:1.<ufrag>.<pwd>.<fingerprint base64url>.<host:port>,<host:port>…
// Hosts may be mDNS names (<uuid>.local): Safari hides local addresses
// unless the page has camera or microphone access.

/** Waiting this long without a connection shows the answer. */
const ANSWER_AFTER_MS = 4000;
/** With the answer shown, how long to wait for the relay to knock. */
const ANSWER_WAIT_MS = 75_000;

/** The page's answer as one line, from its local description; null while it lacks a part. */
export function answerText(sdp: string): string | null {
  const ufrag = /^a=ice-ufrag:(\S+)/m.exec(sdp)?.[1];
  const pwd = /^a=ice-pwd:(\S+)/m.exec(sdp)?.[1];
  const hex = /^a=fingerprint:sha-256 ([0-9A-Fa-f:]+)/m.exec(sdp)?.[1];
  const candidates: string[] = [];
  for (const m of sdp.matchAll(/^a=candidate:\S+ \d+ udp \d+ (\S+) (\d+) typ host/gim)) {
    const host = m[1].includes(":") ? `[${m[1]}]` : m[1];
    const c = `${host}:${m[2]}`;
    if (!candidates.includes(c)) candidates.push(c);
  }
  if (!ufrag || !pwd || !hex || candidates.length === 0) return null;
  if (/[.\s]/.test(ufrag + pwd)) return null;
  const bytes = hex.split(":").map((h) => String.fromCharCode(parseInt(h, 16)));
  const fp = btoa(bytes.join("")).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  return `siw-answer:1.${ufrag}.${pwd}.${fp}.${candidates.join(",")}`;
}

/** An answer line, read back (for tests, and the shape relays expect). */
export function parseAnswerText(text: string): { ufrag: string; pwd: string; fingerprint: string; candidates: string[] } | null {
  const m = /^siw-answer:1\.([^.\s]+)\.([^.\s]+)\.([A-Za-z0-9_-]{43})\.(\S+)$/.exec(text.trim());
  if (!m) return null;
  return { ufrag: m[1], pwd: m[2], fingerprint: m[3], candidates: m[4].split(",").filter(Boolean) };
}

/** Packets queue here while the channel holds more than this. */
const HIGH_WATER = 4 * 1024 * 1024;
const LOW_WATER = 1024 * 1024;

export interface RelayLink {
  candidates: HostPort[];
  offer: RtcOffer;
  /** The link opens the pairing page: a relay for pairing only, beside the page's own connection. */
  pairing: boolean;
}

/** A relay's WebRTC link ("…?relay=ip:port,…&rtc=…", any site's), or null. */
export function parseRelayLink(text: string): RelayLink | null {
  const t = text.trim();
  const q = t.indexOf("?");
  if (q < 0) return null;
  const hash = t.includes("#") ? t.slice(t.indexOf("#")) : t.slice(q);
  const query = hash.slice(hash.indexOf("?") + 1);
  const params = new URLSearchParams(query);
  const relay = params.get("relay");
  const offer = linkOffer(hash);
  if (!relay || !offer) return null;
  const candidates = relay
    .split(",")
    .map((s) => parseHostPort(s, 0))
    .filter((h): h is HostPort => h !== null && h.port > 0);
  return candidates.length ? { candidates, offer, pairing: params.has("pair") } : null;
}

function rtcError(message: string): Error {
  return Object.assign(new Error(message), { code: "rtc_failed" });
}

/** Connections in use, so nothing collects them while only the port is held. */
const live = new Set<RTCPeerConnection>();

/**
 * Connects to the relay at `link`. Resolves with the Worker's end of the
 * channel (to transfer) once it is open; rejects with code "rtc_failed".
 * `onAnswer` gets the page's answer line when the relay hasn't answered in
 * a few seconds (then the wait is longer), and null once that's over.
 */
export async function openRelayChannel(
  link: string,
  onAnswer: (text: string | null) => void = () => {},
  timeoutMs = 20_000,
): Promise<MessagePort> {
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
      let shown = false;
      let timer = setTimeout(
        () => reject(rtcError(`no connection to the relay in ${timeoutMs / 1000} s (ICE ${pc.iceConnectionState})`)),
        timeoutMs,
      );
      // Not connected yet: maybe the relay's firewall. Show the answer, and
      // wait longer for the relay to knock.
      const offerAnswer = setTimeout(() => {
        const text = answerText(pc.localDescription?.sdp ?? "");
        if (!text) return;
        shown = true;
        onAnswer(text);
        clearTimeout(timer);
        timer = setTimeout(
          () => reject(rtcError(`no connection to the relay (ICE ${pc.iceConnectionState}): it didn't take the answer in time`)),
          ANSWER_WAIT_MS,
        );
      }, ANSWER_AFTER_MS);
      const done = () => {
        clearTimeout(timer);
        clearTimeout(offerAnswer);
        if (shown) onAnswer(null);
      };
      dc.onopen = () => {
        done();
        resolve();
      };
      pc.onconnectionstatechange = () => {
        // With the answer out, "failed" isn't the end: the browser still
        // answers a knock from the relay and checks back, and recovers.
        if (pc.connectionState === "failed" && !shown) {
          done();
          reject(rtcError(`the connection to the relay failed (ICE ${pc.iceConnectionState})`));
        }
      };
    });
  } catch (e) {
    onAnswer(null);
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
