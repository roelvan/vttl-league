// Tiny zero-dependency IndexedDB key-value store for read-only display caches
// (past club days, division weeks, club list, strength lists, standings).
//
// Keeps localStorage (~5 MB limit) lean and reserved for critical offline-scoring state
// (`vl.workspace`, `vl.me`, `vl.matches.current`). Falls back silently when IndexedDB is
// unavailable (SSR/Node tests, Safari private mode, quota errors).

const DB_NAME = 'vttl-cache';
const DB_VERSION = 1;
const STORE = 'kv';

interface StoredRecord<T = unknown> {
  v: T;
  at: number;
}

let dbPromise: Promise<IDBDatabase | null> | null = null;

function openDb(): Promise<IDBDatabase | null> {
  if (dbPromise) return dbPromise;
  if (typeof indexedDB === 'undefined') {
    dbPromise = Promise.resolve(null);
    return dbPromise;
  }
  dbPromise = new Promise((resolve) => {
    try {
      const req = indexedDB.open(DB_NAME, DB_VERSION);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE);
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => resolve(null);
      req.onblocked = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
  return dbPromise;
}

export async function idbGet<T>(key: string): Promise<T | undefined> {
  const db = await openDb();
  if (!db) return undefined;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, 'readonly');
      const req = tx.objectStore(STORE).get(key);
      req.onsuccess = () => {
        const rec = req.result as StoredRecord<T> | undefined;
        resolve(rec ? rec.v : undefined);
      };
      req.onerror = () => resolve(undefined);
    } catch {
      resolve(undefined);
    }
  });
}

export async function idbSet<T>(key: string, value: T): Promise<void> {
  const db = await openDb();
  if (!db) return;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, 'readwrite');
      tx.objectStore(STORE).put({ v: value, at: Date.now() } satisfies StoredRecord<T>, key);
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
      tx.onabort = () => resolve();
    } catch {
      resolve();
    }
  });
}

/** Keeps at most `maxItems` newest entries whose key starts with `prefix`. */
export async function idbPrune(prefix: string, maxItems: number): Promise<void> {
  const db = await openDb();
  if (!db) return;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, 'readwrite');
      const store = tx.objectStore(STORE);
      const entries: { key: IDBValidKey; at: number }[] = [];
      const req = store.openCursor();
      req.onsuccess = () => {
        const cur = req.result;
        if (cur) {
          if (typeof cur.key === 'string' && cur.key.startsWith(prefix)) {
            const rec = cur.value as StoredRecord | undefined;
            entries.push({ key: cur.key, at: rec?.at ?? 0 });
          }
          cur.continue();
        } else if (entries.length > maxItems) {
          entries.sort((a, b) => b.at - a.at);
          for (const e of entries.slice(maxItems)) store.delete(e.key);
        }
      };
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
      tx.onabort = () => resolve();
    } catch {
      resolve();
    }
  });
}
