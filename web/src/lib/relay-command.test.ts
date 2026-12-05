import { describe, expect, it } from "vitest";
import { relayArgs, swiftWithSettings, unixCommand, windowsAsset } from "./relay-command";

describe("relay-command", () => {
  it("gives options only for what isn't the default", () => {
    expect(relayArgs("sign", "lan")).toEqual([]);
    expect(relayArgs("pair", "lan")).toEqual(["--out", "pair"]);
    expect(relayArgs("sign", "self")).toEqual(["--in", "self"]);
    expect(unixCommand("https://example.github.io", "sign", "lan")).toBe("curl -fsSL https://example.github.io/relay.sh | sh");
    expect(unixCommand("https://example.github.io", "pair", "lan")).toBe(
      "curl -fsSL https://example.github.io/relay.sh | sh -s -- --out pair",
    );
  });

  it("keeps it running in iSH, through wget", () => {
    expect(unixCommand("https://example.github.io", "sign", "self", "ish")).toBe(
      "wget -qO- https://example.github.io/relay.sh | sh -s -- --in self --keepalive ish",
    );
    expect(unixCommand("https://example.github.io", "sign", "self", "none")).toBe(
      "(curl -fsSL https://example.github.io/relay.sh || wget -qO- https://example.github.io/relay.sh) | sh -s -- --in self",
    );
  });

  it("keeps IPAs only for a relay that installs", () => {
    expect(relayArgs("sign", "self", true)).toEqual(["--in", "self", "--store", "~/Sideinstall"]);
    expect(relayArgs("pair", "lan", true)).toEqual(["--out", "pair"]);
    expect(unixCommand("https://example.github.io", "sign", "lan", "none", true)).toBe(
      "curl -fsSL https://example.github.io/relay.sh | sh -s -- --store ~/Sideinstall",
    );
  });

  it("names the Windows program", () => {
    expect(windowsAsset("sign")).toMatch(/wispproxy-lite-windows-x86_64\.exe$/);
    expect(windowsAsset("pair")).toMatch(/wispproxy-lite-windows-x86_64-pair\.exe$/);
  });

  it("sets the Swift relay's first two settings", () => {
    const source = "// x\nlet chosenOutbound = Outbound.sign\n/// y\nlet chosenInbound = Inbound.lan\nlet chosenICE: ICEMode? = nil\n";
    const out = swiftWithSettings(source, "pair", "self");
    expect(out).toContain("let chosenOutbound = Outbound.pair\n");
    expect(out).toContain("let chosenInbound = Inbound.thisDevice\n");
    expect(out).toContain("let chosenICE: ICEMode? = nil");
    expect(swiftWithSettings("old file", "pair", "self")).toBe("old file");
    const storing = "let chosenOutbound = Outbound.sign\nlet chosenStorage: Bool? = nil\n";
    expect(swiftWithSettings(storing, "sign", "lan")).toContain("let chosenStorage: Bool? = true\n");
    expect(swiftWithSettings(storing, "sign", "lan", false)).toContain("let chosenStorage: Bool? = false\n");
    expect(swiftWithSettings(storing, "pair", "lan", true)).toContain("let chosenStorage: Bool? = false\n");
  });
});
