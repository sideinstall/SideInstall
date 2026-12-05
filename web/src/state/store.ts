// Persistence for StateV1 (docs/architecture.md section 9,
// docs/code-architecture.md section 6): defaults, validation, migration, and
// the IndexedDB record that holds the state, either plain or sealed by the
// vault. No Svelte here; app-state.svelte.ts wraps it in reactive state.
//
// IndexedDB layout: database "siw", object store "kv", key "state" holds one
// StoredRecord. Everything else the app keeps (IPAs in OPFS, the Worker's
// tailscale node cache) lives elsewhere.

import { sanitizeStorage } from "../lib/ipa-storage";
import { defaultSettings, loadSettings, type SettingsV1 } from "./settings";
import type {
  AppIdRecord,
  AppleRecord,
  AppRecord,
  CertificateRecord,
  ConnectionSettings,
  DeviceRecord,
  IpaOrigin,
  SourceRecord,
  StateV1,
} from "./types";
import { isVaultEnvelope, type VaultEnvelope } from "./vault";
import { openKv, type KvStore } from "./idb";

export const STATE_DB = "siw";
export const STATE_KEY = "state";
export const CURRENT_STATE_VERSION = 1;
/** The settings model's old home (state/settings.ts). Read once, on first run. */
export const LEGACY_SETTINGS_KEY = "siw.settings";

// --- defaults ---------------------------------------------------------------

export function defaultConnection(): ConnectionSettings {
  return {
    // Mode A is the default for most users (docs/architecture.md section 4.2).
    mode: "tailscale",
    wispUrl: "",
    tailscale: { controlUrl: "", exitNode: "" },
  };
}

export function defaultState(): StateV1 {
  return {
    version: 1,
    settings: defaultSettings(),
    connection: defaultConnection(),
    devices: [],
    currentDeviceId: null,
    appleAccounts: [],
    currentAppleId: null,
    apps: [],
    sources: [],
    reminders: { daysBefore: 1 },
  };
}

// --- settings: stored as a diff from the defaults ----------------------------
//
// Like state/settings.ts, only values that differ from the defaults are
// stored, so a new default (anisette servers come and go) reaches everyone
// who never picked their own.

/** Earlier default anisette servers; a stored copy means "the default" (see settings.ts). */
const FORMER_DEFAULT_SERVERS = ["https://ani.sidestore.io"];

export function compactSettings(s: SettingsV1): Record<string, unknown> {
  const d = defaultSettings().anisette;
  const a = s.anisette;
  const anisette: Record<string, unknown> = {};
  if (a.mode !== d.mode) anisette.mode = a.mode;
  if (a.remote.serverUrl !== d.remote.serverUrl) anisette.remote = { serverUrl: a.remote.serverUrl };
  const local: Record<string, string> = {};
  if (a.local.libraryUrl !== d.local.libraryUrl) local.libraryUrl = a.local.libraryUrl;
  if (a.local.emulatorUrl !== d.local.emulatorUrl) local.emulatorUrl = a.local.emulatorUrl;
  if (Object.keys(local).length > 0) anisette.local = local;
  // Keep fields other code may have added to SettingsV1.
  const { version: _v, anisette: _a, ...rest } = s as SettingsV1 & Record<string, unknown>;
  return { ...rest, version: 1, anisette };
}

export function expandSettings(stored: unknown): SettingsV1 {
  const settings = defaultSettings();
  if (!isObj(stored)) return settings;
  const { version: _v, anisette: _a, ...rest } = stored;
  Object.assign(settings, rest);
  const a = isObj(stored.anisette) ? stored.anisette : {};
  if (a.mode === "remote" || a.mode === "local") settings.anisette.mode = a.mode;
  const remote = isObj(a.remote) ? a.remote : {};
  const local = isObj(a.local) ? a.local : {};
  if (typeof remote.serverUrl === "string" && !FORMER_DEFAULT_SERVERS.includes(remote.serverUrl)) {
    settings.anisette.remote.serverUrl = remote.serverUrl;
  }
  if (typeof local.libraryUrl === "string") settings.anisette.local.libraryUrl = local.libraryUrl;
  if (typeof local.emulatorUrl === "string") settings.anisette.local.emulatorUrl = local.emulatorUrl;
  return settings;
}

// --- validation helpers ------------------------------------------------------

type Obj = Record<string, unknown>;

