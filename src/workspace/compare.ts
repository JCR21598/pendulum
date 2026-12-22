/** Lines shown around a difference, and most lines shown of it. */
const CONTEXT = 2;
const MAX_LINES = 40;

export interface Excerpt {
  /** 1-based number of the first line shown. */
  firstLine: number;
  lines: string[];
  /** How many lines of the difference are left out at the end. */
  omitted: number;
}

/**
 * The part where two texts differ, as each has it: everything between the lines they start with in
 * common and those they end with in common, with a little context.
 */
export function compareTexts(a: string, b: string): [Excerpt, Excerpt] {
  const [left, right] = [a.split(/\r\n?|\n/), b.split(/\r\n?|\n/)];
  const shorter = Math.min(left.length, right.length);
  let start = 0;
  while (start < shorter && left[start] === right[start]) start++;
  let end = 0;
  while (end < shorter - start && left[left.length - 1 - end] === right[right.length - 1 - end]) end++;
  const from = Math.max(0, start - CONTEXT);
  const excerpt = (lines: string[]): Excerpt => {
    const to = Math.min(lines.length, lines.length - end + CONTEXT);
    const shown = lines.slice(from, Math.min(to, from + MAX_LINES));
    return { firstLine: from + 1, lines: shown, omitted: to - from - shown.length };
  };
  return [excerpt(left), excerpt(right)];
}
