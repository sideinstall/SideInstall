import { describe, expect, it } from "vitest";
import { helperLinkAddresses, helperLinkOffer, parseHelperInput, pickHelper } from "./helper-link";

describe("helper link", () => {
  it("reads the addresses from the hash", () => {
    expect(helperLinkAddresses("#/devices?pair&helper=192.168.1.10,2001:db8::10", 50891)).toEqual([
      { host: "192.168.1.10", port: 50891 },
      { host: "2001:db8::10", port: 50891 },
    ]);
    expect(helperLinkAddresses("#/devices?pair&helper=192.168.1.10:50892,%5B2001:db8::10%5D:50892,nonsense", 50891)).toEqual([
      { host: "192.168.1.10", port: 50892 },
      { host: "2001:db8::10", port: 50892 },
    ]);
    expect(helperLinkAddresses("#/devices?add", 50891)).toEqual([]);
    expect(helperLinkAddresses("#/devices", 50891)).toEqual([]);
  });

  it("picks what the connection can reach", () => {
    const list = [
      { host: "192.168.1.10", port: 50891 },
      { host: "10.0.0.5", port: 50891 },
      { host: "2001:db8::10", port: 50891 },
    ];
    expect(pickHelper(list, "wisp", [])?.host).toBe("192.168.1.10");
    // Tailscale with only an exit node: IPv6.
    expect(pickHelper(list, "tailscale", [])?.host).toBe("2001:db8::10");
    // A subnet route covering one of them wins.
    expect(pickHelper(list, "tailscale", [{ prefix: "10.0.0.0/24", via: "nas" }])?.host).toBe("10.0.0.5");
    // No IPv6 and no route: the first one.
    expect(pickHelper(list.slice(0, 1), "tailscale", [])?.host).toBe("192.168.1.10");
    expect(pickHelper([], "wisp", [])).toBeNull();
  });

  it("reads the WebRTC offer", () => {
    // 32 bytes 0x00..0x1f.
    const fp = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";
    const offer = helperLinkOffer(`#/devices?pair&helper=192.168.1.10&rtc=abcd1234.abcdefghijklmnopqrstuvwx.${fp}`);
    expect(offer?.ufrag).toBe("abcd1234");
    expect(offer?.pwd).toBe("abcdefghijklmnopqrstuvwx");
    expect(offer?.fingerprint.split(":")).toHaveLength(32);
    expect(offer?.fingerprint.startsWith("00:01:02:03")).toBe(true);
    expect(offer?.fingerprint.endsWith("1E:1F")).toBe(true);
    expect(helperLinkOffer("#/devices?pair&helper=192.168.1.10")).toBeNull();
    expect(helperLinkOffer(`#/devices?rtc=ab.cd.${fp}`)).toBeNull();
  });

  it("takes a link from any site, or an address", () => {
    const rtc = "abcdefgh.abcdefghijklmnopqrstuvwx.0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
    const link = parseHelperInput(`https://example.test/sub/#/devices?pair&helper=192.168.1.10,%5B2001:db8::10%5D:50892&rtc=${rtc}`, 50891);
    expect(link).toMatchObject({
      kind: "link",
      candidates: [
        { host: "192.168.1.10", port: 50891 },
        { host: "2001:db8::10", port: 50892 },
      ],
      offer: { ufrag: "abcdefgh" },
    });
    expect(parseHelperInput("devices?pair&helper=10.0.0.2", 50891)).toMatchObject({ kind: "link", offer: null });
    expect(parseHelperInput(" 10.0.0.2:6000 ", 50891)).toEqual({ kind: "address", address: { host: "10.0.0.2", port: 6000 } });
    expect(parseHelperInput("https://example.test/#/devices?pair", 50891)).toBeNull();
    expect(parseHelperInput("hello", 50891)).toBeNull();
    expect(parseHelperInput("", 50891)).toBeNull();
  });
});
