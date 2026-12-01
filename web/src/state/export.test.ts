import { describe, expect, it } from "vitest";
import { buildExport, exportFileName, exportText, ImportError, importState, mergeStates, parseImport } from "./export";
import { defaultState } from "./store";
import type { AppRecord, DeviceRecord, StateV1 } from "./types";

const FAST = { iterations: 1000 };

function device(id: string, addedAt: string, pairingFile = "cGFpcg=="): DeviceRecord {
  return {
    id,
    name: `iPhone ${id}`,
    model: "iPhone15,2",
    udid: id,
    host: "192.168.1.20",
    pairingPort: 49152,
    pairingFile,
    hostAltIrk: "aXJr",
    hostUuid: "3F2504E0-4F89-11D3-9A0C-0305E82C3301",
    addedAt,
  };
}

function app(deviceId: string, bundleId: string, refreshedAt: string): AppRecord {
  return {
    bundleId,
    originalBundleId: bundleId.replace(/\.TEAM$/, ""),
    name: bundleId,
    version: "1.0",
    deviceId,
    appIds: [{ identifier: bundleId, appIdId: "ABC", expires: "2026-12-07T00:00:00Z" }],
    removedExtensions: [],
    expires: "2026-12-07T00:00:00Z",
    certSerial: "SERIAL",
    origin: { kind: "url", url: "https://example.com/a.ipa" },
    installedAt: "2026-11-30T00:00:00Z",
    refreshedAt,
  };
}

function sampleState(): StateV1 {
  const s = defaultState();
  s.settings.anisette.remote.serverUrl = "https://ani.example.com";
  s.connection = {
    mode: "wisp",
    devUrl: "",
    wispUrl: "wss://relay.example.ts.net/wisp/",
    tailscale: { controlUrl: "", exitNode: "", nodeState: { _machinekey: '"bWs="' } },
  };
  s.devices = [device("d1", "2026-11-01T00:00:00Z")];
  s.currentDeviceId = "d1";
  s.appleAccounts = [
    {
      email: "user@example.com",
      name: "User",
      teamId: "TEAM",
      teamName: "Team",
      freeAccount: true,
      engineState: "{}",
      certificate: { serial: "SERIAL", expires: "2027-11-30T00:00:00Z", machineName: "SIW", p12: "cDEy", p12Password: "pw" },
    },
  ];
  s.currentAppleId = "user@example.com";
  s.apps = [app("d1", "com.example.a.TEAM", "2026-11-30T00:00:00Z")];
  s.sources = [{ url: "https://example.com/apps.json", name: "Example", fetchedAt: "2026-11-29T00:00:00Z", cache: { apps: [] } }];
  s.reminders.daysBefore = 2;
  return s;
}

