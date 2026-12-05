// Which App IDs an install makes, and the page's entitlement choices for
// each. The engine decides the identifiers (crates/siw-engine/src/flows.rs,
// `identifiers`); this mirrors it so the install page can show them first.

import type {
  DeviceApp,
  EntitlementChoices,
  EntitlementRow,
  IpaBundle,
  IpaInfo,
  ProfileSummary,
} from "../engine-client/protocol";
import type { AppRecord } from "../state/types";

/** What the extensions get: an App ID each, the main app's profile, or left out. */
export type ExtensionMode = "own" | "share" | "remove";

/** One App ID as the entitlement list shows it. */
export interface PlannedAppId {
  /** The bundle path of the bundle it is for: the key of its choices. */
  path: string;
  /** The main app's name, or the extension's executable. */
  label: string;
  identifier: string;
  main: boolean;
  /** Entitlements XML of the bundles signed with its profile. */
  entitlements: (string | null)[];
}

/** The installed identifier for an original one (flows.rs `new_identifier`). */
export function newIdentifier(original: string, team: string): string {
  return original.endsWith(`.${team}`) ? original : `${original}.${team}`;
}

const depth = (b: { path: string }) => b.path.split("/").length;

/**
 * The App IDs installing `info` makes. `previous`: bundle path → identifier
 * of the last install of this app, which a reinstall keeps.
 */
export function plannedAppIds(
  info: IpaInfo,
  team: string,
  options: { keepIds: boolean; mode: ExtensionMode; previous?: Record<string, string> | null },
): PlannedAppId[] {
  const main = info.bundles.find((b) => b.kind === "app");
  if (!main) return [];
  const kept = info.bundles
    .filter((b) => b.kind !== "other" && !(options.mode === "remove" && b.kind === "app_extension"))
    .sort((a, b) => depth(a) - depth(b));
  const previous = options.keepIds ? null : options.previous;
  const mainNew = options.keepIds ? main.bundle_id : (previous?.[main.path] ?? newIdentifier(main.bundle_id, team));
  const identifier = (b: IpaBundle): string => {
    if (options.keepIds) return b.bundle_id;
    if (b.path === main.path) return mainNew;
    const before = previous?.[b.path];
    if (before?.startsWith(`${mainNew}.`)) return before;
    if (b.bundle_id.startsWith(`${main.bundle_id}.`)) return `${mainNew}.${b.bundle_id.slice(main.bundle_id.length + 1)}`;
    return `${mainNew}.${b.bundle_id.split(".").pop() || "extension"}`;
  };
  const entry = (b: IpaBundle, entitlements: (string | null)[]): PlannedAppId => ({
    path: b.path,
    label: b.path === main.path ? info.name : b.executable,
    identifier: identifier(b),
    main: b.path === main.path,
    entitlements,
  });
  if (options.mode === "share") return [entry(main, kept.map((b) => b.entitlements))];
  return kept.map((b) => entry(b, [b.entitlements]));
}

/**
 * The App IDs of an installed app, from its record: null for records that
 * don't keep its bundles' entitlements (installed before they were kept,
 * found on the iPhone, or installed as they were).
 */
export function recordAppIds(a: AppRecord): PlannedAppId[] | null {
  const bundles = a.bundleEntitlements;
  if (!bundles?.length || a.asIs) return null;
  const ids = a.bundleIds ?? {};
  const [main] = bundles;
  const entry = (b: (typeof bundles)[number], entitlements: (string | null)[]): PlannedAppId => ({
    path: b.path,
    label: b.name,
    identifier: ids[b.path] ?? (b === main ? a.bundleId : b.path),
    main: b === main,
    entitlements,
  });
  if (a.sharesMainProfile) return [entry(main, bundles.map((b) => b.xml))];
  return bundles.map((b) => entry(b, [b.xml]));
}

/**
 * An installed app's App IDs with the entitlement keys of their profiles on
 * the iPhone (the newest valid one each; null: none) and, for the main app,
 * of its signature (null: the iPhone didn't list them; extensions aren't
 * in its app list). Null when the app isn't on the iPhone.
 */
export function seenAppIds(
  a: AppRecord,
  apps: DeviceApp[],
  profiles: ProfileSummary[],
): { identifier: string; main: boolean; profile: string[] | null; signed: string[] | null }[] | null {
  const installed = apps.find((x) => x.bundleId === a.bundleId);
  if (!installed) return null;
  const identifiers = a.appIds.length ? a.appIds.map((x) => x.identifier) : [a.bundleId];
  const newest = (identifier: string): ProfileSummary | undefined =>
    profiles
      .filter((p) => {
        const appId = p.applicationIdentifier ?? "";
        const dot = appId.indexOf(".");
        return p.valid && dot > 0 && appId.slice(dot + 1) === identifier;
      })
      .sort((x, y) => Date.parse(y.expires ?? "") - Date.parse(x.expires ?? ""))[0];
  return identifiers.map((identifier, i) => ({
    identifier,
    main: i === 0,
    profile: newest(identifier)?.entitlements ?? null,
    signed: i === 0 ? (installed.entitlements ?? null) : null,
  }));
}

/** Whether `row` is given with these choices. */
export function isOn(row: EntitlementRow, c: EntitlementChoices | undefined): boolean {
  if (!row.grantable) return false;
  return row.declared ? !c?.drop.includes(row.name) : !!c?.add.includes(row.name);
}

/** The choices with `row` turned on or off. */
export function choose(c: EntitlementChoices | undefined, row: EntitlementRow, on: boolean): EntitlementChoices {
  const add = (c?.add ?? []).filter((n) => n !== row.name);
  const drop = (c?.drop ?? []).filter((n) => n !== row.name);
  if (row.declared && !on) drop.push(row.name);
  if (!row.declared && on) add.push(row.name);
  return { add, drop };
}

/** The choices of the App IDs in `ids` that change anything, or undefined when none do. */
export function cleanChoices(
  all: Record<string, EntitlementChoices> | undefined,
  ids: readonly { path: string }[],
): Record<string, EntitlementChoices> | undefined {
  const out: Record<string, EntitlementChoices> = {};
  for (const { path } of ids) {
    const c = all?.[path];
    if (c && (c.add.length || c.drop.length)) out[path] = { add: [...c.add].sort(), drop: [...c.drop].sort() };
  }
  return Object.keys(out).length ? out : undefined;
}

/** Whether two sets of choices for `ids` ask for the same. */
export function sameChoices(
  a: Record<string, EntitlementChoices> | undefined,
  b: Record<string, EntitlementChoices> | undefined,
  ids: readonly { path: string }[],
): boolean {
  return JSON.stringify(cleanChoices(a, ids) ?? {}) === JSON.stringify(cleanChoices(b, ids) ?? {});
}
