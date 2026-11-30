import { describe, expect, it } from "vitest";
import { helperLinkAddresses, pickHelper } from "./helper-link";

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
});
