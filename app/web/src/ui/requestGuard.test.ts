import { describe, expect, it } from "vitest";
import {
  IdempotentSubmitter,
  resolveListState,
  resolveVisibleTitle,
} from "./requestGuard";

describe("T032 unified view states & idempotent retry", () => {
  it("clears cached resource title on forbidden and not_found states", () => {
    expect(resolveVisibleTitle("ready", "Secret Project Alpha")).toBe("Secret Project Alpha");
    expect(resolveVisibleTitle("readonly", "Secret Project Alpha")).toBe("Secret Project Alpha");
    expect(resolveVisibleTitle("forbidden", "Secret Project Alpha")).toBeNull();
    expect(resolveVisibleTitle("not_found", "Secret Project Alpha")).toBeNull();
  });

  it("classifies list states accurately (loading, empty, no_match, offline, forbidden, error)", () => {
    expect(
      resolveListState({ loading: false, offline: true, totalCount: 0, filteredCount: 0, hasFilter: false }),
    ).toBe("offline");
    expect(
      resolveListState({ loading: true, offline: false, totalCount: 0, filteredCount: 0, hasFilter: false }),
    ).toBe("loading");
    expect(
      resolveListState({ loading: false, offline: false, totalCount: 0, filteredCount: 0, hasFilter: false }),
    ).toBe("empty");
    expect(
      resolveListState({ loading: false, offline: false, totalCount: 5, filteredCount: 0, hasFilter: true }),
    ).toBe("no_match");
    expect(
      resolveListState({
        loading: false,
        offline: false,
        forbidden: true,
        totalCount: 5,
        filteredCount: 5,
        hasFilter: false,
      }),
    ).toBe("forbidden");
  });

  it("blocks duplicate concurrent submits and reuses Idempotency-Key across failure retries", async () => {
    const submitter = new IdempotentSubmitter("test");
    const seenKeys: string[] = [];

    let releaseFirst!: () => void;
    const firstPromise = submitter.submit("payload-v1", async (key) => {
      seenKeys.push(key);
      await new Promise<void>((r) => {
        releaseFirst = r;
      });
      throw new Error("network down");
    });

    // Concurrent click while first is in-flight is skipped
    const dup = await submitter.submit("payload-v1", async (key) => {
      seenKeys.push(key);
      return "should-not-run";
    });
    expect(dup.skippedDuplicate).toBe(true);
    expect(seenKeys.length).toBe(1);

    releaseFirst();
    const res1 = await firstPromise;
    expect(res1.ok).toBe(false);

    // Retry same payload -> MUST reuse exact same Idempotency-Key
    const res2 = await submitter.submit("payload-v1", async (key) => {
      seenKeys.push(key);
      return "saved";
    });
    expect(res2.ok).toBe(true);
    expect(res2.data).toBe("saved");
    expect(seenKeys.length).toBe(2);
    expect(seenKeys[1]).toBe(seenKeys[0]);

    // Subsequent submit after success -> rotates to a new Idempotency-Key
    const res3 = await submitter.submit("payload-v2", async (key) => {
      seenKeys.push(key);
      return "saved-2";
    });
    expect(res3.ok).toBe(true);
    expect(seenKeys[2]).not.toBe(seenKeys[0]);
  });
});
