// This iPhone's own Wi-Fi address, for announcing by unicast. A page can't
// list its interfaces; WebRTC's host candidates carry the address, but
// WebKit masks them as random .local names until the page has been granted
// the camera or microphone (UserMediaRequest::allow turns the filtering off
// for the document, until it navigates away). With it, the candidates are
// the default route's addresses: Wi-Fi, unless a VPN takes all traffic.

/** IPv4 host candidates in SDP text or candidate lines; .local names (masked ones) left out. */
export function hostAddresses(text: string): string[] {
  const out: string[] = [];
  for (const m of text.matchAll(/candidate:\S+ \d+ udp \d+ (\S+) \d+ typ host/gi)) {
    const ip = m[1];
    if (isIpv4(ip) && !out.includes(ip)) out.push(ip);
  }
  return out;
}

/** Whether SDP text has host candidates that are masked (.local names). */
export function hasMaskedCandidates(text: string): boolean {
  return /candidate:\S+ \d+ udp \d+ \S+\.local \d+ typ host/i.test(text);
}

export function isIpv4(text: string): boolean {
  const parts = text.split(".");
  return parts.length === 4 && parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255);
}

function octets(ip: string): number[] {
  return ip.split(".").map(Number);
}

/** RFC 1918: what a home or office Wi-Fi hands out. */
export function isPrivateIpv4(ip: string): boolean {
  if (!isIpv4(ip)) return false;
  const [a, b] = octets(ip);
  return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168);
}

/** 100.64.0.0/10: Tailscale and carrier-grade NAT, never a Wi-Fi's own address. */
export function isCgnat(ip: string): boolean {
  if (!isIpv4(ip)) return false;
  const [a, b] = octets(ip);
  return a === 100 && b >= 64 && b <= 127;
}

export function isLoopback(ip: string): boolean {
  return ip === "::1" || (isIpv4(ip) && octets(ip)[0] === 127);
}

/** a and b (IPv4) in one network of `prefix` bits (/24 when unknown). */
export function sameNetwork(a: string, b: string, prefix: number | null): boolean {
  const bits = prefix && prefix > 0 && prefix <= 32 ? prefix : 24;
  const n = (ip: string) => ip.split(".").reduce((acc, o) => (acc << 8) + Number(o), 0) >>> 0;
  const mask = bits === 32 ? 0xffffffff : ~((1 << (32 - bits)) - 1) >>> 0;
  return ((n(a) & mask) >>> 0) === ((n(b) & mask) >>> 0);
}

/** The address most likely this iPhone's Wi-Fi IPv4: the first private one; null when none. */
export function pickWifiIpv4(addresses: string[]): string | null {
  return addresses.find(isPrivateIpv4) ?? null;
}

export interface SelfIpResult {
  ip: string | null;
  /** The candidates were masked: the page hasn't been granted the camera. */
  masked: boolean;
}

/**
 * This device's Wi-Fi IPv4 from its WebRTC host candidates. `askCamera`:
 * ask for the camera first and close it at once (the prompt is the cost);
 * without it, this only works after the page used the camera (a QR scan).
 * Throws when the camera is refused or WebRTC is missing.
 */
export async function readSelfIp(askCamera: boolean): Promise<SelfIpResult> {
  if (askCamera) {
    if (!navigator.mediaDevices?.getUserMedia) throw new Error("no camera API");
    const stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    stream.getTracks().forEach((t) => t.stop());
  }
  if (typeof RTCPeerConnection === "undefined") throw new Error("this browser has no WebRTC");
  const pc = new RTCPeerConnection({ iceServers: [] });
  let lines = "";
  try {
    pc.createDataChannel("ip");
    const done = new Promise<void>((resolve) => {
      const timer = setTimeout(resolve, 3000);
      pc.onicecandidate = (e) => {
        if (e.candidate) lines += `${e.candidate.candidate}\n`;
        else {
          clearTimeout(timer);
          resolve();
        }
      };
    });
    await pc.setLocalDescription(await pc.createOffer());
    await done;
    lines += pc.localDescription?.sdp ?? "";
  } finally {
    pc.close();
  }
  const ip = pickWifiIpv4(hostAddresses(lines));
  return { ip, masked: !ip && hasMaskedCandidates(lines) };
}
