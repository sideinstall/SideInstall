// Minimal promise wrappers around IndexedDB: one database, one key-value
// object store. Works on the main thread and in Workers (no DOM, no
// localStorage). Used by the state store (main thread) and by the
// tailscale-web node state (engine Worker).

export interface KvStore {
  get<T = unknown>(key: string): Promise<T | undefined>;
  put(key: string, value: unknown): Promise<void>;
  delete(key: string): Promise<void>;
  /** All entries, in key order. */
  entries<T = unknown>(): Promise<Array<[string, T]>>;
  clear(): Promise<void>;
  close(): void;
}

export class IdbUnavailableError extends Error {
  code = "idb_unavailable" as const;
}

export function idbAvailable(): boolean {
  return typeof indexedDB !== "undefined" && indexedDB !== null;
}

function request<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("IndexedDB request failed"));
  });
}

function transactionDone(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error ?? new Error("IndexedDB transaction aborted"));
    tx.onerror = () => reject(tx.error ?? new Error("IndexedDB transaction failed"));
  });
}

/**
 * Opens (and creates if needed) `dbName` with a single object store
 * `storeName`. The store name is part of the schema, so each database here
 * holds exactly one store and stays at version 1.
 */
export async function openKv(dbName: string, storeName = "kv"): Promise<KvStore> {
  if (!idbAvailable()) throw new IdbUnavailableError("IndexedDB is not available");
  const open = indexedDB.open(dbName, 1);
  open.onupgradeneeded = () => {
    const db = open.result;
    if (!db.objectStoreNames.contains(storeName)) db.createObjectStore(storeName);
  };
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error ?? new IdbUnavailableError("IndexedDB open failed"));
    // Another context holds an older version open; nothing to wait for at version 1.
    open.onblocked = () => reject(new IdbUnavailableError("IndexedDB open blocked"));
  });
  // Let a future schema upgrade in another tab proceed.
  db.onversionchange = () => db.close();

  const run = async <T>(mode: IDBTransactionMode, fn: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> => {
    const tx = db.transaction(storeName, mode);
    const result = request(fn(tx.objectStore(storeName)));
    await transactionDone(tx);
    return result;
  };

  return {
    get: <T>(key: string) => run("readonly", (s) => s.get(key) as IDBRequest<T | undefined>),
    put: async (key, value) => {
      await run("readwrite", (s) => s.put(value, key));
    },
    delete: async (key) => {
      await run("readwrite", (s) => s.delete(key));
    },
    entries: async <T>() => {
      const tx = db.transaction(storeName, "readonly");
      const store = tx.objectStore(storeName);
      const [keys, values] = await Promise.all([request(store.getAllKeys()), request(store.getAll())]);
      await transactionDone(tx);
      return keys.map((k, i) => [String(k), values[i] as T] as [string, T]);
    },
    clear: async () => {
      await run("readwrite", (s) => s.clear());
    },
    close: () => db.close(),
  };
}

/** Deletes a whole database. Resolves even if it did not exist. */
export function deleteDatabase(dbName: string): Promise<void> {
  if (!idbAvailable()) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const req = indexedDB.deleteDatabase(dbName);
    req.onsuccess = () => resolve();
    req.onerror = () => reject(req.error ?? new Error("IndexedDB delete failed"));
    req.onblocked = () => resolve();
  });
}

/** An in-memory KvStore with the same semantics (tests, private mode fallback). */
export function memoryKv(): KvStore {
  const map = new Map<string, unknown>();
  const clone = <T>(v: T): T => (v === undefined ? v : structuredClone(v));
  return {
    get: async <T>(key: string) => clone(map.get(key) as T | undefined),
    put: async (key, value) => {
      map.set(key, clone(value));
    },
    delete: async (key) => {
      map.delete(key);
    },
    entries: async <T>() =>
      [...map.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([k, v]) => [k, clone(v) as T] as [string, T]),
    clear: async () => map.clear(),
    close: () => {},
  };
}
