// The app's persistent state as reactive Svelte state, saved to IndexedDB
// (state/store.ts) and optionally sealed with a passphrase (state/vault.ts).
//
// Usage:
//   await initAppState();             // once, at startup (main thread)
//   app.state!.apps.push(record);     // mutate; autosave writes it shortly after
//   await saveState({ immediate: true }); // when a write must land now
//
// While a passphrase is set and the vault is locked, `app.state` is null and
// `app.locked` is true; call `unlock(passphrase)`.

import { untrack } from "svelte";
import {
  defaultState,
  migrateState,
  StateFormatError,
  StateStore,
  stateFromLegacy,
  toStoredForm,
  type StoredRecordV1,
} from "./store";
import { memoryKv } from "./idb";
import type { StateV1 } from "./types";
import {
  deriveVaultKey,
  open as openVault,
  openWithKey,
  sealWithKey,
  VaultError,
  vaultStatus,
  type VaultKey,
  type VaultStatus,
} from "./vault";

export type AppStatus = "loading" | "ready" | "locked" | "error";

export type AppErrorCode =
  | "storage_damaged"
  | "state_too_new"
  | "vault_unavailable"
  | "save_failed"
  | "load_failed";

export interface AppError {
  code: AppErrorCode;
  message: string;
}

/** Debounce for saves: rapid edits (typing in a field) become one write. */
const SAVE_DELAY_MS = 400;

export const app = $state({
  /** The state; null while loading or locked. */
  state: null as StateV1 | null,
  status: "loading" as AppStatus,
  /** A passphrase is set and the state is not decrypted yet. */
  locked: false,
  /** A passphrase is set (the record in IndexedDB is sealed). */
  encrypted: false,
  /** Whether passphrase encryption works here (needs a secure context). */
  vault: vaultStatus() as VaultStatus,
  /** "memory": IndexedDB failed to open; nothing survives a reload. */
  storage: "indexeddb" as "indexeddb" | "memory",
  /** navigator.storage.persisted(); null = unknown / unsupported. */
  persisted: null as boolean | null,
  /** Unsaved changes are waiting for the debounce. */
  dirty: false,
  saving: false,
  /** RFC 3339 of the last successful write. */
  lastSavedAt: null as string | null,
  error: null as AppError | null,
  /** Repairs made while loading or importing (dropped records and such). */
  warnings: [] as string[],
  /** The first run picked up anisette settings from localStorage `siw.settings`. */
  importedLegacySettings: false,
});

// --- private ------------------------------------------------------------------

let store: StateStore | null = null;
let vaultKey: VaultKey | null = null;
let initPromise: Promise<void> | null = null;
let saveTimer: ReturnType<typeof setTimeout> | null = null;
let waiters: Array<{ resolve: () => void; reject: (e: unknown) => void }> = [];
let writeChain: Promise<void> = Promise.resolve();
/** JSON of what is in IndexedDB, so autosave skips no-op changes. */
let persistedJson: string | null = null;
let channel: BroadcastChannel | null = null;
const tabId = Math.random().toString(36).slice(2);

function setLoaded(state: StateV1, warnings: string[] = []): void {
  persistedJson = JSON.stringify(state);
  app.state = state;
  app.locked = false;
  app.status = "ready";
  app.warnings = warnings;
  app.dirty = false;
}

function setLocked(): void {
  vaultKey = null;
  persistedJson = null;
  app.state = null;
  app.encrypted = true;
  app.locked = true;
  app.status = "locked";
  app.dirty = false;
}

function snapshot(): StateV1 | null {
  return app.state ? ($state.snapshot(app.state) as StateV1) : null;
}

async function write(): Promise<void> {
  const state = snapshot();
  if (!state || !store || app.locked) return;
  const json = JSON.stringify(state);
  app.saving = true;
  try {
    const rec = vaultKey
      ? await store.writeSealed(await sealWithKey(toStoredForm(state), vaultKey))
      : await store.writePlain(state);
    persistedJson = json;
    app.lastSavedAt = rec.savedAt;
    // Edits made while this write ran keep the state dirty.
    app.dirty = JSON.stringify(snapshot()) !== json;
    if (app.error?.code === "save_failed") app.error = null;
    channel?.postMessage({ type: "saved", tab: tabId, savedAt: rec.savedAt });
  } catch (e) {
    app.error = { code: "save_failed", message: String((e as Error)?.message ?? e) };
    throw e;
  } finally {
    app.saving = false;
  }
}

function runWrite(): Promise<void> {
  const pending = waiters;
  waiters = [];
  const p = (writeChain = writeChain.catch(() => {}).then(write));
  p.then(
    () => pending.forEach((w) => w.resolve()),
    (e) => pending.forEach((w) => w.reject(e)),
  );
  return p;
}

