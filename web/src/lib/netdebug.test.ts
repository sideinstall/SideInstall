import { describe, expect, it } from "vitest";
import { encodeMessage, hex, isIpLiteral, parseHeaderLines, parseHex, parseTarget, showBytes } from "./netdebug";

const bytes = (s: string) => new TextEncoder().encode(s);

describe("showBytes", () => {
  it("shows printable UTF-8 as text", () => {
    expect(showBytes(bytes("HTTP/1.1 200 OK\r\nX: 中文\r\n"))).toBe("HTTP/1.1 200 OK\nX: 中文\n");
    expect(showBytes(bytes("a\rb"))).toBe("a\\rb");
  });

  it("shows anything else as hex", () => {
    expect(showBytes(Uint8Array.of(0x52, 0x50, 0x00, 0xff))).toBe("52 50 00 ff");
    expect(showBytes(Uint8Array.of(0x01, 0x41))).toBe("01 41");
    expect(hex(Uint8Array.of())).toBe("");
  });
});

describe("parseHex and encodeMessage", () => {
  it("reads hex in the usual spellings", () => {
    expect(parseHex("de ad BE ef")).toEqual(Uint8Array.of(0xde, 0xad, 0xbe, 0xef));
    expect(parseHex("0xde,0xad")).toEqual(Uint8Array.of(0xde, 0xad));
    expect(parseHex("aa:bb\ncc")).toEqual(Uint8Array.of(0xaa, 0xbb, 0xcc));
    expect(parseHex("abc")).toBeNull();
    expect(parseHex("zz")).toBeNull();
  });

  it("adds the line ending to text only", () => {
    expect(encodeMessage("hi", "text", "\r\n")).toEqual(bytes("hi\r\n"));
    expect(encodeMessage("hi", "text", "")).toEqual(bytes("hi"));
    expect(encodeMessage("6869", "hex", "\n")).toEqual(bytes("hi"));
    expect(encodeMessage("6", "hex", "")).toBeNull();
  });
});

describe("parseHeaderLines", () => {
  it("reads Name: value lines", () => {
    expect(parseHeaderLines("Accept: text/html\n\nX-A:  b:c ")).toEqual([
      ["Accept", "text/html"],
      ["X-A", "b:c"],
    ]);
    expect(parseHeaderLines("")).toEqual([]);
  });

  it("says which line is wrong", () => {
    expect(() => parseHeaderLines("Accept: x\nnope")).toThrow(/line 2/);
  });
});

describe("parseTarget", () => {
  it("reads hosts with and without a port", () => {
    expect(parseTarget("192.168.1.23:50891")).toEqual({ host: "192.168.1.23", port: 50891 });
    expect(parseTarget("iphone171")).toEqual({ host: "iphone171", port: 0 });
    expect(parseTarget(" gsa.apple.com:443 ")).toEqual({ host: "gsa.apple.com", port: 443 });
    expect(parseTarget("[fd7a:115c:a1e0::2]:62078")).toEqual({ host: "fd7a:115c:a1e0::2", port: 62078 });
    expect(parseTarget("2001:db8::1")).toEqual({ host: "2001:db8::1", port: 0 });
    expect(parseTarget("[2001:db8::1]")).toEqual({ host: "2001:db8::1", port: 0 });
  });

  it("tells IP literals from names", () => {
    expect(["192.168.1.23", "2001:db8::1", "::1"].every(isIpLiteral)).toBe(true);
    expect(["iphone171", "gsa.apple.com", "1.2.3"].some(isIpLiteral)).toBe(false);
  });

  it("rejects what it can't read", () => {
    for (const bad of ["", "a b", "host:0", "host:70000", "host:", ".x", "http://x"]) expect(parseTarget(bad), bad).toBeNull();
  });
});
