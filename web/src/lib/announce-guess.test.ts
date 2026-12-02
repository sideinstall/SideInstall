import { describe, expect, it } from "vitest";
import type { Endpoints } from "../engine-client/protocol";
import { guessAnnounce, type GuessInput } from "./announce-guess";

function ends(over: Partial<Endpoints> = {}): Endpoints {
  return { relay: true, relayIp: null, peerIp: null, relayPrefix: null, ...over };
}

function guess(over: Partial<GuessInput>) {
  return guessAnnounce({ method: "direct", tailscale: false, endpoints: null, selfIp: null, ...over });
}

describe("guessAnnounce", () => {
  it("can't unicast through Tailscale in the page", () => {
    const g = guess({ tailscale: true, selfIp: "192.168.1.23" });
    expect(g).toMatchObject({ situation: "no_relay", broadcast: "ok", unicast: "off", preferred: "broadcast", target: null });
    expect(guess({ endpoints: ends({ relay: false }) }).unicast).toBe("off");
  });

  it("unicasts to itself when the relay runs on this iPhone", () => {
    const g = guess({ method: "relay", endpoints: ends({ relayIp: "192.168.1.23", peerIp: "192.168.1.23" }) });
    expect(g).toMatchObject({ situation: "same_device", broadcast: "warn", unicast: "ok", preferred: "unicast", target: "192.168.1.23", targetFrom: "relay" });
    // A loopback peer says nothing, but the page's own address does.
    const h = guess({ endpoints: ends({ relayIp: "192.168.1.23", peerIp: "127.0.0.1" }), selfIp: "192.168.1.23" });
    expect(h.situation).toBe("same_device");
    // Through LocalDevVPN at the link's fixed 10.7.0.1: same device, unicast to its Wi-Fi address.
    const v = guess({ endpoints: ends({ relayIp: "192.168.1.23", peerIp: "10.7.0.1" }) });
    expect(v).toMatchObject({ situation: "same_device", preferred: "unicast", target: "192.168.1.23", targetFrom: "relay" });
    const w = guess({ endpoints: ends({ peerIp: "10.7.0.1" }) });
    expect(w).toMatchObject({ situation: "same_device", unicast: "needs_ip", target: null });
  });

  it("broadcasts from a relay on the LAN, and can unicast to the page's address", () => {
    const g = guess({ endpoints: ends({ relayIp: "192.168.1.10", peerIp: "192.168.1.23", relayPrefix: 24 }) });
    expect(g).toMatchObject({ situation: "lan_relay", broadcast: "ok", unicast: "ok", preferred: "broadcast", target: "192.168.1.23", targetFrom: "relay", mismatch: false });
    const h = guess({ endpoints: ends({ relayIp: "192.168.1.10", peerIp: "192.168.1.23" }), selfIp: "192.168.1.99" });
    expect(h).toMatchObject({ target: "192.168.1.99", targetFrom: "self", mismatch: true });
  });

  it("takes a LAN with public addresses when the relay says its prefix", () => {
    const g = guess({ endpoints: ends({ relayIp: "203.0.113.10", peerIp: "203.0.113.77", relayPrefix: 24 }) });
    expect(g).toMatchObject({ situation: "lan_relay", target: "203.0.113.77", targetFrom: "relay" });
    // Without the prefix two public addresses say nothing.
    expect(guess({ endpoints: ends({ relayIp: "203.0.113.10", peerIp: "203.0.113.77" }) }).situation).toBe("remote_relay");
  });

  it("needs the iPhone's address when the page comes through a tailnet or another network", () => {
    const tailnet = guess({ endpoints: ends({ relayIp: "100.64.0.1", peerIp: "100.64.0.5" }) });
    expect(tailnet).toMatchObject({ situation: "remote_relay", broadcast: "ok", unicast: "needs_ip", preferred: "broadcast", target: null });
    const routed = guess({ endpoints: ends({ relayIp: "192.168.1.10", peerIp: "192.168.2.23", relayPrefix: 24 }), selfIp: "192.168.1.23" });
    expect(routed).toMatchObject({ situation: "remote_relay", unicast: "ok", target: "192.168.1.23", targetFrom: "self" });
    const internet = guess({ endpoints: ends({ relayIp: "192.168.1.10", peerIp: "203.0.113.7" }) });
    expect(internet.situation).toBe("remote_relay");
  });

  it("stays with broadcast when the relay doesn't say or isn't asked yet", () => {
    expect(guess({ endpoints: ends() })).toMatchObject({ situation: "unknown_relay", preferred: "broadcast", unicast: "needs_ip" });
    expect(guess({ endpoints: null, selfIp: "192.168.1.23" })).toMatchObject({ situation: "pending", unicast: "ok", target: "192.168.1.23" });
  });

  it("guesses Manual Relay from the typed address", () => {
    const same = guess({ method: "manual", manualHost: "192.168.1.23", selfIp: "192.168.1.23" });
    expect(same).toMatchObject({ situation: "manual_same", broadcast: "warn", preferred: "unicast", target: "192.168.1.23" });
    const other = guess({ method: "manual", manualHost: "192.168.1.10" });
    expect(other).toMatchObject({ situation: "manual_other", broadcast: "ok", unicast: "needs_ip", preferred: "broadcast" });
  });
});
