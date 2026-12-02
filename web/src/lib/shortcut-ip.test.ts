import { describe, expect, it } from "vitest";
import { returnUrl, runUrl, selfIpInHash, withoutSelfIp } from "./shortcut-ip";

describe("shortcut-ip", () => {
  it("runs the shortcut with the return address as its input", () => {
    const back = returnUrl({ origin: "https://example.github.io", pathname: "/" });
    expect(back).toBe("https://example.github.io/#/devices?pair&selfip=");
    expect(runUrl(back)).toBe(
      "shortcuts://run-shortcut?name=Sideinstall%20IP&input=text&text=https%3A%2F%2Fexample.github.io%2F%23%2Fdevices%3Fpair%26selfip%3D",
    );
  });

  it("reads the address the shortcut appended, and only an IPv4", () => {
    expect(selfIpInHash("#/devices?pair&selfip=192.168.1.23")).toBe("192.168.1.23");
    expect(selfIpInHash("#/devices?pair&selfip=")).toBeNull();
    expect(selfIpInHash("#/devices?pair&selfip=fe80::1")).toBeNull();
    expect(selfIpInHash("#/devices?pair")).toBeNull();
  });

  it("drops it from the address", () => {
    expect(withoutSelfIp("#/devices?pair&selfip=192.168.1.23")).toBe("#/devices?pair");
    expect(withoutSelfIp("#/devices?selfip=192.168.1.23&pair")).toBe("#/devices?pair");
  });
});