function isObj(x: unknown): x is Obj {
  return typeof x === "object" && x !== null && !Array.isArray(x);
}
function str(x: unknown, fallback = ""): string {
  return typeof x === "string" ? x : fallback;
}
function optStr(x: unknown): string | undefined {
  return typeof x === "string" ? x : undefined;
}
function int(x: unknown, fallback: number, min = 0, max = Number.MAX_SAFE_INTEGER): number {
  const n = typeof x === "number" ? x : typeof x === "string" ? Number(x) : NaN;
  return Number.isFinite(n) ? Math.min(max, Math.max(min, Math.round(n))) : fallback;
}
function strArray(x: unknown): string[] {
  return Array.isArray(x) ? x.filter((v): v is string => typeof v === "string") : [];
}
function strRecord(x: unknown): Record<string, string> | undefined {
  if (!isObj(x)) return undefined;
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(x)) if (typeof v === "string") out[k] = v;
  return out;
}

/** Problems found while reading state; records that can't be used are dropped. */
export type Warnings = string[];

/**
 * The sanitizers keep unknown fields (spread first), so a field added to a
 * record in types.ts survives a load even before this file learns about it.
 */

export function sanitizeConnection(x: unknown): ConnectionSettings {
  const d = defaultConnection();
  if (!isObj(x)) return d;
  const ts = isObj(x.tailscale) ? x.tailscale : {};
  const mode = x.mode === "wisp" || x.mode === "tailscale" ? x.mode : d.mode;
  const nodeState = strRecord(ts.nodeState);
  const tailscale: ConnectionSettings["tailscale"] = {
    ...ts,
    controlUrl: str(ts.controlUrl),
    exitNode: str(ts.exitNode),
  };
  if (nodeState && Object.keys(nodeState).length > 0) tailscale.nodeState = nodeState;
  else delete tailscale.nodeState;
  const { devUrl: _gone, ...rest } = x;
  return { ...rest, mode, wispUrl: str(x.wispUrl), tailscale } as ConnectionSettings;
}

export function sanitizeDevice(x: unknown, w: Warnings): DeviceRecord | null {
  if (!isObj(x)) return null;
  const id = str(x.id) || str(x.udid);
  if (!id) {
    w.push("Dropped a device without an id");
    return null;
  }
  if (!str(x.pairingFile)) w.push(`Device ${id} has no pairing file`);
  return {
    ...x,
    id,
    name: str(x.name),
    model: str(x.model),
    udid: str(x.udid),
    host: str(x.host),
    pairingPort: int(x.pairingPort, 49152, 1, 65535),
    pairingFile: str(x.pairingFile),
    hostAltIrk: optStr(x.hostAltIrk),
    appleId: optStr(x.appleId),
    hostUuid: str(x.hostUuid),
    addedAt: str(x.addedAt),
  } as DeviceRecord;
}

function sanitizeCertificate(x: unknown): CertificateRecord | null {
  if (!isObj(x) || !str(x.serial)) return null;
  return {
    ...x,
    serial: str(x.serial),
    expires: str(x.expires),
    machineName: str(x.machineName),
    p12: str(x.p12),
    p12Password: str(x.p12Password),
  } as CertificateRecord;
}

/** Apple IDs are emails: compared without case. */
export function sameAppleId(a: string, b: string): boolean {
  return a.trim().toLowerCase() === b.trim().toLowerCase();
}

export function sanitizeApple(x: unknown): AppleRecord | null {
  if (!isObj(x) || !str(x.email)) return null;
  return {
    ...x,
    email: str(x.email),
    name: str(x.name),
    teamId: str(x.teamId),
    teamName: str(x.teamName),
    freeAccount: x.freeAccount !== false,
    engineState: str(x.engineState),
    certificate: sanitizeCertificate(x.certificate),
  } as AppleRecord;
}

function sanitizeOrigin(x: unknown): IpaOrigin {
  if (isObj(x)) {
    if (x.kind === "url" && typeof x.url === "string") return { kind: "url", url: x.url };
    if (x.kind === "source" && typeof x.sourceUrl === "string") {
      return {
        kind: "source",
        sourceUrl: x.sourceUrl,
        appBundleId: str(x.appBundleId),
        versionUrl: str(x.versionUrl),
      };
    }
    if (x.kind === "file") return { kind: "file", fileName: str(x.fileName) };
    if (x.kind === "device") return { kind: "device" };
  }
  return { kind: "file", fileName: "" };
}

function sanitizeAppId(x: unknown): AppIdRecord | null {
  if (!isObj(x) || !str(x.identifier)) return null;
  return {
    ...x,
    identifier: str(x.identifier),
    appIdId: str(x.appIdId),
    expires: typeof x.expires === "string" ? x.expires : null,
  } as AppIdRecord;
}

