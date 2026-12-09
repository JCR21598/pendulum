import { describe, expect, it } from "vitest";
import { LruOrder } from "./lru";

describe("LruOrder", () => {
  it("evicts the least recently used keys beyond the limit", () => {
    const lru = new LruOrder<number>();
    [1, 2, 3, 4].forEach((k) => lru.touch(k));
    lru.touch(1);
    expect(lru.overflow(2)).toEqual([2, 3]);
  });

  it("never evicts pinned keys", () => {
    const lru = new LruOrder<number>();
    [1, 2, 3, 4].forEach((k) => lru.touch(k));
    expect(lru.overflow(2, (k) => k === 1 || k === 2)).toEqual([3, 4]);
    expect(lru.overflow(1, () => true)).toEqual([]);
  });

  it("returns nothing within the limit and forgets deleted keys", () => {
    const lru = new LruOrder<string>();
    lru.touch("a");
    lru.touch("b");
    lru.delete("a");
    expect(lru.size).toBe(1);
    expect(lru.overflow(1)).toEqual([]);
  });
});
