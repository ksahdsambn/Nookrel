export interface DraftStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface AsyncDraftStorageLike {
  getItem(key: string): Promise<string | null>;
  setItem(key: string, value: string): Promise<void>;
  removeItem(key: string): Promise<void>;
}

export interface StoredDraft {
  accountUid: string;
  resourceKey: string;
  content: string;
  baseVersion?: number;
  updatedAtMs: number;
}

export interface DraftSaveOutcome {
  saved: boolean;
  reason: "saved_local" | "sensitive_policy_disabled" | "storage_error";
}

export interface SubmitOutcome {
  submitted: boolean;
  blockedOffline: boolean;
  versionConflict?: boolean;
}

const KEY_PREFIX = "nookrel:draft:v1:";
const IDB_NAME = "nookrel_local_drafts_v1";
const IDB_STORE = "drafts";

export function draftStorageKey(accountUid: string, resourceKey: string): string {
  return `${KEY_PREFIX}${encodeURIComponent(accountUid)}:${encodeURIComponent(resourceKey)}`;
}

const noopSyncStorage: DraftStorageLike = {
  getItem: () => null,
  setItem: () => {},
  removeItem: () => {},
};

let sharedIdbPromise: Promise<IDBDatabase> | null = null;

function openSharedDraftIdb(): Promise<IDBDatabase> {
  if (sharedIdbPromise) return sharedIdbPromise;
  sharedIdbPromise = new Promise<IDBDatabase>((resolve, reject) => {
    try {
      const req = indexedDB.open(IDB_NAME, 1);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(IDB_STORE)) {
          db.createObjectStore(IDB_STORE);
        }
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => {
        sharedIdbPromise = null;
        reject(req.error ?? new Error("IndexedDB open failed"));
      };
    } catch (err) {
      sharedIdbPromise = null;
      reject(err);
    }
  });
  return sharedIdbPromise;
}

export function createIndexedDbDraftStorage(): AsyncDraftStorageLike | null {
  if (typeof indexedDB === "undefined") {
    return null;
  }
  return {
    async getItem(key: string): Promise<string | null> {
      const db = await openSharedDraftIdb();
      return new Promise<string | null>((resolve, reject) => {
        const tx = db.transaction(IDB_STORE, "readonly");
        const req = tx.objectStore(IDB_STORE).get(key);
        req.onsuccess = () => resolve(typeof req.result === "string" ? req.result : null);
        req.onerror = () => reject(req.error ?? new Error("IndexedDB read failed"));
      });
    },
    async setItem(key: string, value: string): Promise<void> {
      const db = await openSharedDraftIdb();
      return new Promise<void>((resolve, reject) => {
        const tx = db.transaction(IDB_STORE, "readwrite");
        tx.objectStore(IDB_STORE).put(value, key);
        tx.oncomplete = () => resolve();
        tx.onerror = () => reject(tx.error ?? new Error("IndexedDB write failed"));
      });
    },
    async removeItem(key: string): Promise<void> {
      const db = await openSharedDraftIdb();
      return new Promise<void>((resolve, reject) => {
        const tx = db.transaction(IDB_STORE, "readwrite");
        tx.objectStore(IDB_STORE).delete(key);
        tx.oncomplete = () => resolve();
        tx.onerror = () => reject(tx.error ?? new Error("IndexedDB delete failed"));
      });
    },
  };
}

export function createBrowserDraftController(
  accountUid: string,
  resourceKey: string,
  disableLocalDraft = false,
): DraftController {
  const syncFallback =
    typeof window !== "undefined" && window.localStorage ? window.localStorage : noopSyncStorage;
  const asyncBackend = createIndexedDbDraftStorage();
  return new DraftController(syncFallback, accountUid, resourceKey, disableLocalDraft, asyncBackend);
}

export function hasDraftVersionConflict(
  draft: Pick<StoredDraft, "baseVersion"> | null | undefined,
  currentServerVersion: number,
): boolean {
  if (!draft || draft.baseVersion === undefined) return false;
  return draft.baseVersion !== currentServerVersion;
}

/**
 * Account-isolated local draft store backed by IndexedDB with synchronous
 * localStorage fallback for unit tests, offline submit blocking, and
 * sensitive-policy local persistence disablement (T029 / P0-6).
 */
export class DraftController {
  private readonly storage: DraftStorageLike;
  private readonly asyncStorage: AsyncDraftStorageLike | null;
  private accountUid: string;
  private readonly resourceKey: string;
  private disableLocalDraft: boolean;

  constructor(
    storage: DraftStorageLike,
    accountUid: string,
    resourceKey: string,
    disableLocalDraft = false,
    asyncStorage: AsyncDraftStorageLike | null = null,
  ) {
    this.storage = storage;
    this.asyncStorage = asyncStorage;
    this.accountUid = accountUid;
    this.resourceKey = resourceKey;
    this.disableLocalDraft = disableLocalDraft;
  }

  public setAccount(nextAccountUid: string): StoredDraft | null {
    this.accountUid = nextAccountUid;
    return this.loadLocal();
  }

  public setSensitivePolicy(disableLocal: boolean): void {
    this.disableLocalDraft = disableLocal;
    if (disableLocal) {
      this.clearLocal();
    }
  }

