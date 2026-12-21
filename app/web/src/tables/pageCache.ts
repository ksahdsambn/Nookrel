/**
 * Bounded LRU page cache ensuring memory stays strictly O(maxPages * pageSize)
 * regardless of total table size.
 */
export class BoundedPageCache<T> {
  readonly maxPages: number;
  private readonly pages = new Map<number, T[]>();

  constructor(maxPages = 10) {
    this.maxPages = Math.max(1, Math.floor(maxPages));
  }

  get(pageIndex: number): T[] | undefined {
    const hit = this.pages.get(pageIndex);
    if (hit !== undefined) {
      this.pages.delete(pageIndex);
      this.pages.set(pageIndex, hit);
    }
    return hit;
  }

  has(pageIndex: number): boolean {
    return this.pages.has(pageIndex);
  }

  set(pageIndex: number, items: T[]): void {
    if (this.pages.has(pageIndex)) {
      this.pages.delete(pageIndex);
    } else if (this.pages.size >= this.maxPages) {
      const oldestKey = this.pages.keys().next().value;
      if (oldestKey !== undefined) {
        this.pages.delete(oldestKey);
      }
    }
    this.pages.set(pageIndex, items);
  }

  keys(): number[] {
    return [...this.pages.keys()];
  }

  clear(): void {
    this.pages.clear();
  }

  get size(): number {
    return this.pages.size;
  }
}
