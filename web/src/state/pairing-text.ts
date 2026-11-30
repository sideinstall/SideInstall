// A pairing file pasted as text (e.g. copied out of SideStore): either the
// plist's XML itself, or base64 of an XML or binary plist. Returns the
// file's bytes, or null when the text is neither.

const XML_START = /^(<\?xml|<!DOCTYPE plist|<plist)/i;

function isPlist(bytes: Uint8Array): boolean {
  const head = new TextDecoder().decode(bytes.subarray(0, 64)).trimStart();
  return head.startsWith("bplist") || XML_START.test(head);
}

export function pairingBytesFromText(text: string): Uint8Array | null {
  const trimmed = text.replace(/^﻿/, "").trim();
  if (!trimmed) return null;
  if (XML_START.test(trimmed)) return new TextEncoder().encode(trimmed);
  const b64 = trimmed.replace(/\s+/g, "").replace(/-/g, "+").replace(/_/g, "/");
  if (!/^[A-Za-z0-9+/]+=*$/.test(b64)) return null;
  try {
    const bin = atob(b64.padEnd(Math.ceil(b64.length / 4) * 4, "="));
    const bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0));
    return isPlist(bytes) ? bytes : null;
  } catch {
    return null;
  }
}
