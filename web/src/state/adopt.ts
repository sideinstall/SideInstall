// Apps on the iPhone that another sideloader (SideStore, AltStore, Xcode…)
// signed with a development certificate of a team signed in here. Sideinstall
// can take them over for profile-only refreshes: it needs the team, the App
// IDs (main app and extensions) and the certificate it was signed with, and
// the profiles on the iPhone say all three. It can't reinstall them (no IPA),
// so they keep working only while that certificate and those App IDs last.

import type { DeviceApp, ProfileSummary } from "../engine-client/protocol";
import type { AppleRecord, AppRecord } from "./types";

/** An installed app that a team's development profile covers. */
export interface FoundApp {
  bundleId: string;
  name: string;
  version: string;
  teamId: string;
  teamName: string;
  /** The Apple ID signed in here whose team signed it; null: none of them. */
  appleId: string | null;
  /** App ID identifiers: the main app's first, then its extensions'. */
  identifiers: string[];
  /** RFC 3339: the earliest of their profiles' expiry. */
  expires: string;
  /** RFC 3339: when the main app's profile was made. */
  created: string | null;
  /** Certificates every one of its profiles allows: it was signed with one of them. */
  certSerials: string[];
}

interface Profile {
  identifier: string;
  teamId: string;
  teamName: string;
  expires: string;
  created: string | null;
  certSerials: string[];
}

/** Whether two certificate serials (hex) are the same number. */
export function sameSerial(a: string, b: string): boolean {
  const n = (s: string) => s.trim().replace(/^0+/, "").toUpperCase();
  return a.trim() !== "" && n(a) === n(b);
}

/** The newest profile for each App ID identifier ("TEAMID.com.example.app" → "com.example.app"). */
function profilesById(profiles: ProfileSummary[]): Map<string, Profile> {
  const out = new Map<string, Profile>();
  for (const p of profiles) {
    const appId = p.applicationIdentifier;
    if (!p.valid || !appId || !p.expires) continue;
    const dot = appId.indexOf(".");
    if (dot <= 0) continue;
    const identifier = appId.slice(dot + 1);
    // Wildcard profiles aren't for one app.
    if (!identifier || identifier.includes("*")) continue;
    const teamId = p.teamIds?.[0] ?? appId.slice(0, dot);
    const seen = out.get(identifier);
    if (seen && Date.parse(seen.expires) >= Date.parse(p.expires)) continue;
    out.set(identifier, {
      identifier,
      teamId,
      teamName: p.teamName ?? "",
      expires: p.expires,
      created: p.created ?? null,
      certSerials: p.certSerials ?? [],
    });
  }
  return out;
}

/**
 * Installed apps with a development profile of their own, with their
 * extensions' profiles. Apps from the App Store, TestFlight or an enterprise
 * have none and don't show up. Sorted by name.
 */
export function findSignedApps(apps: DeviceApp[], profiles: ProfileSummary[], accounts: AppleRecord[]): FoundApp[] {
  const byId = profilesById(profiles);
  const installed = apps.map((a) => a.bundleId);
  // An extension's identifier starts with its app's: the longest installed
  // one that it starts with is its app.
  const ownerOf = (identifier: string) =>
    installed
      .filter((b) => identifier.startsWith(`${b}.`))
      .sort((x, y) => y.length - x.length)[0];
  const found: FoundApp[] = [];
  for (const app of apps) {
    const main = byId.get(app.bundleId);
    if (!main) continue;
    const extensions = [...byId.values()]
      .filter((p) => p.teamId === main.teamId && !installed.includes(p.identifier) && ownerOf(p.identifier) === app.bundleId)
      .sort((x, y) => x.identifier.localeCompare(y.identifier));
    const all = [main, ...extensions];
    // Every bundle in an app is signed with the same certificate.
    let certSerials = main.certSerials.filter((s) => all.every((p) => p.certSerials.some((x) => sameSerial(x, s))));
    if (certSerials.length === 0) certSerials = main.certSerials;
    const account = accounts.find((a) => a.teamId === main.teamId) ?? null;
    found.push({
      bundleId: app.bundleId,
      name: app.name || app.bundleId,
      version: app.version ?? "",
      teamId: main.teamId,
      teamName: main.teamName,
      appleId: account?.email ?? null,
      identifiers: all.map((p) => p.identifier),
      expires: all.map((p) => p.expires).sort((x, y) => Date.parse(x) - Date.parse(y))[0],
      created: main.created,
      certSerials,
    });
  }
  return found.sort((x, y) => x.name.localeCompare(y.name));
}

/**
 * The certificates of `f` still on its team (`onTeam`: the serials Apple
 * lists now). None: the one that signed it was revoked, and a refresh can't
 * help.
 */
export function liveSerials(f: FoundApp, onTeam: string[]): string[] {
  return f.certSerials.filter((s) => onTeam.some((x) => sameSerial(x, s)));
}

/** The record that lets Sideinstall refresh `f` from now on. */
export function adoptedRecord(f: FoundApp, deviceId: string, appleId: string, onTeam: string[] | null, now: string): AppRecord {
  const serials = onTeam ? liveSerials(f, onTeam) : f.certSerials;
  const suffix = `.${f.teamId}`;
  return {
    bundleId: f.bundleId,
    // SideStore and AltStore add ".TEAMID", as Sideinstall does.
    originalBundleId: f.bundleId.endsWith(suffix) ? f.bundleId.slice(0, -suffix.length) : f.bundleId,
    name: f.name,
    version: f.version,
    deviceId,
    appIds: f.identifiers.map((identifier) => ({ identifier, appIdId: "", expires: null })),
    removedExtensions: [],
    expires: f.expires,
    certSerial: serials[0] ?? "",
    ...(serials.length > 1 ? { certSerials: serials.slice(1) } : {}),
    appleId,
    origin: { kind: "device" },
    installedAt: f.created ?? now,
    refreshedAt: f.created ?? now,
  };
}
