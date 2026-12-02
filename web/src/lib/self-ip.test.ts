import { describe, expect, it } from "vitest";
import { hasMaskedCandidates, hostAddresses, isCgnat, isPrivateIpv4, pickWifiIpv4 } from "./self-ip";

const SDP = [
  "a=candidate:1 1 udp 2122260223 192.168.1.23 61234 typ host generation 0",
  "a=candidate:2 1 udp 2122194687 100.101.102.103 61235 typ host generation 0",
  "a=candidate:3 1 udp 2122129151 2001:db8::5 61236 typ host generation 0",
  "a=candidate:4 1 udp 1686052607 203.0.113.9 61234 typ srflx raddr 192.168.1.23 rport 61234",
].join("\r\n");

describe("self-ip", () => {
  it("reads IPv4 host candidates", () => {
    expect(hostAddresses(SDP)).toEqual(["192.168.1.23", "100.101.102.103"]);
    expect(hostAddresses("candidate:9 1 UDP 1 10.0.0.4 5000 typ host")).toEqual(["10.0.0.4"]);
  });

  it("skips masked candidates and says they were masked", () => {
    const masked = "a=candidate:1 1 udp 2122260223 3f1c2a4e-1111-4b2b-9a77-0123456789ab.local 61234 typ host";
    expect(hostAddresses(masked)).toEqual([]);
    expect(hasMaskedCandidates(masked)).toBe(true);
    expect(hasMaskedCandidates(SDP)).toBe(false);
  });

  it("picks a private address, never a tailnet one", () => {
    expect(pickWifiIpv4(["100.101.102.103", "192.168.1.23"])).toBe("192.168.1.23");
    expect(pickWifiIpv4(["100.101.102.103"])).toBeNull();
    expect(isPrivateIpv4("172.16.0.1") && isPrivateIpv4("10.1.2.3") && !isPrivateIpv4("172.32.0.1")).toBe(true);
    expect(isCgnat("100.64.0.1") && !isCgnat("100.128.0.1")).toBe(true);
  });
});
