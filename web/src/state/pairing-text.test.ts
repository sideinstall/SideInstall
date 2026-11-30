import { describe, expect, it } from "vitest";
import { pairingBytesFromText } from "./pairing-text";

const XML = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>identifier</key><string>ABC</string></dict></plist>`;

const b64 = (s: string | Uint8Array) =>
  btoa(String.fromCharCode(...(typeof s === "string" ? new TextEncoder().encode(s) : s)));

describe("pairingBytesFromText", () => {
  it("takes plist XML as is", () => {
    expect(new TextDecoder().decode(pairingBytesFromText(`\n  ${XML}\n`)!)).toBe(XML);
    expect(pairingBytesFromText('<plist version="1.0"><dict/></plist>')).not.toBeNull();
  });

  it("decodes base64 of XML, wrapped or URL-safe", () => {
    const enc = b64(XML);
    const wrapped = enc.match(/.{1,60}/g)!.join("\n");
    expect(new TextDecoder().decode(pairingBytesFromText(wrapped)!)).toBe(XML);
    const urlSafe = enc.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    expect(new TextDecoder().decode(pairingBytesFromText(urlSafe)!)).toBe(XML);
  });

  it("decodes base64 of a binary plist", () => {
    const bin = new Uint8Array([...new TextEncoder().encode("bplist00"), 0xd0, 0x08]);
    expect(pairingBytesFromText(b64(bin))).toEqual(bin);
  });

  it("rejects anything else", () => {
    expect(pairingBytesFromText("")).toBeNull();
    expect(pairingBytesFromText("hello world")).toBeNull();
    expect(pairingBytesFromText(b64("not a plist at all"))).toBeNull();
    expect(pairingBytesFromText('{"identifier": "ABC"}')).toBeNull();
  });
});
