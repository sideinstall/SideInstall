import { describe, expect, it } from "vitest";
import { answerText, linkOffer, parseAnswerText, parseRelayLink } from "./relay-rtc";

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

  it("tells a pairing-only relay from one for the page's connection", () => {
    const rtc = `abcd1234.${"p".repeat(24)}.${FP}`;
    expect(parseRelayLink(`https://x.test/#/devices?pair&relay=192.0.2.10:50891&rtc=${rtc}`)?.pairing).toBe(true);
    expect(parseRelayLink(`https://x.test/#/settings?relay=192.0.2.10:8791&rtc=${rtc}`)?.pairing).toBe(false);
  });

  it("reads the WebRTC offer", () => {
    // 32 bytes 0x00..0x1f.
    const fp = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";
    const offer = linkOffer(`#/devices?pair&relay=192.0.2.10:50891&rtc=abcd1234.abcdefghijklmnopqrstuvwx.${fp}`);
    expect(offer?.ufrag).toBe("abcd1234");
    expect(offer?.pwd).toBe("abcdefghijklmnopqrstuvwx");
    expect(offer?.fingerprint.split(":")).toHaveLength(32);
    expect(offer?.fingerprint.startsWith("00:01:02:03")).toBe(true);
    expect(offer?.fingerprint.endsWith("1E:1F")).toBe(true);
    expect(linkOffer("#/devices?pair&relay=192.0.2.10:50891")).toBeNull();
    expect(linkOffer(`#/devices?rtc=ab.cd.${fp}`)).toBeNull();
  });

  it("writes the page's answer as one line a relay can read", () => {
    const fp = Array.from({ length: 32 }, (_, i) => i.toString(16).toUpperCase().padStart(2, "0")).join(":");
    const sdp = [
      "v=0",
      "a=ice-ufrag:Ab+/",
      "a=ice-pwd:0123456789abcdefghijklmn",
      `a=fingerprint:sha-256 ${fp}`,
      "a=candidate:1 1 udp 2113937151 3c1a9b2e-1111-2222-3333-444455556666.local 54321 typ host generation 0",
      "a=candidate:2 1 udp 2113939711 2001:db8::20 54322 typ host generation 0",
      "a=candidate:3 1 tcp 1518280447 192.0.2.20 9 typ host tcptype active",
      "a=candidate:1 1 udp 2113937151 3c1a9b2e-1111-2222-3333-444455556666.local 54321 typ host generation 0",
      "",
    ].join("\r\n");
    const line = answerText(sdp)!;
    expect(line).toBe(
      "siw-answer:1.Ab+/.0123456789abcdefghijklmn.AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8." +
        "3c1a9b2e-1111-2222-3333-444455556666.local:54321,[2001:db8::20]:54322",
    );
    expect(parseAnswerText(line)).toEqual({
      ufrag: "Ab+/",
      pwd: "0123456789abcdefghijklmn",
      fingerprint: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
      candidates: ["3c1a9b2e-1111-2222-3333-444455556666.local:54321", "[2001:db8::20]:54322"],
    });
    // Nothing to knock on yet, or not an answer at all.
    expect(answerText(sdp.replace(/^a=candidate.*$/gm, ""))).toBeNull();
    expect(parseAnswerText("siw-answer:2.a.b.c.d")).toBeNull();
  });
});
