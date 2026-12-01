import { describe, expect, it } from "vitest";
import type { DeviceApp, ProfileSummary } from "../engine-client/protocol";
import { adoptedRecord, findSignedApps, liveSerials, sameSerial } from "./adopt";
import type { AppleRecord } from "./types";

const TEAM = "ABCDE12345";
const OTHER = "ZZZZZ99999";

function app(bundleId: string, name: string): DeviceApp {
  return { bundleId, name, version: "1.0", build: "1", path: null, signer: null };
}

function profile(identifier: string, expires: string, opts: Partial<ProfileSummary> = {}): ProfileSummary {
  const team = opts.teamIds?.[0] ?? TEAM;
  return {
    valid: true,
    uuid: `${identifier}-${expires}`,
    teamIds: [team],
    teamName: team === TEAM ? "Free Team" : "Someone Else",
    applicationIdentifier: `${team}.${identifier}`,
    created: "2026-11-28T00:00:00Z",
    expires,
    certSerials: ["0A1B", "7C00"],
    ...opts,
  };
}

const account = { email: "me@example.com", teamId: TEAM } as AppleRecord;

describe("apps found on the iPhone", () => {
  it("matches profiles to installed apps and their extensions", () => {
    const apps = [
      app(`com.side.store.${TEAM}`, "SideStore"),
      app(`com.example.game.${TEAM}`, "Game"),
      app("com.apple.store.like", "From the App Store"),
      app(`net.other.${OTHER}`, "Other"),
    ];
    const profiles = [
      profile(`com.side.store.${TEAM}`, "2026-12-05T00:00:00Z"),
      // An older profile for the same App ID: the newer one counts.
      profile(`com.side.store.${TEAM}`, "2026-11-30T00:00:00Z"),
      profile(`com.side.store.${TEAM}.Widgets`, "2026-12-04T00:00:00Z"),
      profile(`com.example.game.${TEAM}`, "2026-12-06T00:00:00Z", { certSerials: ["7C00"] }),
      profile(`net.other.${OTHER}`, "2026-12-06T00:00:00Z", { teamIds: [OTHER] }),
      profile("*", "2027-01-01T00:00:00Z"),
      { valid: false },
    ];
    const found = findSignedApps(apps, profiles, [account]);
    expect(found.map((f) => f.name)).toEqual(["Game", "Other", "SideStore"]);

    const store = found.find((f) => f.name === "SideStore")!;
    expect(store.identifiers).toEqual([`com.side.store.${TEAM}`, `com.side.store.${TEAM}.Widgets`]);
    expect(store.expires).toBe("2026-12-04T00:00:00Z");
    expect(store.appleId).toBe("me@example.com");
    expect(store.teamName).toBe("Free Team");
    expect(store.certSerials).toEqual(["0A1B", "7C00"]);

    expect(found.find((f) => f.name === "Game")!.certSerials).toEqual(["7C00"]);
    const other = found.find((f) => f.name === "Other")!;
    expect(other.appleId).toBeNull();
    expect(other.teamId).toBe(OTHER);
  });

  it("gives an extension to the app whose bundle id is the longest match", () => {
    const apps = [app(`a.b.${TEAM}`, "A"), app(`a.b.${TEAM}.c`, "C")];
    const profiles = [
      profile(`a.b.${TEAM}`, "2026-12-05T00:00:00Z"),
      profile(`a.b.${TEAM}.c`, "2026-12-05T00:00:00Z"),
      profile(`a.b.${TEAM}.c.share`, "2026-12-05T00:00:00Z"),
      profile(`a.b.${TEAM}.today`, "2026-12-05T00:00:00Z"),
    ];
    const found = findSignedApps(apps, profiles, [account]);
    expect(found.find((f) => f.name === "A")!.identifiers).toEqual([`a.b.${TEAM}`, `a.b.${TEAM}.today`]);
    expect(found.find((f) => f.name === "C")!.identifiers).toEqual([`a.b.${TEAM}.c`, `a.b.${TEAM}.c.share`]);
  });

  it("keeps only certificates still on the team", () => {
    expect(sameSerial("0A1B", "a1b")).toBe(true);
    expect(sameSerial("", "")).toBe(false);
    const [f] = findSignedApps([app(`x.${TEAM}`, "X")], [profile(`x.${TEAM}`, "2026-12-05T00:00:00Z")], [account]);
    expect(liveSerials(f, ["A1B", "FFFF"])).toEqual(["0A1B"]);
    expect(liveSerials(f, ["FFFF"])).toEqual([]);
  });

  it("makes a record a profile-only refresh can use", () => {
    const [f] = findSignedApps(
      [app(`com.example.game.${TEAM}`, "Game")],
      [
        profile(`com.example.game.${TEAM}`, "2026-12-06T00:00:00Z"),
        profile(`com.example.game.${TEAM}.Share`, "2026-12-05T00:00:00Z"),
      ],
      [account],
    );
    const one = adoptedRecord(f, "dev-1", account.email, ["7C00"], "2026-12-01T00:00:00Z");
    expect(one).toMatchObject({
      bundleId: `com.example.game.${TEAM}`,
      originalBundleId: "com.example.game",
      deviceId: "dev-1",
      appIds: [
        { identifier: `com.example.game.${TEAM}`, appIdId: "", expires: null },
        { identifier: `com.example.game.${TEAM}.Share`, appIdId: "", expires: null },
      ],
      removedExtensions: [],
      expires: "2026-12-05T00:00:00Z",
      certSerial: "7C00",
      appleId: "me@example.com",
      origin: { kind: "device" },
      installedAt: "2026-11-28T00:00:00Z",
    });
    expect(one.certSerials).toBeUndefined();
    // Apple couldn't be asked: every certificate the profile allows.
    const unsure = adoptedRecord(f, "dev-1", account.email, null, "2026-12-01T00:00:00Z");
    expect(unsure.certSerial).toBe("0A1B");
    expect(unsure.certSerials).toEqual(["7C00"]);
  });
});
