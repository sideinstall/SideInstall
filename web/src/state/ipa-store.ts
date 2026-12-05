// IPAs installed from a file, kept in this browser (IndexedDB, a database of
// their own) so that changing an installed app's entitlements, or a refresh
// that has to reinstall it, doesn't ask for the file again. Downloaded ones
// aren't kept: they're downloaded again. An app record's `keptIpa.id` is
// the key of its IPA. The browser may still clear site data, so whoever
// reads one falls back to asking for the file.

import { idbAvailable, openKv, type KvStore } from "./idb";

const DB_NAME = "siw-ipas";

/**
 * Off for now: the IPAs share the site's storage quota with the state, and
 * a few big ones could fill it, so that saving the state fails. Until then
 * nothing is kept, and the pages show nothing of it (no record has
 * `keptIpa`).
 */
export const KEEPING_IPAS = false;

export interface KeptIpa {
  file: Blob;
  name: string;
  size: number;
  /** RFC 3339. */
  savedAt: string;
}

let opened: Promise<KvStore> | null = null;
let override: KvStore | null = null;

/** Tests: use `kv` instead of IndexedDB (null: back to IndexedDB). */
export function useIpaStore(kv: KvStore | null): void {
  override = kv;
  opened = null;
}

function db(): Promise<KvStore> {
  if (override) return Promise.resolve(override);
  if (!idbAvailable()) return Promise.reject(new Error("IndexedDB is not available"));
  opened ??= openKv(DB_NAME, "ipas").catch((e) => {
    opened = null;
    throw e;
  });
  return opened;
}

/** Keeps `file` as the IPA of the record at `key`. False when the browser wouldn't (no room, private mode). */
export async function keepIpa(key: string, file: Blob, name: string): Promise<boolean> {
  try {
    const kv = await db();
    await kv.put(key, { file, name, size: file.size, savedAt: new Date().toISOString() } satisfies KeptIpa);
    return true;
  } catch {
    return false;
  }
}

/** The IPA kept for `key`, if it is still here. */
export async function keptIpa(key: string): Promise<KeptIpa | undefined> {
  try {
    const v = await (await db()).get<KeptIpa>(key);
    return v?.file instanceof Blob ? v : undefined;
  } catch {
    return undefined;
  }
}

/** Deletes the kept IPAs whose keys aren't in `keep` (records gone, or no longer from a file). */
export async function pruneIpas(keep: ReadonlySet<string>): Promise<void> {
  try {
    const kv = await db();
    for (const [key] of await kv.entries()) {
      if (!keep.has(key)) await kv.delete(key);
    }
  } catch {
    // Nothing kept, or no IndexedDB.
  }
}

/** How many IPAs are kept and their bytes. */
export async function keptIpaTotal(): Promise<{ count: number; bytes: number }> {
  try {
    const all = await (await db()).entries<KeptIpa>();
    return { count: all.length, bytes: all.reduce((n, [, v]) => n + (v?.size ?? 0), 0) };
  } catch {
    return { count: 0, bytes: 0 };
  }
}

/** Deletes every kept IPA. */
export async function clearIpas(): Promise<void> {
  try {
    await (await db()).clear();
  } catch {
    // Nothing to clear.
  }
}
