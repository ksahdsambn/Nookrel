import { describe, expect, it } from "vitest";
import {
  DraftController,
  draftStorageKey,
  hasDraftVersionConflict,
  type AsyncDraftStorageLike,
  type DraftStorageLike,
} from "./draftStore";

function createMemoryStorage(): DraftStorageLike & { dump: () => Record<string, string> } {
  const map = new Map<string, string>();
  return {
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => {
      map.set(k, v);
    },
    removeItem: (k) => {
      map.delete(k);
    },
    dump: () => Object.fromEntries(map.entries()),
  };
}

function createAsyncMemoryStorage(): AsyncDraftStorageLike & { dump: () => Record<string, string> } {
  const map = new Map<string, string>();
  return {
    getItem: async (k) => map.get(k) ?? null,
    setItem: async (k, v) => {
      map.set(k, v);
    },
    removeItem: async (k) => {
      map.delete(k);
    },
    dump: () => Object.fromEntries(map.entries()),
  };
}

describe("DraftController (T029 / P0-6)", () => {
  it("blocks auto-submit while offline, isolates drafts across accounts, and recovers on switch-back", async () => {
    const storage = createMemoryStorage();
    const ctrl = new DraftController(storage, "usr-alice", "synth_doc:1", false);

    // Offline typing & attempted auto-submit: blocked!
    let submitCalls = 0;
    const offlineRes = await ctrl.attemptSubmit(false, "Alice offline draft", () => {
      submitCalls += 1;
    });
    expect(offlineRes).toEqual({ submitted: false, blockedOffline: true });
    expect(submitCalls).toBe(0);
    expect(ctrl.loadLocal()?.content).toBe("Alice offline draft");

    // Switch to Account B (Bob): MUST NOT read Alice's draft!
    const bobDraft = ctrl.setAccount("usr-bob");
    expect(bobDraft).toBeNull();

    // Switch back to Account A (Alice): recovers exact draft!
    const aliceRecovered = ctrl.setAccount("usr-alice");
    expect(aliceRecovered?.content).toBe("Alice offline draft");

    // Back online: submit succeeds and clears local draft
    const onlineRes = await ctrl.attemptSubmit(true, aliceRecovered?.content ?? "", () => {
      submitCalls += 1;
    });
    expect(onlineRes).toEqual({ submitted: true, blockedOffline: false });
    expect(submitCalls).toBe(1);
    expect(ctrl.loadLocal()).toBeNull();
  });

  it("disables local storage persistence and purges existing draft when sensitive policy is active", () => {
    const storage = createMemoryStorage();
    const ctrl = new DraftController(storage, "usr-alice", "synth_doc:secret", false);

    expect(ctrl.saveLocal("temporary text", 1000).saved).toBe(true);
    expect(storage.getItem(draftStorageKey("usr-alice", "synth_doc:secret"))).not.toBeNull();

    // Enable sensitive policy -> purges existing local draft and blocks further local writes!
    ctrl.setSensitivePolicy(true);
    expect(storage.getItem(draftStorageKey("usr-alice", "synth_doc:secret"))).toBeNull();
    expect(ctrl.saveLocal("sensitive text", 2000)).toEqual({
      saved: false,
      reason: "sensitive_policy_disabled",
    });
    expect(storage.dump()).toEqual({});
  });

  it("blocks submit on post-reconnect version conflict and handles storage QuotaExceededError safely", async () => {
    const storage = createMemoryStorage();
    const ctrl = new DraftController(storage, "usr-alice", "synth_doc:ver", false);
    expect(ctrl.saveLocal("draft v1", 1000, 1).saved).toBe(true);
    expect(hasDraftVersionConflict(ctrl.loadLocal(), 1)).toBe(false);
    expect(hasDraftVersionConflict(ctrl.loadLocal(), 2)).toBe(true);

    let submits = 0;
    const conflictRes = await ctrl.attemptSubmit(
      true,
      "draft v1 edited",
      () => {
        submits += 1;
      },
      (baseVersion) => baseVersion === 2, // server moved to v2 -> conflict!
    );
    expect(conflictRes).toEqual({
      submitted: false,
      blockedOffline: false,
      versionConflict: true,
    });
    expect(submits).toBe(0);
    expect(ctrl.loadLocal()?.content).toBe("draft v1 edited");

    const throwingStorage: DraftStorageLike = {
      getItem: () => {
        throw new Error("QuotaExceededError");
      },
      setItem: () => {
        throw new Error("QuotaExceededError");
      },
      removeItem: () => {
        throw new Error("QuotaExceededError");
      },
    };
    const safeCtrl = new DraftController(throwingStorage, "usr-alice", "synth_doc:q", false);
    expect(safeCtrl.saveLocal("x")).toEqual({ saved: false, reason: "storage_error" });
    expect(safeCtrl.loadLocal()).toBeNull();
  });

  it("persists large drafts via async IndexedDB backend even when sync localStorage hits QuotaExceededError and purges both on sensitive policy", async () => {
    const quotaSync: DraftStorageLike = {
      getItem: () => null,
      setItem: () => {
        throw new Error("QuotaExceededError");
      },
      removeItem: () => {},
    };
    const idbLike = createAsyncMemoryStorage();
    const ctrl = new DraftController(quotaSync, "usr-alice", "doc:large-1", false, idbLike);

    const out = await ctrl.saveLocalAsync('{"title":"Big Doc","blocks":[]}', 5000, 3);
    expect(out).toEqual({ saved: true, reason: "saved_local" });

    const loaded = await ctrl.loadLocalAsync();
    expect(loaded?.content).toBe('{"title":"Big Doc","blocks":[]}');
    expect(loaded?.baseVersion).toBe(3);
    expect(hasDraftVersionConflict(loaded, 3)).toBe(false);
    expect(hasDraftVersionConflict(loaded, 4)).toBe(true);

    ctrl.setSensitivePolicy(true);
    await ctrl.clearLocalAsync();
    expect(idbLike.dump()).toEqual({});
    expect(await ctrl.loadLocalAsync()).toBeNull();
  });
});