export function sanitizeApp(x: unknown, w: Warnings): AppRecord | null {
  if (!isObj(x)) return null;
  const bundleId = str(x.bundleId);
  if (!bundleId) {
    w.push("Dropped an app without a bundle id");
    return null;
  }
  const appIds = Array.isArray(x.appIds)
    ? x.appIds.map(sanitizeAppId).filter((v): v is AppIdRecord => v !== null)
    : [];
  return {
    ...x,
    bundleId,
    originalBundleId: str(x.originalBundleId, bundleId),
    name: str(x.name, bundleId),
    version: str(x.version),
    deviceId: str(x.deviceId),
    appIds,
    removedExtensions: strArray(x.removedExtensions),
    sharesMainProfile: x.sharesMainProfile === true ? true : undefined,
    capabilities: Array.isArray(x.capabilities)
      ? x.capabilities
          .filter(isObj)
          .filter((c) => typeof c.name === "string" && typeof c.outcome === "string")
          .map((c) => ({ name: str(c.name), outcome: str(c.outcome), detail: optStr(c.detail) }))
      : undefined,
    bundleEntitlements: Array.isArray(x.bundleEntitlements)
      ? x.bundleEntitlements
          .filter(isObj)
          .filter((b) => typeof b.path === "string" && b.path !== "")
          .map((b) => ({ path: str(b.path), name: str(b.name), xml: typeof b.xml === "string" ? b.xml : null }))
      : undefined,
    entitlementChoices: isObj(x.entitlementChoices)
      ? Object.fromEntries(
          Object.entries(x.entitlementChoices)
            .filter((e): e is [string, Record<string, unknown>] => isObj(e[1]))
            .map(([path, c]) => [path, { add: strArray(c.add), drop: strArray(c.drop) }]),
        )
      : undefined,
    expires: str(x.expires),
    certSerial: str(x.certSerial),
    certSerials: Array.isArray(x.certSerials) ? strArray(x.certSerials) : undefined,
    origin: sanitizeOrigin(x.origin),
    keptIpa:
      isObj(x.keptIpa) && str(x.keptIpa.id) && typeof x.keptIpa.size === "number"
        ? { id: str(x.keptIpa.id), size: x.keptIpa.size }
        : undefined,
    storedIpa:
      isObj(x.storedIpa) && str(x.storedIpa.name) && typeof x.storedIpa.size === "number"
        ? { name: str(x.storedIpa.name), size: x.storedIpa.size }
        : undefined,
    icon: optStr(x.icon),
    installedAt: str(x.installedAt),
    refreshedAt: str(x.refreshedAt, str(x.installedAt)),
    channel: optStr(x.channel),
    appleId: optStr(x.appleId),
  } as AppRecord;
}

export function sanitizeSourceRecord(x: unknown): SourceRecord | null {
  if (!isObj(x) || !str(x.url)) return null;
  return {
    ...x,
    url: str(x.url),
    name: str(x.name),
    fetchedAt: optStr(x.fetchedAt),
    cache: x.cache,
  } as SourceRecord;
}

function sanitizeList<T>(x: unknown, fn: (v: unknown, w: Warnings) => T | null, w: Warnings): T[] {
  if (!Array.isArray(x)) return [];
  return x.map((v) => fn(v, w)).filter((v): v is T => v !== null);
}

function dedupe<T>(items: T[], key: (t: T) => string): T[] {
  const seen = new Map<string, T>();
  for (const it of items) seen.set(key(it), it); // last one wins
  return [...seen.values()];
}

// --- migration ----------------------------------------------------------------

export class StateFormatError extends Error {
  constructor(
    public code: "not_state" | "too_new",
    message: string,
  ) {
    super(message);
    this.name = "StateFormatError";
  }
}

export interface MigrationResult {
  state: StateV1;
  warnings: Warnings;
  /** The input was an older version (or needed repairs worth saving). */
  migrated: boolean;
}

/**
 * Turns anything that claims to be app state into a valid StateV1: runs the
 * version migrations, fills defaults and drops records it can't use.
 * Accepts the stored form (compact settings) and the full form alike.
 */
