import { describe, expect, it } from "vitest";
import { parseHostPort } from "./host-port";

describe("parseHostPort", () => {
  it("uses the default port for a bare IPv4 address", () => {
    expect(parseHostPort("192.168.66.102", 50891)).toEqual({ host: "192.168.66.102", port: 50891 });
    expect(parseHostPort("  10.0.0.5 ", 50891)).toEqual({ host: "10.0.0.5", port: 50891 });
  });

  it("takes the port after a colon", () => {
    expect(parseHostPort("192.168.66.102:50991", 50891)).toEqual({ host: "192.168.66.102", port: 50991 });
    expect(parseHostPort("10.0.0.5:1", 50891)?.port).toBe(1);
    expect(parseHostPort("10.0.0.5:65535", 50891)?.port).toBe(65535);
  });

  it("rejects anything else", () => {
    for (const bad of ["", "host.local", "192.168.1", "192.168.1.300", "10.0.0.5:0", "10.0.0.5:65536", "10.0.0.5:", "[::1]:50891", "10.0.0.5:80:1"]) {
      expect(parseHostPort(bad, 50891), bad).toBeNull();
    }
  });
});