async function reloadFromStore(): Promise<void> {
  if (!store) return;
  const rec = await store.read();
  if (!rec) return;
  if (rec.sealed) {
    if (!vaultKey) {
      // Another tab set a passphrase.
      setLocked();
      return;
    }
    try {
      const { state, warnings } = migrateState(await openWithKey(rec.sealed, vaultKey));
      setLoaded(state, warnings);
    } catch {
      // Another tab changed the passphrase.
      setLocked();
    }
    return;
  }
  // Plain record; another tab may have removed the passphrase.
  vaultKey = null;
  app.encrypted = false;
  const { state, warnings } = migrateState(rec.plain);
  setLoaded(state, warnings);
}

function onExternalSave(ev: MessageEvent<{ type?: string; tab?: string }>): void {
  if (ev.data?.type !== "saved" || ev.data.tab === tabId) return;
  // Local edits not yet written win; the next save overwrites the other tab's.
  if (app.dirty || app.saving) return;
  reloadFromStore().catch(() => {});
}

function installLifecycle(): void {
  if (typeof document !== "undefined") {
    // Safari may discard a backgrounded tab without further notice.
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden" && app.dirty) flushSave().catch(() => {});
    });
  }
  if (typeof addEventListener === "function") {
    addEventListener("pagehide", () => {
      if (app.dirty) flushSave().catch(() => {});
    });
  }
  if (typeof BroadcastChannel !== "undefined") {
    channel = new BroadcastChannel("siw-state");
    channel.onmessage = onExternalSave;
  }
}

function installAutosave(): void {
  $effect.root(() => {
    $effect(() => {
      if (!app.state) return;
      // Reading the snapshot subscribes the effect to every field.
      const json = JSON.stringify($state.snapshot(app.state));
      untrack(() => {
        if (json === persistedJson) return;
        saveState().catch(() => {});
      });
    });
  });
}

// --- public -------------------------------------------------------------------

/**
 * Loads the state (or finds it sealed and sets `app.locked`). Safe to call
 * more than once. On the very first run it creates the state from the
 * defaults and the old localStorage settings, and saves it.
 */
export function initAppState(opts: { autosave?: boolean } = {}): Promise<void> {
  if (initPromise) return initPromise;
  initPromise = (async () => {
    app.vault = vaultStatus();
    try {
      store = await StateStore.openIndexedDb();
      app.storage = "indexeddb";
    } catch {
      store = new StateStore(memoryKv());
      app.storage = "memory";
    }
    try {
      app.persisted = (await navigator.storage?.persisted?.()) ?? null;
    } catch {
      app.persisted = null;
    }

    let rec: StoredRecordV1 | null;
    try {
      rec = await store.read();
    } catch (e) {
      app.status = "error";
      app.error = { code: "storage_damaged", message: String((e as Error)?.message ?? e) };
      return;
    }

    try {
      if (!rec) {
        const { state, importedLegacy } = stateFromLegacy();
        app.importedLegacySettings = importedLegacy;
        setLoaded(state);
        await runWrite();
      } else if (rec.sealed) {
        setLocked();
        if (!app.vault.available) {
          app.error = {
            code: "vault_unavailable",
            message: "The saved data is encrypted, and this page can't decrypt it (it needs https).",
          };
        }
      } else {
        const { state, warnings, migrated } = migrateState(rec.plain);
        setLoaded(state, warnings);
        if (migrated) await runWrite();
      }
    } catch (e) {
      app.status = "error";
      app.error =
        e instanceof StateFormatError && e.code === "too_new"
          ? { code: "state_too_new", message: e.message }
          : { code: "load_failed", message: String((e as Error)?.message ?? e) };
      return;
    }

    installLifecycle();
    if (opts.autosave !== false) installAutosave();
  })();
  return initPromise;
}

/**
 * Schedules a save (debounced). Resolves once the write has landed; rejects
 * if it failed (the error also goes to `app.error`). `immediate` skips the
 * debounce.
 */
export function saveState(opts: { immediate?: boolean } = {}): Promise<void> {
  if (!app.state || app.locked) return Promise.resolve();
  app.dirty = true;
  const done = new Promise<void>((resolve, reject) => waiters.push({ resolve, reject }));
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = null;
  if (opts.immediate) {
    runWrite().catch(() => {});
  } else {
    saveTimer = setTimeout(() => {
      saveTimer = null;
      runWrite().catch(() => {});
    }, SAVE_DELAY_MS);
  }
  return done;
}

