import { describe, expect, it } from "vitest";
import { formatHostPort, parseHostPort } from "./host-port";

describe("parseHostPort", () => {
  it("uses the default port for a bare IPv4 address", () => {
    expect(parseHostPort("192.168.1.23", 50891)).toEqual({ host: "192.168.1.23", port: 50891 });
    expect(parseHostPort("  10.0.0.5 ", 50891)).toEqual({ host: "10.0.0.5", port: 50891 });
  });

  it("takes the port after a colon", () => {
    expect(parseHostPort("192.168.1.23:50991", 50891)).toEqual({ host: "192.168.1.23", port: 50991 });
    expect(parseHostPort("10.0.0.5:1", 50891)?.port).toBe(1);
    expect(parseHostPort("10.0.0.5:65535", 50891)?.port).toBe(65535);
  });

  it("takes IPv6, bare or in brackets with a port", () => {
    expect(parseHostPort("2001:db8::66", 50891)).toEqual({ host: "2001:db8::66", port: 50891 });
    expect(parseHostPort("[2001:db8::66]:50991", 50891)).toEqual({ host: "2001:db8::66", port: 50991 });
    expect(parseHostPort("[fe80::1]", 50891)).toEqual({ host: "fe80::1", port: 50891 });
    expect(parseHostPort("::ffff:192.168.1.2", 50891)?.host).toBe("::ffff:192.168.1.2");
  });

  it("formats back for display", () => {
    expect(formatHostPort({ host: "192.168.1.2", port: 50891 }, 50891)).toBe("192.168.1.2");
    expect(formatHostPort({ host: "192.168.1.2", port: 1 }, 50891)).toBe("192.168.1.2:1");
    expect(formatHostPort({ host: "2001:db8::66", port: 50991 }, 50891)).toBe("[2001:db8::66]:50991");
  });

  it("rejects anything else", () => {
    for (const bad of ["", "host.local", "192.168.1", "192.168.1.300", "10.0.0.5:0", "10.0.0.5:65536", "10.0.0.5:", "2001:db8::66:50891:1:2:3:4:5", "1::2::3", "[gg::1]", "10.0.0.5:80:1"]) {
      expect(parseHostPort(bad, 50891), bad).toBeNull();
    }
  });
});
