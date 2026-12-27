import { describe, expect, it } from "vitest";
import { ByteLru } from "./lru";

describe("ByteLru", () => {
  const filled = () => {
    const lru = new ByteLru<number>();
    [1, 2, 3, 4].forEach((key) => lru.touch(key, 10));
    return lru;
  };

  it("evicts the least recently used keys beyond the limit", () => {
    const lru = filled();
    lru.touch(1, 10);
    expect(lru.overflow(20)).toEqual([2, 3]);
    expect(lru.overflow(19)).toEqual([2, 3, 4]);
  });

  it("never evicts pinned keys", () => {
    const lru = filled();
    expect(lru.overflow(20, (key) => key === 1 || key === 2)).toEqual([3, 4]);
    expect(lru.overflow(1, () => true)).toEqual([]);
  });

  it("counts items at their latest size, and forgets deleted ones", () => {
    const lru = filled();
    lru.touch(2, 50);
    lru.delete(1);
    lru.delete(1);
    expect([lru.bytes, lru.bytesOf(2), lru.bytesOf(1)]).toEqual([70, 50, undefined]);
    expect(lru.overflow(70)).toEqual([]);
  });
});