export function migrateState(input: unknown): MigrationResult {
  if (!isObj(input)) throw new StateFormatError("not_state", "Not a Sideinstall Web state object");
  const w: Warnings = [];
  let raw: Obj = input;
  let migrated = false;

  const version = typeof raw.version === "number" ? raw.version : 0;
  if (version > CURRENT_STATE_VERSION) {
    throw new StateFormatError("too_new", `State version ${version} is newer than this app understands`);
  }
  if (version === 0) {
    // Version 0 is the pre-StateV1 era: only SettingsV1 (or a fragment of it) existed.
    if (!("anisette" in raw) && !("settings" in raw)) {
      throw new StateFormatError("not_state", "Not a Sideinstall Web state object");
    }
    raw = "settings" in raw ? { ...raw, version: 1 } : { version: 1, settings: raw };
    migrated = true;
  }
  // Future: `if (version < 2) raw = v1ToV2(raw)` etc., each step setting migrated = true.

  const devices = dedupe(sanitizeList(raw.devices, sanitizeDevice, w), (d) => d.id);
  const apps = dedupe(sanitizeList(raw.apps, sanitizeApp, w), (a) => `${a.deviceId}\u0000${a.bundleId}`);
  const sources = dedupe(
    sanitizeList(raw.sources, (v) => sanitizeSourceRecord(v), w),
    (s) => s.url,
  );
  const currentDeviceId =
    typeof raw.currentDeviceId === "string" && devices.some((d) => d.id === raw.currentDeviceId)
      ? raw.currentDeviceId
      : (devices[0]?.id ?? null);
  const reminders = isObj(raw.reminders) ? raw.reminders : {};
  // One Apple ID (`apple`) became a list (2026-12-01).
  let appleAccounts = dedupe(
    sanitizeList(raw.appleAccounts, (v) => sanitizeApple(v), w),
    (a) => a.email.toLowerCase(),
  );
  if (!Array.isArray(raw.appleAccounts) && "apple" in raw) {
    const legacy = sanitizeApple(raw.apple);
    appleAccounts = legacy ? [legacy] : [];
    migrated = true;
  }
  const currentAppleId =
    typeof raw.currentAppleId === "string" && appleAccounts.some((a) => sameAppleId(a.email, raw.currentAppleId as string))
      ? raw.currentAppleId
      : (appleAccounts[0]?.email ?? null);

  const { version: _v, apple: _apple, ...rest } = raw;
  const state: StateV1 = {
    ...(rest as Partial<StateV1>),
    version: 1,
    settings: expandSettings(raw.settings),
    connection: sanitizeConnection(raw.connection),
    devices,
    currentDeviceId,
    appleAccounts,
    currentAppleId,
    apps,
    sources,
    reminders: { ...reminders, daysBefore: int(reminders.daysBefore, 1, 0, 60) },
    storage: raw.storage === undefined ? undefined : sanitizeStorage(raw.storage),
  };
  return { state, warnings: w, migrated };
}

/** StateV1 in its stored form: settings reduced to what differs from the defaults. */
export function toStoredForm(state: StateV1): Obj {
  return { ...state, settings: compactSettings(state.settings) };
}

/**
 * First run: defaults plus the anisette settings kept in localStorage by the
 * earlier settings model. Main thread only. The old key is left in place.
 */
export function stateFromLegacy(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): {
  state: StateV1;
  importedLegacy: boolean;
} {
  const state = defaultState();
  let importedLegacy = false;
  try {
    if (storage?.getItem(LEGACY_SETTINGS_KEY) != null) {
      state.settings = loadSettings();
      importedLegacy = true;
    }
  } catch {
    // localStorage can throw (blocked storage); defaults are fine.
  }
  return { state, importedLegacy };
}

// --- the stored record ---------------------------------------------------------

export interface StoredRecordV1 {
  format: "siw-state";
  version: 1;
  /** RFC 3339. */
  savedAt: string;
  /** Exactly one of `plain` / `sealed`. `plain` is the stored form of StateV1. */
  plain?: unknown;
  /** Vault envelope whose plaintext is the stored form of StateV1. */
  sealed?: VaultEnvelope;
}

export function isStoredRecord(x: unknown): x is StoredRecordV1 {
  return isObj(x) && x.format === "siw-state" && (x.plain !== undefined || isVaultEnvelope(x.sealed));
}

/** Reads and writes the single state record. */
export class StateStore {
  constructor(private kv: KvStore) {}

  static async openIndexedDb(): Promise<StateStore> {
    return new StateStore(await openKv(STATE_DB));
  }

  async read(): Promise<StoredRecordV1 | null> {
    const rec = await this.kv.get<unknown>(STATE_KEY);
    if (rec === undefined || rec === null) return null;
    if (!isStoredRecord(rec)) throw new StateFormatError("not_state", "The stored state record is damaged");
    return rec;
  }

  async writePlain(state: StateV1): Promise<StoredRecordV1> {
    const rec: StoredRecordV1 = {
      format: "siw-state",
      version: 1,
      savedAt: new Date().toISOString(),
      plain: toStoredForm(state),
    };
    await this.kv.put(STATE_KEY, rec);
    return rec;
  }

  async writeSealed(envelope: VaultEnvelope): Promise<StoredRecordV1> {
    const rec: StoredRecordV1 = {
      format: "siw-state",
      version: 1,
      savedAt: new Date().toISOString(),
      sealed: envelope,
    };
    await this.kv.put(STATE_KEY, rec);
    return rec;
  }

  async clear(): Promise<void> {
    await this.kv.delete(STATE_KEY);
  }

  close(): void {
    this.kv.close();
  }
}
