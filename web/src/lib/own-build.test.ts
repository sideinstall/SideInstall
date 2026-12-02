import { describe, expect, it } from "vitest";
import type { EmbeddedProfile, IpaBundle, IpaInfo } from "../engine-client/protocol";
import { asIsCheck, keepIdsReason } from "./own-build";

const UDID = "00008110-000A1B2C3D4E5F6A";
const NOW = Date.parse("2026-12-02T00:00:00Z");

function profile(over: Partial<EmbeddedProfile> = {}): EmbeddedProfile {
  return {
    name: "iOS Team Provisioning Profile: *",
    team_ids: ["ABCDE12345"],
    application_identifier: "ABCDE12345.com.example.app",
    expires: "2026-12-08T00:00:00Z",
    devices: [UDID],
    all_devices: false,
    ...over,
  };
}

function bundle(over: Partial<IpaBundle> = {}): IpaBundle {
  return {
    path: "Payload/App.app",
    kind: "app",
    bundle_id: "com.example.app",
    executable: "App",
    entitlements: "<plist/>",
    app_groups: [],
    team_id: "ABCDE12345",
    profile: profile(),
    ...over,
  };
}

function ipa(...bundles: IpaBundle[]): IpaInfo {
  return { name: "App", version: "1", short_version: "1.0", min_os: null, icon: null, bundles };
}

describe("asIsCheck", () => {
  it("passes a development build for this iPhone", () => {
    const ext = bundle({
      path: "Payload/App.app/PlugIns/W.appex",
      kind: "app_extension",
      bundle_id: "com.example.app.widget",
      profile: profile({ application_identifier: "ABCDE12345.com.example.app.widget", expires: "2026-12-05T00:00:00Z" }),
    });
    expect(asIsCheck(ipa(bundle(), ext), UDID.toLowerCase(), NOW)).toEqual({ ok: true, expires: "2026-12-05T00:00:00Z" });
  });

  it("takes wildcard and enterprise profiles", () => {
    const b = bundle({ profile: profile({ application_identifier: "ABCDE12345.*", devices: [], all_devices: true }) });
    expect(asIsCheck(ipa(b), UDID, NOW)?.ok).toBe(true);
  });

  it("says why not", () => {
    expect(asIsCheck(ipa(bundle({ profile: profile({ devices: ["OTHER"] }) })), UDID, NOW)).toEqual({ ok: false, why: "other_device" });
    expect(asIsCheck(ipa(bundle({ profile: profile({ expires: "2026-11-30T00:00:00Z" }) })), UDID, NOW)).toEqual({ ok: false, why: "expired" });
    expect(asIsCheck(ipa(bundle({ bundle_id: "com.example.other" })), UDID, NOW)).toEqual({ ok: false, why: "other_app" });
    expect(asIsCheck(ipa(bundle({ team_id: "ZZZZZ99999" })), UDID, NOW)).toEqual({ ok: false, why: "other_app" });
    const bare = bundle({ path: "Payload/App.app/PlugIns/W.appex", kind: "app_extension", bundle_id: "com.example.app.w", profile: null });
    expect(asIsCheck(ipa(bundle(), bare), UDID, NOW)).toEqual({ ok: false, why: "unsigned" });
    expect(asIsCheck({ ...ipa(bundle()), encrypted: true }, UDID, NOW)).toEqual({ ok: false, why: "encrypted" });
  });

  it("has nothing to say about an IPA without profiles", () => {
    expect(asIsCheck(ipa(bundle({ profile: null })), UDID, NOW)).toBeNull();
  });
});

describe("keepIdsReason", () => {
  const unsigned = ipa(bundle({ team_id: null, profile: null }));

  it("offers keeping when the team has the App ID or signed the IPA", () => {
    expect(keepIdsReason(unsigned, "ABCDE12345", new Set(["com.example.app"]))).toBe("app_id");
    expect(keepIdsReason(ipa(bundle()), "ABCDE12345", null)).toBe("signed");
    expect(keepIdsReason(ipa(bundle({ team_id: null })), "ABCDE12345", new Set())).toBe("signed");
  });

  it("doesn't for someone else's IPA, or when nothing changes", () => {
    expect(keepIdsReason(unsigned, "ABCDE12345", new Set(["com.other"]))).toBeNull();
    expect(keepIdsReason(ipa(bundle()), "ZZZZZ99999", null)).toBeNull();
    expect(keepIdsReason(ipa(bundle({ bundle_id: "com.example.app.ABCDE12345" })), "ABCDE12345", null)).toBeNull();
  });
});
