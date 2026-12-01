import { describe, expect, it } from "vitest";
import { base64ToBytes, socatCommand, toHex } from "./manual-relay";

describe("manual relay", () => {
  it("shows bytes as hex and reads base64", () => {
    expect(toHex(new Uint8Array([0, 1, 0xab, 0xff]))).toBe("00 01 ab ff");
    expect(base64ToBytes("AAGr/w==")).toEqual(new Uint8Array([0, 1, 0xab, 0xff]));
  });

  it("makes the socat line for each address family", () => {
    expect(socatCommand(50891, 50890)).toBe("socat TCP4-LISTEN:50891,reuseaddr TCP4-LISTEN:50890,reuseaddr");
    expect(socatCommand(6000, 50890, true, false)).toBe("socat TCP6-LISTEN:6000,reuseaddr TCP4-LISTEN:50890,reuseaddr");
  });
});
