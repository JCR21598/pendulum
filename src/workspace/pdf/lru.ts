/** Recency order for cached items: least recently used first. */
export class LruOrder<K> {
  #order = new Map<K, true>();

  get size(): number {
    return this.#order.size;
  }

  touch(key: K) {
    this.#order.delete(key);
    this.#order.set(key, true);
  }

  delete(key: K) {
    this.#order.delete(key);
  }

  /**
   * Keys to evict so at most `max` remain, least recently used first, skipping pinned keys.
   * Pinned keys may leave the cache over `max`; they are never returned.
   */
  overflow(max: number, pinned: (key: K) => boolean = () => false): K[] {
    let excess = this.#order.size - max;
    const evict: K[] = [];
    for (const key of this.#order.keys()) {
      if (excess <= 0) break;
      if (pinned(key)) continue;
      evict.push(key);
      excess--;
    }
    return evict;
  }
}
