// The page's direct link to the pairing helper on the LAN: a WebRTC data
// channel (src/rtc in sideinstall/PairingHelper). The helper is ICE-lite; its offer comes
// from the QR code, so the page answers it and checks in, and the answer never
// has to travel back. The channel is pre-negotiated (id 0) and carries the
// same bytes a TCP connection to the helper would.
//
// RTCPeerConnection exists only on the main thread; the engine runs in the
// worker. So the channel is handed to the worker as a MessagePort: ArrayBuffers
// both ways, null for the end.

import type { HostPort } from "./host-port";
import type { RtcOffer } from "./helper-link";

/** The helper's offer, as SDP. */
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

function rtcError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

/** Connections in use, so nothing collects them while only the port is held. */
const live = new Set<RTCPeerConnection>();

/**
 * Connects to the helper. Resolves with the worker's end of the channel (to
 * transfer) once the channel is open; rejects with code "rtc_failed".
 */
export async function openHelperChannel(offer: RtcOffer, candidates: HostPort[], timeoutMs = 20_000): Promise<MessagePort> {
  if (typeof RTCPeerConnection === "undefined") throw rtcError("rtc_failed", "this browser has no WebRTC");
  const pc = new RTCPeerConnection({ iceServers: [] });
  live.add(pc);
  const dc = pc.createDataChannel("siw", { negotiated: true, id: 0, ordered: true });
  dc.binaryType = "arraybuffer";
  const close = () => {
    dc.close();
    pc.close();
    live.delete(pc);
  };
  try {
    await pc.setRemoteDescription({ type: "offer", sdp: offerSdp(offer, candidates) });
    await pc.setLocalDescription(await pc.createAnswer());
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(
        () => reject(rtcError("rtc_failed", `no connection in ${timeoutMs / 1000} s (ICE ${pc.iceConnectionState})`)),
        timeoutMs,
      );
      dc.onopen = () => {
        clearTimeout(timer);
        resolve();
      };
      pc.onconnectionstatechange = () => {
        if (pc.connectionState === "failed") {
          clearTimeout(timer);
          reject(rtcError("rtc_failed", `connection failed (ICE ${pc.iceConnectionState})`));
        }
      };
    });
  } catch (e) {
    close();
    throw (e as { code?: string }).code ? e : rtcError("rtc_failed", String(e));
  }

  const { port1, port2 } = new MessageChannel();
  let ended = false;
  const end = () => {
    if (ended) return;
    ended = true;
    port1.postMessage(null);
    close();
  };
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
    } else if (dc.readyState === "open") {
      dc.send(ev.data as ArrayBuffer);
    }
  };
  return port2;
}
