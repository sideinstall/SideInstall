import { describe, expect, it } from "vitest";
import { iosMajor } from "./ios-version";

const safari = (os: string, version: string) =>
  `Mozilla/5.0 (iPhone; CPU iPhone OS ${os} like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/${version} Mobile/15E148 Safari/604.1`;

describe("iOS version", () => {
  it("reads Safari's version, not the frozen OS part", () => {
    expect(iosMajor(safari("18_6", "27.0"))).toBe(27);
    expect(iosMajor(safari("18_6", "26.1"))).toBe(26);
    expect(iosMajor(safari("17_5", "17.5"))).toBe(17);
  });

  it("knows an iPad asking for desktop sites", () => {
    const ipad = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/27.0 Safari/605.1.15";
    expect(iosMajor(ipad, 5)).toBe(27);
    // The same string on a Mac (no touch) isn't iOS.
    expect(iosMajor(ipad, 0)).toBeNull();
  });

  it("can't tell from other iOS browsers once the OS part is frozen", () => {
    const chrome = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/140.0.7339.122 Mobile/15E148 Safari/604.1";
    expect(iosMajor(chrome)).toBeNull();
    expect(iosMajor(chrome.replace("18_6", "16_7"))).toBe(16);
  });

  it("is null off iOS", () => {
    expect(iosMajor("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36")).toBeNull();
    expect(iosMajor("Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/140.0 Mobile Safari/537.36")).toBeNull();
  });
});
