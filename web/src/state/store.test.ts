import { afterEach, describe, expect, it, vi } from "vitest";
import { memoryKv } from "./idb";
import { defaultSettings, DEFAULT_ANISETTE_SERVER } from "./settings";
import {
  compactSettings,
  defaultState,
  expandSettings,
  migrateState,
  StateFormatError,
  StateStore,
  stateFromLegacy,
  toStoredForm,
} from "./store";
import { newVaultKey, open, sealWithKey, withPassphrase } from "./vault";

describe("settings in stored form", () => {
  it("stores only what differs from the defaults", () => {
    const s = defaultSettings();
    expect(compactSettings(s)).toEqual({ version: 1, anisette: {} });
    s.anisette.mode = "local";
    s.anisette.local.libraryUrl = "https://example.com/libs/";
    expect(compactSettings(s)).toEqual({
      version: 1,
      anisette: { mode: "local", local: { libraryUrl: "https://example.com/libs/" } },
    });
    expect(expandSettings(compactSettings(s))).toEqual(s);
  });

  it("maps a former default server back to the current default", () => {
    expect(expandSettings({ anisette: { remote: { serverUrl: "https://ani.sidestore.io" } } }).anisette.remote.serverUrl).toBe(
      DEFAULT_ANISETTE_SERVER,
    );
  });
});

describe("migrateState", () => {
  it("fills defaults for an empty v1 object", () => {
    const { state, migrated } = migrateState({ version: 1 });
    expect(state).toEqual(defaultState());
    expect(migrated).toBe(false);
  });

  it("migrates a version-0 settings object", () => {
    const { state, migrated } = migrateState({ anisette: { mode: "local" } });
    expect(migrated).toBe(true);
    expect(state.version).toBe(1);
    expect(state.settings.anisette.mode).toBe("local");
  });

  it("keeps fields it does not know about", () => {
    const raw = toStoredForm(defaultState()) as Record<string, unknown>;
    raw.futureField = { x: 1 };
    raw.devices = [{ id: "d", pairingFile: "x", extra: "kept" }];
    const { state } = migrateState(raw);
    expect((state as unknown as Record<string, unknown>).futureField).toEqual({ x: 1 });
    expect((state.devices[0] as unknown as Record<string, unknown>).extra).toBe("kept");
    expect(state.devices[0].pairingPort).toBe(49152);
  });

  it("turns the one Apple ID of older states into the list", () => {
    const apple = { email: "a@example.com", name: "A", teamId: "T", teamName: "T", freeAccount: true, engineState: "{}", certificate: null };
    const { state, migrated } = migrateState({ ...defaultState(), appleAccounts: undefined, currentAppleId: undefined, apple });
    expect(state.appleAccounts.map((a) => a.email)).toEqual(["a@example.com"]);
    expect(state.currentAppleId).toBe("a@example.com");
    expect("apple" in state).toBe(false);
    expect(migrated).toBe(true);
    // A current one that isn't in the list falls back to the first.
    const two = migrateState({ ...defaultState(), appleAccounts: [apple, { ...apple, email: "b@example.com" }], currentAppleId: "gone@x" });
    expect(two.state.currentAppleId).toBe("a@example.com");
    expect(migrateState({ ...defaultState(), appleAccounts: [apple], currentAppleId: "A@EXAMPLE.com" }).state.currentAppleId).toBe("A@EXAMPLE.com");
  });

  it("keeps apps found on the iPhone as they are", () => {
    const found = {
      bundleId: "com.example.game.T",
      appIds: [{ identifier: "com.example.game.T", appIdId: "", expires: null }],
      certSerial: "0A1B",
      certSerials: ["7C00", 5],
      origin: { kind: "device" },
    };
    const { state } = migrateState({ ...defaultState(), apps: [found, { ...found, bundleId: "b", certSerials: undefined }] });
    expect(state.apps[0].origin).toEqual({ kind: "device" });
    expect(state.apps[0].certSerials).toEqual(["7C00"]);
    expect(state.apps[1].certSerials).toBeUndefined();
  });

  it("refuses newer versions and non-objects", () => {
    expect(() => migrateState({ version: 2 })).toThrow(StateFormatError);
    expect(() => migrateState("x")).toThrow(StateFormatError);
    expect(() => migrateState({ unrelated: true })).toThrow(StateFormatError);
  });
});

describe("legacy localStorage settings", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("are picked up on the first run", () => {
    const fake = {
      getItem: (k: string) =>
        k === "siw.settings" ? JSON.stringify({ version: 1, anisette: { remote: { serverUrl: "https://mine.example" } } }) : null,
    };
    vi.stubGlobal("localStorage", fake);
    const { state, importedLegacy } = stateFromLegacy(fake);
    expect(importedLegacy).toBe(true);
    expect(state.settings.anisette.remote.serverUrl).toBe("https://mine.example");
  });

  it("are optional", () => {
    const { state, importedLegacy } = stateFromLegacy({ getItem: () => null });
    expect(importedLegacy).toBe(false);
    expect(state).toEqual(defaultState());
  });
});

describe("StateStore", () => {
  it("writes and reads plain records", async () => {
    const store = new StateStore(memoryKv());
    expect(await store.read()).toBeNull();
    const s = defaultState();
    s.apps = [];
    s.reminders.daysBefore = 3;
    await store.writePlain(s);
    const rec = await store.read();
    expect(rec?.format).toBe("siw-state");
    expect(migrateState(rec!.plain).state).toEqual(s);
  });

  it("writes and reads sealed records", async () => {
    const store = new StateStore(memoryKv());
    const s = defaultState();
    s.connection.mode = "wisp";
    const key = await withPassphrase(newVaultKey(), "pw", { iterations: 1000 });
    await store.writeSealed(await sealWithKey(toStoredForm(s), key));
    const rec = await store.read();
    expect(rec?.plain).toBeUndefined();
    const { value } = await open(rec!.sealed!, "pw");
    expect(migrateState(value).state).toEqual(s);
  });

  it("flags a damaged record", async () => {
    const kv = memoryKv();
    await kv.put("state", { nope: true });
    await expect(new StateStore(kv).read()).rejects.toBeInstanceOf(StateFormatError);
  });
});
