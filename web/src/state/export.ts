// Export and import of the whole state as a JSON file
// (docs/architecture.md section 9). IPAs are never included.
//
// File format:
//   { format: "siw-export", version: 1, exportedAt, encrypted: false, state: StateV1 }
//   { format: "siw-export", version: 1, exportedAt, encrypted: true,  vault: VaultEnvelope }
// The envelope is the one the vault uses at rest; its plaintext is StateV1.
// It opens with a passphrase, a passkey for this site, or either (both set).
// Imports also accept a bare StateV1 object or a bare vault envelope.

import { migrateState, sameAppleId, StateFormatError } from "./store";
import type { AppRecord, DeviceRecord, SourceRecord, StateV1 } from "./types";
import {
  isVaultEnvelope,
  newVaultKey,
  open as openVault,
  openWithPasskey,
  sealWithKey,
  vaultMethods,
  VaultError,
  withPasskey,
  withPassphrase,
  type PasskeySecret,
  type PasskeySlot,
  type VaultEnvelope,
} from "./vault";

export const EXPORT_FORMAT = "siw-export";
export const EXPORT_VERSION = 1;
/** Refuse anything bigger: a state file is kilobytes, a few MB with icons. */
export const MAX_IMPORT_BYTES = 32 * 1024 * 1024;

export interface ExportFileV1 {
  format: typeof EXPORT_FORMAT;
  version: typeof EXPORT_VERSION;
  /** RFC 3339. */
  exportedAt: string;
  app: "Sideinstall Web";
  encrypted: boolean;
  /** When not encrypted. */
  state?: StateV1;
  /** When encrypted: plaintext is StateV1. */
  vault?: VaultEnvelope;
}

export type ImportErrorCode = "too_large" | "not_json" | "not_export" | "too_new" | "needs_passphrase";

export class ImportError extends Error {
  constructor(
    public code: ImportErrorCode,
    message: string,
    /** For "needs_passphrase": what opens the file. */
    public methods?: { passphrase: boolean; passkeys: PasskeySlot[] },
  ) {
    super(message);
    this.name = "ImportError";
  }
}

/** How to lock an export: a passphrase, a passkey's secret (lib/passkey.ts), or both. */
export interface ExportLock {
  passphrase?: string;
  passkey?: PasskeySecret;
  iterations?: number;
}

/** How to open an encrypted import. `passkey` asks the user (lib/passkey.ts). */
export interface ImportUnlock {
  passphrase?: string;
  passkey?: (slots: PasskeySlot[]) => Promise<{ credentialId: string; output: Uint8Array }>;
}

// --- export -------------------------------------------------------------------

export async function buildExport(state: StateV1, opts: ExportLock & { now?: Date } = {}): Promise<ExportFileV1> {
  const base = {
    format: EXPORT_FORMAT,
    version: EXPORT_VERSION,
    exportedAt: (opts.now ?? new Date()).toISOString(),
    app: "Sideinstall Web",
  } as const;
  // Round-trip through JSON: drops proxies, undefined and functions.
  const plain = JSON.parse(JSON.stringify(state)) as StateV1;
  if (opts.passphrase || opts.passkey) {
    let key = newVaultKey();
    if (opts.passphrase) key = await withPassphrase(key, opts.passphrase, { iterations: opts.iterations });
    if (opts.passkey) key = await withPasskey(key, opts.passkey);
    return { ...base, encrypted: true, vault: await sealWithKey(plain, key) };
  }
  return { ...base, encrypted: false, state: plain };
}

export async function exportText(state: StateV1, opts: ExportLock & { now?: Date } = {}): Promise<string> {
  return JSON.stringify(await buildExport(state, opts), null, 2) + "\n";
}

export function exportFileName(now: Date = new Date(), encrypted = false): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  const day = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
  return `sideinstall-web-${day}${encrypted ? "-encrypted" : ""}.json`;
}

export async function exportBlob(
  state: StateV1,
  opts: ExportLock & { now?: Date } = {},
): Promise<{ blob: Blob; fileName: string }> {
  const text = await exportText(state, opts);
  return {
    blob: new Blob([text], { type: "application/json" }),
    fileName: exportFileName(opts.now, !!(opts.passphrase || opts.passkey)),
  };
}

