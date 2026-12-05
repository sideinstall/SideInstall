import { describe, expect, it } from "vitest";
import type { DeviceApp, EntitlementRow, IpaBundle, IpaInfo, ProfileSummary } from "../engine-client/protocol";
import type { AppRecord } from "../state/types";
import { choose, cleanChoices, isOn, newIdentifier, plannedAppIds, recordAppIds, sameChoices, seenAppIds } from "./entitlement-plan";

const TEAM = "ABCDE12345";

function bundle(over: Partial<IpaBundle>): IpaBundle {
  return { path: "Payload/App.app", kind: "app", bundle_id: "com.example.app", executable: "App", entitlements: "<main/>", app_groups: [], ...over };
}

const info: IpaInfo = {
  name: "Example",
  version: "1",
  short_version: "1.0",
  min_os: null,
  icon: null,
  bundles: [
    bundle({}),
    bundle({ path: "Payload/App.app/Frameworks/F.framework", kind: "other", bundle_id: "com.example.f", executable: "F", entitlements: null }),
    bundle({ path: "Payload/App.app/PlugIns/Widget.appex", kind: "app_extension", bundle_id: "com.example.app.widget", executable: "Widget", entitlements: "<widget/>" }),
    bundle({ path: "Payload/App.app/PlugIns/Share.appex", kind: "app_extension", bundle_id: "org.other.share", executable: "Share", entitlements: "<share/>" }),
  ],
};

function row(over: Partial<EntitlementRow>): EntitlementRow {
  return { name: "Increased Memory Limit", entitlements: [], declared: false, outlook: "enable", grantable: true, common: true, ...over };
}

describe("plannedAppIds", () => {
  it("gives each kept bundle an App ID under the main app's", () => {
    const ids = plannedAppIds(info, TEAM, { keepIds: false, mode: "own" });
    expect(ids.map((i) => [i.label, i.identifier, i.entitlements])).toEqual([
      ["Example", "com.example.app.ABCDE12345", ["<main/>"]],
      ["Widget", "com.example.app.ABCDE12345.widget", ["<widget/>"]],
      ["Share", "com.example.app.ABCDE12345.share", ["<share/>"]],
    ]);
    expect(ids[0].main).toBe(true);
  });

  it("follows the extension option and kept identifiers", () => {
    const share = plannedAppIds(info, TEAM, { keepIds: false, mode: "share" });
    expect(share).toHaveLength(1);
    expect(share[0].entitlements).toEqual(["<main/>", "<widget/>", "<share/>"]);
    expect(plannedAppIds(info, TEAM, { keepIds: false, mode: "remove" }).map((i) => i.path)).toEqual(["Payload/App.app"]);
    const kept = plannedAppIds(info, TEAM, { keepIds: true, mode: "own" });
    expect(kept.map((i) => i.identifier)).toEqual(["com.example.app", "com.example.app.widget", "org.other.share"]);
  });

  it("keeps a previous install's identifiers", () => {
    const previous = { "Payload/App.app": "com.example.app2.ABCDE12345", "Payload/App.app/PlugIns/Widget.appex": "com.example.app2.ABCDE12345.w" };
    const ids = plannedAppIds(info, TEAM, { keepIds: false, mode: "own", previous });
    expect(ids.map((i) => i.identifier)).toEqual([
      "com.example.app2.ABCDE12345",
      "com.example.app2.ABCDE12345.w",
      "com.example.app2.ABCDE12345.share",
    ]);
    expect(newIdentifier("com.x.ABCDE12345", TEAM)).toBe("com.x.ABCDE12345");
  });
});

