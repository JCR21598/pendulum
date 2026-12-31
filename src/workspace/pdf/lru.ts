/** Sizes and recency order of cached items: least recently used first. */
export class ByteLru<K> {
  readonly #sizes = new Map<K, number>();
  #bytes = 0;

  /** The size of all items together. */
  get bytes(): number {
    return this.#bytes;
  }

  bytesOf(key: K): number | undefined {
    return this.#sizes.get(key);
  }

  /** Note that an item was used, and how large it is now. */
  touch(key: K, bytes: number) {
    this.delete(key);
    this.#sizes.set(key, bytes);
    this.#bytes += bytes;
  }

  delete(key: K) {
    this.#bytes -= this.#sizes.get(key) ?? 0;
    this.#sizes.delete(key);
  }

  /**
   * Keys to evict so at most `max` bytes remain, least recently used first, skipping pinned keys.
   * Pinned items may leave the cache over `max`; they are never returned.
   */
  overflow(max: number, pinned: (key: K) => boolean = () => false): K[] {
    let excess = this.#bytes - max;
    const evict: K[] = [];
    for (const [key, bytes] of this.#sizes) {
      if (excess <= 0) break;
      if (pinned(key)) continue;
      evict.push(key);
      excess -= bytes;
    }
    return evict;
  }
}
