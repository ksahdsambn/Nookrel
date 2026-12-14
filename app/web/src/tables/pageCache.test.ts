import { describe, expect, it } from "vitest";
import { BoundedPageCache } from "./pageCache";

describe("BoundedPageCache (T065 bounded LRU page cache)", () => {
  it("evicts oldest pages when inserting 25 pages into a 10-page cache and keeps size <= 10", () => {
    const cache = new BoundedPageCache<{ id: number }>(10);
    expect(cache.maxPages).toBe(10);
    expect(cache.size).toBe(0);

    for (let page = 0; page < 25; page += 1) {
      cache.set(page, [{ id: page }]);
      expect(cache.size).toBeLessThanOrEqual(10);
    }

    expect(cache.size).toBe(10);
    // Pages 0..14 must have been evicted; pages 15..24 must remain
    for (let page = 0; page < 15; page += 1) {
      expect(cache.has(page)).toBe(false);
      expect(cache.get(page)).toBeUndefined();
    }
    for (let page = 15; page < 25; page += 1) {
      expect(cache.has(page)).toBe(true);
      expect(cache.get(page)).toEqual([{ id: page }]);
    }
  });

  it("promotes accessed pages via LRU touch semantics on get()", () => {
    const cache = new BoundedPageCache<string>(10);
    for (let page = 0; page < 10; page += 1) {
      cache.set(page, [`p${page}`]);
    }

    // Touch pages 0 and 2 so they become most-recently-used
    expect(cache.get(0)).toEqual(["p0"]);
    expect(cache.get(2)).toEqual(["p2"]);

    // Insert 2 new pages -> pages 1 and 3 (oldest untouched) must be evicted first
    cache.set(10, ["p10"]);
    cache.set(11, ["p11"]);

    expect(cache.size).toBe(10);
    expect(cache.has(1)).toBe(false);
    expect(cache.has(3)).toBe(false);
    expect(cache.has(0)).toBe(true);
    expect(cache.has(2)).toBe(true);
    expect(cache.has(10)).toBe(true);
    expect(cache.has(11)).toBe(true);
  });

  it("refreshes recency on overwrite without growing size and supports clear()", () => {
    const cache = new BoundedPageCache<number>(3);
    cache.set(0, [0]);
    cache.set(1, [1]);
    cache.set(2, [2]);

    // Overwrite page 0 -> promotes 0 to MRU, so 1 becomes LRU
    cache.set(0, [100]);
    expect(cache.size).toBe(3);

    cache.set(3, [3]);
    expect(cache.size).toBe(3);
    expect(cache.has(1)).toBe(false);
    expect(cache.get(0)).toEqual([100]);
    expect(cache.keys()).toEqual([2, 3, 0]);

    cache.clear();
    expect(cache.size).toBe(0);
    expect(cache.keys()).toEqual([]);

    const minCache = new BoundedPageCache<number>(0);
    expect(minCache.maxPages).toBe(1);
    minCache.set(0, [1]);
    minCache.set(1, [2]);
    expect(minCache.size).toBe(1);
    expect(minCache.has(0)).toBe(false);
    expect(minCache.has(1)).toBe(true);
  });
});