describe("export / import", () => {
  it("round-trips a plain export", async () => {
    const state = sampleState();
    const text = await exportText(state, { now: new Date("2026-11-30T10:00:00Z") });
    const file = JSON.parse(text);
    expect(file).toMatchObject({ format: "siw-export", version: 1, encrypted: false, exportedAt: "2026-11-30T10:00:00.000Z" });
    const parsed = await parseImport(text);
    expect(parsed.encrypted).toBe(false);
    if (!parsed.encrypted) expect(parsed.state).toEqual(state);
  });

  it("round-trips an encrypted export", async () => {
    const state = sampleState();
    const file = await buildExport(state, { passphrase: "secret", ...FAST });
    expect(file.encrypted).toBe(true);
    expect(file.state).toBeUndefined();
    const text = JSON.stringify(file);
    expect(text).not.toContain("user@example.com");
    expect(text).not.toContain("cGFpcg==");

    await expect(importState(defaultState(), text, { mode: "replace" })).rejects.toMatchObject({ code: "needs_passphrase" });
    await expect(importState(defaultState(), text, { mode: "replace", passphrase: "nope" })).rejects.toMatchObject({
      code: "wrong_passphrase",
    });
    const r = await importState(defaultState(), new Blob([text]), { mode: "replace", passphrase: "secret" });
    expect(r.state).toEqual(state);
    expect(r.summary).toMatchObject({ mode: "replace", devices: { added: 1 }, apps: { added: 1 }, apple: { added: 1 } });
  });

  it("locks an export with a passkey, or with either", async () => {
    const state = sampleState();
    const passkey = {
      credentialId: "cred-X",
      rpId: "sideinstall.github.io",
      salt: new Uint8Array(32).fill(7),
      output: new Uint8Array(32).fill(9),
    };
    const ask = async () => ({ credentialId: passkey.credentialId, output: passkey.output });

    const onlyPasskey = JSON.stringify(await buildExport(state, { passkey }));
    // Asked without a key: says what opens it.
    await expect(importState(defaultState(), onlyPasskey, { mode: "replace" })).rejects.toMatchObject({
      code: "needs_passphrase",
      methods: { passphrase: false, passkeys: [{ credentialId: "cred-X" }] },
    });
    await expect(importState(defaultState(), onlyPasskey, { mode: "replace", passphrase: "x" })).rejects.toMatchObject({
      code: "no_passphrase",
    });
    expect((await importState(defaultState(), onlyPasskey, { mode: "replace", passkey: ask })).state).toEqual(state);

    const both = JSON.stringify(await buildExport(state, { passkey, passphrase: "secret", ...FAST }));
    expect((await importState(defaultState(), both, { mode: "replace", passphrase: "secret" })).state).toEqual(state);
    expect((await importState(defaultState(), both, { mode: "replace", passkey: ask })).state).toEqual(state);
    const wrong = async () => ({ credentialId: "cred-X", output: new Uint8Array(32) });
    await expect(importState(defaultState(), both, { mode: "replace", passkey: wrong })).rejects.toMatchObject({
      code: "wrong_passkey",
    });
  });

  it("accepts a bare StateV1 and repairs it", async () => {
    const raw = sampleState() as unknown as Record<string, unknown>;
    raw.apps = [...(raw.apps as unknown[]), { name: "no bundle id" }, "junk"];
    raw.currentDeviceId = "missing";
    raw.connection = { mode: "bogus" };
    const parsed = await parseImport(JSON.stringify(raw));
    expect(parsed.encrypted).toBe(false);
    if (parsed.encrypted) return;
    expect(parsed.state.apps).toHaveLength(1);
    expect(parsed.state.currentDeviceId).toBe("d1");
    expect(parsed.state.connection.mode).toBe("tailscale");
    expect(parsed.warnings.length).toBeGreaterThan(0);
  });

  it("rejects non-JSON, foreign JSON and newer formats", async () => {
    await expect(parseImport("not json")).rejects.toMatchObject({ code: "not_json" });
    await expect(parseImport('{"hello":1}')).rejects.toMatchObject({ code: "not_export" });
    await expect(parseImport("[1,2]")).rejects.toBeInstanceOf(ImportError);
    await expect(parseImport('{"format":"siw-export","version":9}')).rejects.toMatchObject({ code: "too_new" });
    await expect(parseImport('{"version":5,"settings":{}}')).rejects.toMatchObject({ code: "too_new" });
  });

  it("merges: adds new records, keeps the newer duplicate, keeps local preferences", () => {
    const current = sampleState();
    current.appleAccounts = [{ ...current.appleAccounts[0], email: "Other@Example.com", engineState: "mine" }];
    current.currentAppleId = "Other@Example.com";
    current.connection.tailscale.nodeState = undefined;
    const incoming = sampleState();
    incoming.settings.anisette.remote.serverUrl = "https://other.example.com";
    incoming.reminders.daysBefore = 5;
    incoming.devices = [device("d1", "2026-11-20T00:00:00Z", "bmV3"), device("d2", "2026-11-21T00:00:00Z")];
    incoming.apps = [
      app("d1", "com.example.a.TEAM", "2026-11-01T00:00:00Z"), // older than current: ignored
      app("d2", "com.example.b.TEAM", "2026-11-25T00:00:00Z"),
    ];
    incoming.sources = [
      { url: "https://example.com/apps.json", name: "Example", fetchedAt: "2026-11-30T00:00:00Z" },
      { url: "https://other.example/apps.json", name: "Other" },
    ];
    const { state, summary } = mergeStates(current, incoming);
    expect(state.devices.map((d) => [d.id, d.pairingFile])).toEqual([
      ["d1", "bmV3"],
      ["d2", "cGFpcg=="],
    ]);
    expect(state.apps.map((a) => [a.deviceId, a.refreshedAt])).toEqual([
      ["d1", "2026-11-30T00:00:00Z"],
      ["d2", "2026-11-25T00:00:00Z"],
    ]);
    expect(state.sources.map((s) => s.url)).toEqual(["https://example.com/apps.json", "https://other.example/apps.json"]);
    expect(state.settings.anisette.remote.serverUrl).toBe("https://ani.example.com");
    expect(state.reminders.daysBefore).toBe(2);
    // Added the file's Apple ID; kept this one, and as current.
    expect(state.appleAccounts.map((a) => a.email)).toEqual(["Other@Example.com", "user@example.com"]);
    expect(state.currentAppleId).toBe("Other@Example.com");
    expect(state.connection.tailscale.nodeState).toEqual({ _machinekey: '"bWs="' });
    expect(summary).toEqual({
      mode: "merge",
      devices: { added: 1, updated: 1 },
      apps: { added: 1, updated: 0 },
      sources: { added: 1, updated: 1 },
      apple: { added: 1 },
    });
  });

  it("names files by date", () => {
    expect(exportFileName(new Date(2026, 10, 30))).toBe("sideinstall-web-2026-11-30.json");
    expect(exportFileName(new Date(2026, 0, 5), true)).toBe("sideinstall-web-2026-01-05-encrypted.json");
  });
});