describe("recordAppIds", () => {
  const record = {
    bundleId: "com.example.app.ABCDE12345",
    bundleIds: { "Payload/App.app": "com.example.app.ABCDE12345", "Payload/App.app/PlugIns/Widget.appex": "com.example.app.ABCDE12345.widget" },
    bundleEntitlements: [
      { path: "Payload/App.app", name: "Example", xml: "<main/>" },
      { path: "Payload/App.app/PlugIns/Widget.appex", name: "Widget", xml: "<widget/>" },
    ],
  } as unknown as AppRecord;

  it("lists the App IDs it was installed with", () => {
    expect(recordAppIds(record)?.map((i) => [i.identifier, i.main])).toEqual([
      ["com.example.app.ABCDE12345", true],
      ["com.example.app.ABCDE12345.widget", false],
    ]);
    const shared = recordAppIds({ ...record, sharesMainProfile: true });
    expect(shared?.map((i) => i.entitlements)).toEqual([["<main/>", "<widget/>"]]);
  });

  it("has nothing to list for records without entitlements", () => {
    expect(recordAppIds({ ...record, bundleEntitlements: undefined })).toBeNull();
    expect(recordAppIds({ ...record, asIs: true })).toBeNull();
  });
});

describe("seenAppIds", () => {
  const record = {
    bundleId: "com.example.app.ABCDE12345",
    appIds: [{ identifier: "com.example.app.ABCDE12345" }, { identifier: "com.example.app.ABCDE12345.widget" }],
  } as unknown as AppRecord;
  const app = (over: Partial<DeviceApp>): DeviceApp => ({
    bundleId: "com.example.app.ABCDE12345",
    name: "Example",
    version: "1",
    build: "1",
    path: null,
    signer: null,
    ...over,
  });
  const profile = (identifier: string, expires: string, entitlements: string[], valid = true): ProfileSummary => ({
    valid,
    applicationIdentifier: `${TEAM}.${identifier}`,
    expires,
    entitlements,
  });

  it("pairs each App ID with its newest profile, and the main app with its signature", () => {
    const profiles = [
      profile("com.example.app.ABCDE12345", "2026-12-01T00:00:00Z", ["old"]),
      profile("com.example.app.ABCDE12345", "2026-12-09T00:00:00Z", ["new"]),
      profile("com.example.app.ABCDE12345", "2027-01-01T00:00:00Z", ["broken"], false),
      profile("com.example.app.ABCDE12345.widget.more", "2026-12-09T00:00:00Z", ["other"]),
    ];
    const seen = seenAppIds(record, [app({ entitlements: ["signed"] })], profiles);
    expect(seen).toEqual([
      { identifier: "com.example.app.ABCDE12345", main: true, profile: ["new"], signed: ["signed"] },
      { identifier: "com.example.app.ABCDE12345.widget", main: false, profile: null, signed: null },
    ]);
  });

  it("says when the iPhone lists nothing", () => {
    expect(seenAppIds(record, [app({ bundleId: "com.other" })], [])).toBeNull();
    expect(seenAppIds(record, [app({})], [])?.[0]).toMatchObject({ profile: null, signed: null });
    const asIs = { ...record, appIds: [] } as AppRecord;
    expect(seenAppIds(asIs, [app({})], [])?.map((i) => i.identifier)).toEqual(["com.example.app.ABCDE12345"]);
  });
});

describe("choices", () => {
  it("turn rows on and off", () => {
    const declared = row({ name: "HealthKit", declared: true, common: false });
    const added = row({});
    const cant = row({ name: "Siri", grantable: false, declared: true });
    expect(isOn(declared, undefined)).toBe(true);
    expect(isOn(added, undefined)).toBe(false);
    expect(isOn(cant, undefined)).toBe(false);
    let c = choose(undefined, declared, false);
    c = choose(c, added, true);
    expect(c).toEqual({ add: ["Increased Memory Limit"], drop: ["HealthKit"] });
    expect(isOn(declared, c)).toBe(false);
    expect(isOn(added, c)).toBe(true);
    expect(choose(choose(c, declared, true), added, false)).toEqual({ add: [], drop: [] });
  });

  it("send only what changes something, for App IDs that are made", () => {
    const ids = [{ path: "a" }, { path: "b" }];
    const all = { a: { add: ["X"], drop: [] }, b: { add: [], drop: [] }, gone: { add: ["Y"], drop: [] } };
    expect(cleanChoices(all, ids)).toEqual({ a: { add: ["X"], drop: [] } });
    expect(cleanChoices({ b: { add: [], drop: [] } }, ids)).toBeUndefined();
    expect(sameChoices(all, { a: { add: ["X"], drop: [] } }, ids)).toBe(true);
    expect(sameChoices(all, undefined, ids)).toBe(false);
  });
});