/** Writes pending changes now (no-op when nothing is pending). */
export function flushSave(): Promise<void> {
  if (saveTimer) {
    clearTimeout(saveTimer);
    saveTimer = null;
    return runWrite();
  }
  if (app.dirty) return runWrite();
  return writeChain.catch(() => {});
}

/** Applies `fn` to the state and saves. Throws while locked. */
export function updateState(fn: (s: StateV1) => void, opts: { immediate?: boolean } = {}): Promise<void> {
  if (!app.state) throw new Error("State is not loaded");
  fn(app.state);
  return saveState(opts);
}

/** A plain (non-proxy) deep copy of the state, for export or postMessage. */
export function snapshotState(): StateV1 | null {
  return snapshot();
}

/** Replaces the whole state (e.g. after an import) and saves it now. */
export async function replaceState(next: StateV1, warnings: string[] = []): Promise<void> {
  if (app.locked) throw new VaultError("wrong_passphrase", "Unlock before replacing the state");
  app.state = next;
  app.warnings = warnings;
  await saveState({ immediate: true });
}

/** Deletes everything stored (including the passphrase) and starts from the defaults. */
export async function resetAllData(): Promise<void> {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = null;
  await writeChain.catch(() => {});
  await store?.clear();
  vaultKey = null;
  app.encrypted = false;
  app.error = null;
  setLoaded(defaultState());
  await runWrite();
}

/**
 * Asks the browser not to evict this site's storage (Safari's 7-day rule for
 * script-writable storage applies to tabs, not to Home Screen apps).
 */
export async function requestPersist(): Promise<boolean> {
  const s = typeof navigator !== "undefined" ? navigator.storage : undefined;
  if (!s?.persist) {
    app.persisted = null;
    return false;
  }
  try {
    const ok = (await s.persisted?.()) || (await s.persist());
    app.persisted = ok;
    return ok;
  } catch {
    return false;
  }
}

// --- vault --------------------------------------------------------------------

function requireVault(): void {
  app.vault = vaultStatus();
  if (!app.vault.available) throw new VaultError("unavailable", "Encryption needs a secure (https) page");
}

/** Decrypts the stored state. Throws VaultError("wrong_passphrase"). */
export async function unlock(passphrase: string): Promise<void> {
  requireVault();
  if (!store) throw new Error("initAppState() first");
  const rec = await store.read();
  if (!rec?.sealed) {
    // Not (or no longer) encrypted.
    await reloadFromStore();
    return;
  }
  const { value, key } = await openVault(rec.sealed, passphrase);
  vaultKey = key;
  const { state, warnings, migrated } = migrateState(value);
  app.encrypted = true;
  app.error = null;
  setLoaded(state, warnings);
  if (migrated) await saveState({ immediate: true });
}

/** Writes pending changes, then forgets the key and the decrypted state. */
export async function lock(): Promise<void> {
  if (!app.encrypted || app.locked) return;
  await flushSave();
  setLocked();
}

/** Turns encryption on. The passphrase is needed after every reload. */
export async function setPassphrase(passphrase: string): Promise<void> {
  requireVault();
  if (!app.state) throw new Error("State is not loaded");
  if (app.encrypted) throw new Error("A passphrase is already set; use changePassphrase()");
  const key = await deriveVaultKey(passphrase);
  vaultKey = key;
  app.encrypted = true;
  try {
    await saveState({ immediate: true });
  } catch (e) {
    vaultKey = null;
    app.encrypted = false;
    throw e;
  }
}

async function verifyPassphrase(passphrase: string): Promise<void> {
  if (!store) throw new Error("initAppState() first");
  await flushSave();
  const rec = await store.read();
  if (!rec?.sealed) throw new Error("No passphrase is set");
  await openVault(rec.sealed, passphrase);
}

/** Re-encrypts with a new passphrase (new salt). */
export async function changePassphrase(current: string, next: string): Promise<void> {
  requireVault();
  if (!app.encrypted || app.locked) throw new Error("Unlock first");
  await verifyPassphrase(current);
  const previous = vaultKey;
  vaultKey = await deriveVaultKey(next);
  try {
    await saveState({ immediate: true });
  } catch (e) {
    vaultKey = previous;
    throw e;
  }
}

/** Turns encryption off: the state is stored in plain form again. */
export async function removePassphrase(current: string): Promise<void> {
  requireVault();
  if (!app.encrypted || app.locked) throw new Error("Unlock first");
  await verifyPassphrase(current);
  const previous = vaultKey;
  vaultKey = null;
  app.encrypted = false;
  try {
    await saveState({ immediate: true });
  } catch (e) {
    vaultKey = previous;
    app.encrypted = true;
    throw e;
  }
}
