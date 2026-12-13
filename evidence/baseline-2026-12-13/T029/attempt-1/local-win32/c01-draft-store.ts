export interface DraftStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface StoredDraft {
  accountUid: string;
  resourceKey: string;
  content: string;
  updatedAtMs: number;
}

export interface DraftSaveOutcome {
  saved: boolean;
  reason: "saved_local" | "sensitive_policy_disabled";
}

export interface SubmitOutcome {
  submitted: boolean;
  blockedOffline: boolean;
}

const KEY_PREFIX = "nookrel:draft:v1:";

export function draftStorageKey(accountUid: string, resourceKey: string): string {
  return `${KEY_PREFIX}${encodeURIComponent(accountUid)}:${encodeURIComponent(resourceKey)}`;
}

/**
 * Account-isolated local draft store with offline submit blocking and
 * sensitive-policy local persistence disablement (T029).
 */
export class DraftController {
  private readonly storage: DraftStorageLike;
  private accountUid: string;
  private readonly resourceKey: string;
  private disableLocalDraft: boolean;

  constructor(
    storage: DraftStorageLike,
    accountUid: string,
    resourceKey: string,
    disableLocalDraft = false,
  ) {
    this.storage = storage;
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

  public saveLocal(content: string, nowMs = Date.now()): DraftSaveOutcome {
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    if (this.disableLocalDraft) {
      this.storage.removeItem(key);
      return { saved: false, reason: "sensitive_policy_disabled" };
    }
    const payload: StoredDraft = {
      accountUid: this.accountUid,
      resourceKey: this.resourceKey,
      content,
      updatedAtMs: nowMs,
    };
    this.storage.setItem(key, JSON.stringify(payload));
    return { saved: true, reason: "saved_local" };
  }

  public loadLocal(): StoredDraft | null {
    if (this.disableLocalDraft) {
      return null;
    }
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    const raw = this.storage.getItem(key);
    if (!raw) {
      return null;
    }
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

  public clearLocal(): void {
    const key = draftStorageKey(this.accountUid, this.resourceKey);
    this.storage.removeItem(key);
  }

  /**
   * Attempt to submit content. Strictly blocks auto-submission while offline!
   */
  public async attemptSubmit(
    isOnline: boolean,
    content: string,
    submitFn: (payload: string) => Promise<void> | void,
  ): Promise<SubmitOutcome> {
    if (!isOnline) {
      this.saveLocal(content);
      return { submitted: false, blockedOffline: true };
    }
    await submitFn(content);
    this.clearLocal();
    return { submitted: true, blockedOffline: false };
  }
}
