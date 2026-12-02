import { describe, expect, it } from "vitest";
import type { Endpoints } from "../engine-client/protocol";
import { thisDeviceHost } from "./device-host";

function ends(over: Partial<Endpoints> = {}): Endpoints {
  return { relay: true, relayIp: null, peerIp: null, relayPrefix: null, ...over };
}

describe("thisDeviceHost", () => {
  it("goes through LocalDevVPN when the relay runs on this device", () => {
    expect(thisDeviceHost(ends({ relayIp: "192.168.1.23", peerIp: "192.168.1.23" }), "192.168.1.23")).toEqual({ host: "10.7.0.1", via: "localdevvpn" });
    // Through the relay's fixed link address: LocalDevVPN hands the page's packets over from 10.7.0.1.
    expect(thisDeviceHost(ends({ relayIp: "192.168.1.23", peerIp: "10.7.0.1" }), "192.168.1.5")).toEqual({ host: "10.7.0.1", via: "localdevvpn" });
  });

  it("uses the address the relay sees on the LAN or a tailnet", () => {
    expect(thisDeviceHost(ends({ relayIp: "192.168.1.10", peerIp: "192.168.1.23", relayPrefix: 24 }), "192.168.1.5")).toEqual({ host: "192.168.1.23", via: "lan" });
    expect(thisDeviceHost(ends({ relayIp: "100.64.0.1", peerIp: "100.101.102.103" }), "192.168.1.5")).toEqual({ host: "100.101.102.103", via: "tailnet" });
  });

  it("takes a LAN with public addresses by the relay's prefix", () => {
    expect(thisDeviceHost(ends({ relayIp: "203.0.113.10", peerIp: "203.0.113.77", relayPrefix: 24 }), "192.168.1.5")).toEqual({ host: "203.0.113.77", via: "lan" });
    expect(thisDeviceHost(ends({ relayIp: "203.0.113.10", peerIp: "203.0.113.77" }), "192.168.1.5").via).toBe("stored");
  });

  it("keeps the stored address otherwise", () => {
    expect(thisDeviceHost(null, "192.168.1.5")).toEqual({ host: "192.168.1.5", via: "stored" });
    expect(thisDeviceHost(ends({ relay: false }), "100.64.0.9").via).toBe("stored");
    expect(thisDeviceHost(ends(), "192.168.1.5").via).toBe("stored");
    expect(thisDeviceHost(ends({ relayIp: "192.168.1.10", peerIp: "203.0.113.7" }), "192.168.1.5").via).toBe("stored");
    expect(thisDeviceHost(ends({ relayIp: "192.168.1.10", peerIp: "127.0.0.1" }), "192.168.1.5").via).toBe("stored");
  });
});
