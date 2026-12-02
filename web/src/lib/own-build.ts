// A developer installing their own build. By default every identifier gets
// the team's ID appended ("com.example.app" → "com.example.app.TEAMID"), as
// SideStore does; two options go past that, offered only when they apply:
//
// - As it is: the IPA's own provisioning profile (a development, ad hoc or
//   enterprise build) already lets it on this iPhone. Nothing is signed, no
//   Apple ID is needed, and it can't be refreshed here.
// - Keeping its identifiers: signed again with the Apple ID here, when the
//   identifiers are the team's (its App ID is on the team, or the team
//   signed the IPA). Apple refuses an identifier another team owns.

import type { IpaInfo } from "../engine-client/protocol";

export type AsIsCheck =
  | { ok: true; /** RFC 3339: the earliest of its profiles' expiry. */ expires: string | null }
  | { ok: false; why: "encrypted" | "unsigned" | "expired" | "other_device" | "other_app" };

/** Whether an App ID pattern ("TEAMID.com.x.app", "TEAMID.com.x.*", "TEAMID.*") covers `bundleId`. */
function covers(applicationIdentifier: string, bundleId: string): boolean {
  const dot = applicationIdentifier.indexOf(".");
  const pattern = dot < 0 ? applicationIdentifier : applicationIdentifier.slice(dot + 1);
  return pattern.endsWith("*") ? bundleId.startsWith(pattern.slice(0, -1)) : pattern === bundleId;
}

/**
 * Whether `info` installs on the device with `udid` without being signed
 * again; null when the IPA has no profile of its own at all (nothing to say).
 */
export function asIsCheck(info: IpaInfo, udid: string, now = Date.now()): AsIsCheck | null {
  const bundles = info.bundles.filter((b) => b.kind !== "other");
  if (!bundles.some((b) => b.profile)) return null;
  if (info.encrypted) return { ok: false, why: "encrypted" };
  let expires: string | null = null;
  for (const b of bundles) {
    const p = b.profile;
    if (!p || !b.entitlements) return { ok: false, why: "unsigned" };
    if (!p.all_devices && !p.devices.some((d) => d.toLowerCase() === udid.toLowerCase())) {
      return { ok: false, why: "other_device" };
    }
    if (p.expires && Date.parse(p.expires) <= now) return { ok: false, why: "expired" };
    if (!p.application_identifier || !covers(p.application_identifier, b.bundle_id)) {
      return { ok: false, why: "other_app" };
    }
    if (b.team_id && p.team_ids.length && !p.team_ids.includes(b.team_id)) return { ok: false, why: "other_app" };
    if (p.expires && (!expires || p.expires < expires)) expires = p.expires;
  }
  return { ok: true, expires };
}

export type KeepIdsReason =
  /** The team already has the main app's App ID. */
  | "app_id"
  /** The team signed the IPA. */
  | "signed";

/**
 * Why keeping the IPA's own identifiers makes sense for the team `teamId`;
 * null when it doesn't (someone else's IPA), or changes nothing. `teamAppIds`:
 * the team's App ID identifiers, null while unknown.
 */
export function keepIdsReason(info: IpaInfo, teamId: string, teamAppIds: ReadonlySet<string> | null): KeepIdsReason | null {
  const main = info.bundles[0];
  if (!main || main.kind !== "app") return null;
  // The default would give the same identifier.
  if (main.bundle_id.endsWith(`.${teamId}`)) return null;
  if (teamAppIds?.has(main.bundle_id)) return "app_id";
  if (main.team_id === teamId || main.profile?.team_ids.includes(teamId)) return "signed";
  return null;
}