  public isSensitivePolicyEnabled(): boolean {
    return this.disableLocalDraft;
  }

  private parseValidDraft(raw: string | null): StoredDraft | null {
    if (!raw) return null;
    try {
      const parsed = JSON.parse(raw) as StoredDraft;
      if (parsed.accountUid !== this.accountUid || parsed.resourceKey !== this.resourceKey) {
        return null;
      }
      return parsed;
    } catch {
      return null;
    }
  }

  public saveLocal(content: string, nowMs = Date.now(), baseVersion?: number): DraftSaveOutcome {
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    if (this.disableLocalDraft) {
      this.clearLocal();
      return { saved: false, reason: "sensitive_policy_disabled" };
    }
    const payload: StoredDraft = {
      accountUid: this.accountUid,
      resourceKey: this.resourceKey,
      content,
      ...(baseVersion !== undefined ? { baseVersion } : {}),
      updatedAtMs: nowMs,
    };
    const serialized = JSON.stringify(payload);
    let syncSaved = false;
    try {
      this.storage.setItem(key, serialized);
      syncSaved = true;
    } catch {
      syncSaved = false;
    }
    if (this.asyncStorage) {
      void this.asyncStorage.setItem(key, serialized).catch(() => {});
      return { saved: true, reason: "saved_local" };
    }
    return syncSaved
      ? { saved: true, reason: "saved_local" }
      : { saved: false, reason: "storage_error" };
  }

  public async saveLocalAsync(
    content: string,
    nowMs = Date.now(),
    baseVersion?: number,
  ): Promise<DraftSaveOutcome> {
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    if (this.disableLocalDraft) {
      await this.clearLocalAsync();
      return { saved: false, reason: "sensitive_policy_disabled" };
    }
    const payload: StoredDraft = {
      accountUid: this.accountUid,
      resourceKey: this.resourceKey,
      content,
      ...(baseVersion !== undefined ? { baseVersion } : {}),
      updatedAtMs: nowMs,
    };
    const serialized = JSON.stringify(payload);
    let syncSaved = false;
    try {
      this.storage.setItem(key, serialized);
      syncSaved = true;
    } catch {
      syncSaved = false;
    }
    let asyncSaved = false;
    if (this.asyncStorage) {
      try {
        await this.asyncStorage.setItem(key, serialized);
        asyncSaved = true;
      } catch {
        asyncSaved = false;
      }
    }
    return syncSaved || asyncSaved
      ? { saved: true, reason: "saved_local" }
      : { saved: false, reason: "storage_error" };
  }

  public loadLocal(): StoredDraft | null {
    if (this.disableLocalDraft) {
      return null;
    }
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    let raw: string | null = null;
    try {
      raw = this.storage.getItem(key);
    } catch {
      return null;
    }
    return this.parseValidDraft(raw);
  }

  public async loadLocalAsync(): Promise<StoredDraft | null> {
    if (this.disableLocalDraft) {
      return null;
    }
    const syncDraft = this.loadLocal();
    if (!this.asyncStorage) {
      return syncDraft;
    }
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    try {
      const asyncRaw = await this.asyncStorage.getItem(key);
      const asyncDraft = this.parseValidDraft(asyncRaw);
      if (asyncDraft && syncDraft) {
        return asyncDraft.updatedAtMs >= syncDraft.updatedAtMs ? asyncDraft : syncDraft;
      }
      return asyncDraft ?? syncDraft;
    } catch {
      return syncDraft;
    }
  }

  public clearLocal(): void {
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    try {
      this.storage.removeItem(key);
    } catch {
      // ignore storage errors
    }
    if (this.asyncStorage) {
      void this.asyncStorage.removeItem(key).catch(() => {});
    }
  }

  public async clearLocalAsync(): Promise<void> {
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    try {
      this.storage.removeItem(key);
    } catch {
      // ignore storage errors
    }
    if (this.asyncStorage) {
      try {
        await this.asyncStorage.removeItem(key);
      } catch {
        // ignore async delete errors
      }
    }
  }

  /**
   * Attempt to submit content.
   * - Strictly blocks auto-submission while offline!
   * - If `checkVersionFn` is supplied and returns `false` on reconnect, blocks overwrite with
   *   `versionConflict: true` and preserves the local draft (PRD 12.1).
   */
  public async attemptSubmit(
    isOnline: boolean,
    content: string,
    submitFn: (payload: string) => Promise<void> | void,
    checkVersionFn?: (baseVersion: number | undefined) => Promise<boolean> | boolean,
  ): Promise<SubmitOutcome> {
    if (!isOnline) {
      await this.saveLocalAsync(content);
      return { submitted: false, blockedOffline: true };
    }
    if (checkVersionFn) {
      const existing = await this.loadLocalAsync();
      const versionOk = await checkVersionFn(existing?.baseVersion);
      if (!versionOk) {
        await this.saveLocalAsync(content, Date.now(), existing?.baseVersion);
        return { submitted: false, blockedOffline: false, versionConflict: true };
      }
    }
    await submitFn(content);
    await this.clearLocalAsync();
    return { submitted: true, blockedOffline: false };
  }
}
