import { describe, expect, it } from "vitest";
import { parseRelayLink } from "./relay-rtc";

const FP = "q83vEjRWeJq83vEjRWeJq83vEjRWeJq83vEjRWeJq80"; // 43 base64url characters

describe("relay WebRTC links", () => {
  it("reads the addresses and the offer", () => {
    const link = parseRelayLink(`https://sideinstall.github.io/#/settings?relay=192.0.2.10:8791,[2001:db8::10]:8791&rtc=abcd1234.${"p".repeat(24)}.${FP}`);
    expect(link?.candidates).toEqual([
      { host: "192.0.2.10", port: 8791 },
      { host: "2001:db8::10", port: 8791 },
    ]);
    expect(link?.offer.ufrag).toBe("abcd1234");
    expect(link?.offer.pwd).toBe("p".repeat(24));
    expect(link?.offer.fingerprint).toMatch(/^([0-9A-F]{2}:){31}[0-9A-F]{2}$/);
  });

  it("needs ports, an offer and an address", () => {
    expect(parseRelayLink(`#/settings?relay=192.0.2.10&rtc=abcd1234.${"p".repeat(24)}.${FP}`)).toBeNull();
    expect(parseRelayLink("#/settings?relay=192.0.2.10:8791")).toBeNull();
    expect(parseRelayLink("wss://relay.example.ts.net/wisp/")).toBeNull();
  });
});