/** Main thread: hands the file to the browser's download UI. */
export function saveBlobAs(blob: Blob, fileName: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = fileName;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
  // Safari needs the URL alive until the download has started.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

// --- import -------------------------------------------------------------------

export type ParsedImport =
  | { encrypted: false; state: StateV1; warnings: string[]; exportedAt?: string }
  | { encrypted: true; envelope: VaultEnvelope; exportedAt?: string };

async function readText(input: string | Blob | ArrayBuffer | Uint8Array): Promise<string> {
  if (typeof input === "string") {
    if (input.length > MAX_IMPORT_BYTES) throw new ImportError("too_large", "The file is too large");
    return input;
  }
  const size = input instanceof Blob ? input.size : input.byteLength;
  if (size > MAX_IMPORT_BYTES) throw new ImportError("too_large", "The file is too large");
  const bytes = input instanceof Blob ? new Uint8Array(await input.arrayBuffer()) : new Uint8Array(input);
  return new TextDecoder().decode(bytes);
}

function fromPlainState(raw: unknown, exportedAt?: string): ParsedImport {
  try {
    const { state, warnings } = migrateState(raw);
    return { encrypted: false, state, warnings, exportedAt };
  } catch (e) {
    if (e instanceof StateFormatError && e.code === "too_new") throw new ImportError("too_new", e.message);
    throw new ImportError("not_export", "The file holds no Sideinstall Web data");
  }
}

/** Reads an export file. Encrypted files come back as an envelope for `decryptImport`. */
export async function parseImport(input: string | Blob | ArrayBuffer | Uint8Array): Promise<ParsedImport> {
  const text = (await readText(input)).replace(/^﻿/, "");
  let json: unknown;
  try {
    json = JSON.parse(text);
  } catch {
    throw new ImportError("not_json", "The file is not JSON");
  }
  if (typeof json !== "object" || json === null || Array.isArray(json)) {
    throw new ImportError("not_export", "The file holds no Sideinstall Web data");
  }
  const obj = json as Record<string, unknown>;
  if (obj.format === EXPORT_FORMAT) {
    if (typeof obj.version !== "number" || obj.version > EXPORT_VERSION) {
      throw new ImportError("too_new", "The file comes from a newer version of Sideinstall Web");
    }
    const exportedAt = typeof obj.exportedAt === "string" ? obj.exportedAt : undefined;
    if (obj.vault !== undefined) {
      if (!isVaultEnvelope(obj.vault)) throw new ImportError("not_export", "The encrypted part is damaged");
      return { encrypted: true, envelope: obj.vault, exportedAt };
    }
    return fromPlainState(obj.state, exportedAt);
  }
  if (isVaultEnvelope(obj)) return { encrypted: true, envelope: obj };
  return fromPlainState(obj);
}

/**
 * Decrypts an encrypted import: with the passkey when one is given and the
 * file has a passkey slot, else with the passphrase. Throws VaultError
 * ("wrong_passphrase", "wrong_passkey", "no_passphrase").
 */
export async function decryptImport(
  parsed: ParsedImport,
  unlock: string | ImportUnlock,
): Promise<{ state: StateV1; warnings: string[] }> {
  if (!parsed.encrypted) return { state: parsed.state, warnings: parsed.warnings };
  const u = typeof unlock === "string" ? { passphrase: unlock } : unlock;
  const { value } =
    u.passkey && vaultMethods(parsed.envelope).passkeys.length
      ? await openWithPasskey(parsed.envelope, u.passkey)
      : await openVault(parsed.envelope, u.passphrase ?? "");
  const p = fromPlainState(value, parsed.exportedAt);
  if (p.encrypted) throw new ImportError("not_export", "Nested encryption is not supported");
  return { state: p.state, warnings: p.warnings };
}

// --- merge --------------------------------------------------------------------

export type ImportMode = "merge" | "replace";

export interface ImportSummary {
  mode: ImportMode;
  devices: { added: number; updated: number };
  apps: { added: number; updated: number };
  sources: { added: number; updated: number };
  /** Apple IDs added from the file (one already here keeps its own sign-in). */
  apple: { added: number };
}

function time(s: string | undefined): number {
  const t = s ? Date.parse(s) : NaN;
  return Number.isFinite(t) ? t : 0;
}

function mergeById<T>(
  current: T[],
  incoming: T[],
  key: (t: T) => string,
  incomingWins: (cur: T, inc: T) => boolean,
  combine: (cur: T, inc: T) => T = (_cur, inc) => inc,
): { items: T[]; added: number; updated: number } {
  const items = [...current];
  const index = new Map(items.map((t, i) => [key(t), i]));
  let added = 0;
  let updated = 0;
  for (const inc of incoming) {
    const i = index.get(key(inc));
    if (i === undefined) {
      index.set(key(inc), items.length);
      items.push(inc);
      added++;
    } else if (incomingWins(items[i], inc)) {
      items[i] = combine(items[i], inc);
      updated++;
    }
  }
  return { items, added, updated };
}

/**
 * Merge: records from the file are added to the current ones. Where both
 * have the same device / app / source, the more recent one is kept. The
 * current settings, connection and reminder preferences stay; the Apple
 * account comes from the file only when none is signed in here.
 */
export function mergeStates(current: StateV1, incoming: StateV1): { state: StateV1; summary: ImportSummary } {
  const devices = mergeById<DeviceRecord>(
    current.devices,
    incoming.devices,
    (d) => d.id,
    (cur, inc) => time(inc.addedAt) > time(cur.addedAt) || (!cur.pairingFile && !!inc.pairingFile),
  );
  const apps = mergeById<AppRecord>(
    current.apps,
    incoming.apps,
    (a) => `${a.deviceId}\u0000${a.bundleId}`,
    (cur, inc) => time(inc.refreshedAt) > time(cur.refreshedAt),
  );
  const sources = mergeById<SourceRecord>(
    current.sources,
    incoming.sources,
    (s) => s.url,
    (cur, inc) => time(inc.fetchedAt) > time(cur.fetchedAt),
    // A newer record without a cached copy keeps the one we have.
    (cur, inc) => ({ ...cur, ...inc, cache: inc.cache ?? cur.cache }),
  );
  // Apple IDs: the ones only the file has; one signed in here keeps its own session.
  const newAccounts = incoming.appleAccounts.filter((a) => !current.appleAccounts.some((c) => sameAppleId(c.email, a.email)));
  const appleAccounts = [...current.appleAccounts, ...newAccounts];
  const connection =
    !current.connection.tailscale.nodeState && incoming.connection.tailscale.nodeState
      ? {
          ...current.connection,
          tailscale: { ...current.connection.tailscale, nodeState: incoming.connection.tailscale.nodeState },
        }
      : current.connection;
  const state: StateV1 = {
    ...current,
    connection,
    devices: devices.items,
    currentDeviceId: current.currentDeviceId ?? incoming.currentDeviceId ?? devices.items[0]?.id ?? null,
    appleAccounts,
    currentAppleId: current.currentAppleId ?? incoming.currentAppleId ?? appleAccounts[0]?.email ?? null,
    apps: apps.items,
    sources: sources.items,
    // Where IPAs are kept: the file's, when none is set here.
    storage: current.storage && current.storage.kind !== "off" ? current.storage : (incoming.storage ?? current.storage),
  };
  return {
    state,
    summary: {
      mode: "merge",
      devices: { added: devices.added, updated: devices.updated },
      apps: { added: apps.added, updated: apps.updated },
      sources: { added: sources.added, updated: sources.updated },
      apple: { added: newAccounts.length },
    },
  };
}

/**
 * Parses, decrypts (if needed), migrates and applies an export file to
 * `current`. Returns the new state; the caller stores it (replaceState).
 * Throws ImportError("needs_passphrase", with what opens it) for an
 * encrypted file given neither a passphrase nor a passkey.
 */
export async function importState(
  current: StateV1,
  input: string | Blob | ArrayBuffer | Uint8Array,
  opts: { mode: ImportMode } & ImportUnlock,
): Promise<{ state: StateV1; summary: ImportSummary; warnings: string[] }> {
  const parsed = await parseImport(input);
  if (parsed.encrypted && !opts.passphrase && !opts.passkey) {
    throw new ImportError("needs_passphrase", "The file is encrypted", vaultMethods(parsed.envelope));
  }
  let incoming: { state: StateV1; warnings: string[] };
  try {
    incoming = await decryptImport(parsed, { passphrase: opts.passphrase, passkey: opts.passkey });
  } catch (e) {
    if (e instanceof VaultError || e instanceof ImportError) throw e;
    throw new ImportError("not_export", String((e as Error)?.message ?? e));
  }
  if (opts.mode === "replace") {
    const s = incoming.state;
    return {
      state: s,
      warnings: incoming.warnings,
      summary: {
        mode: "replace",
        devices: { added: s.devices.length, updated: 0 },
        apps: { added: s.apps.length, updated: 0 },
        sources: { added: s.sources.length, updated: 0 },
        apple: { added: s.appleAccounts.length },
      },
    };
  }
  const { state, summary } = mergeStates(current, incoming.state);
  return { state, summary, warnings: incoming.warnings };
}
