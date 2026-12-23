/** Unchanged lines shown around a difference. */
const CONTEXT = 2;
/** Largest table (lines × lines) worth filling to match lines up; beyond it, one block replaces the other. */
const MAX_CELLS = 4_000_000;

/** A line of a comparison: in both texts, only in the user's, or only in the one on disk. */
export interface DiffLine {
  in: "both" | "mine" | "disk";
  /** Its 1-based number in the text it is from (the user's, when it is in both). */
  number: number;
  text: string;
  /** The part that differs from the line it stands against, when the rest is the same. */
  mark?: [from: number, to: number];
}

/** Runs of lines around each difference, in order. */
export type Diff = DiffLine[][];

const split = (text: string) => text.split(/\r\n?|\n/);

const WORD = /[\p{L}\p{N}_]/u;
/** Whether the first of these characters, or either of the next, is in the middle of a word. */
const within = (kept: string | undefined, ...next: (string | undefined)[]) =>
  WORD.test(kept ?? "") && next.some((c) => WORD.test(c ?? ""));

/** Where two versions of a line differ, or nothing when they have too little in common to say. */
function marks(a: string, b: string): { a: [number, number]; b: [number, number] } | null {
  if (a === b) return null;
  const shorter = Math.min(a.length, b.length);
  let start = 0;
  while (start < shorter && a[start] === b[start]) start++;
  let end = 0;
  while (end < shorter - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  // Whole words read better than parts of them.
  if (within(a[start - 1], a[start], b[start])) while (start > 0 && WORD.test(a[start - 1]!)) start--;
  if (within(a[a.length - end], a[a.length - end - 1], b[b.length - end - 1])) {
    while (end > 0 && WORD.test(a[a.length - end]!)) end--;
  }
  if (start + end < Math.max(a.length, b.length) * 0.3) return null;
  return { a: [start, a.length - end], b: [start, b.length - end] };
}

/** What has to be taken from `disk` and put in from `mine` to get from one to the other, line by line. */
function lines(mine: string[], disk: string[]): DiffLine[] {
  const shorter = Math.min(mine.length, disk.length);
  let start = 0;
  while (start < shorter && mine[start] === disk[start]) start++;
  let end = 0;
  while (end < shorter - start && mine[mine.length - 1 - end] === disk[disk.length - 1 - end]) end++;
  const both = (i: number): DiffLine => ({ in: "both", number: i + 1, text: mine[i]! });
  const [n, m] = [mine.length - end - start, disk.length - end - start];

  const result = mine.slice(0, start).map((_, i) => both(i));
  /** Lines only on disk, then those only in the user's text, since the last line in both. */
  let block: { mine: DiffLine[]; disk: DiffLine[] } = { mine: [], disk: [] };
  const flush = () => {
    block.mine.forEach((line, i) => {
      const other = block.disk[i];
      const mark = other && marks(line.text, other.text);
      if (mark) [line.mark, other.mark] = [mark.a, mark.b];
    });
    // One by one: there can be more lines than a call takes arguments.
    for (const line of block.disk) result.push(line);
    for (const line of block.mine) result.push(line);
    block = { mine: [], disk: [] };
  };
  const onlyMine = (i: number) => block.mine.push({ in: "mine", number: start + i + 1, text: mine[start + i]! });
  const onlyDisk = (j: number) => block.disk.push({ in: "disk", number: start + j + 1, text: disk[start + j]! });

  let [i, j] = [0, 0];
  if (n > 0 && m > 0 && (n + 1) * (m + 1) <= MAX_CELLS) {
    // common[i][j]: how many lines the texts from i and j on have in common, in order.
    const width = m + 1;
    const common = new Uint32Array((n + 1) * width);
    for (let a = n - 1; a >= 0; a--) {
      for (let b = m - 1; b >= 0; b--) {
        common[a * width + b] =
          mine[start + a] === disk[start + b]
            ? common[(a + 1) * width + b + 1]! + 1
            : Math.max(common[(a + 1) * width + b]!, common[a * width + b + 1]!);
      }
    }
    while (i < n && j < m) {
      if (mine[start + i] === disk[start + j]) {
        flush();
        result.push(both(start + i));
        i++;
        j++;
      } else if (common[(i + 1) * width + j]! >= common[i * width + j + 1]!) onlyMine(i++);
      else onlyDisk(j++);
    }
  }
  while (i < n) onlyMine(i++);
  while (j < m) onlyDisk(j++);
  flush();
  for (let i = mine.length - end; i < mine.length; i++) result.push(both(i));
  return result;
}

/** The parts where the user's text and the one on disk differ, with a little around each. */
export function compareTexts(mine: string, disk: string): Diff {
  const all = lines(split(mine), split(disk));
  const hunks: Diff = [];
  let next = 0; // the first line that isn't in a hunk yet
  all.forEach((line, at) => {
    if (line.in === "both") return;
    const from = Math.max(next, at - CONTEXT);
    if (from > next || hunks.length === 0) hunks.push([]);
    let to = Math.max(next, at + 1);
    while (to <= at + CONTEXT && all[to]?.in === "both") to++;
    for (let i = from; i < to; i++) hunks.at(-1)!.push(all[i]!);
    next = to;
  });
  return hunks;
}

/** One replacement in a text; `from` and `to` are places in the text before any of them. */
export interface TextChange {
  from: number;
  to: number;
  insert: string;
}

const isHalf = (text: string, at: number) => /[\uDC00-\uDFFF]/.test(text[at] ?? "");

/**
 * What to replace in `before` to get `after`, in order, leaving alone what both have. Lines end in
 * `\n` in both.
 */
export function changesBetween(before: string, after: string): TextChange[] {
  const changes: TextChange[] = [];
  // As if the last line ended in a line break too, so that every line is its text and a break.
  let at = 0;
  let removed = "";
  let added = "";
  const flush = () => {
    if (removed === "" && added === "") return;
    let start = 0;
    const shorter = Math.min(removed.length, added.length);
    while (start < shorter && removed[start] === added[start]) start++;
    if (isHalf(removed, start) || isHalf(added, start)) start--;
    let end = 0;
    while (end < shorter - start && removed[removed.length - 1 - end] === added[added.length - 1 - end]) end++;
    if (isHalf(removed, removed.length - end) || isHalf(added, added.length - end)) end--;
    let from = at + start;
    let to = at + removed.length - end;
    let insert = added.slice(start, added.length - end);
    if (to > before.length || from > before.length) {
      // Whole lines at the end: the line break before them goes or comes with them, not the one after.
      from--;
      to--;
      insert = insert === "" ? "" : `\n${insert.slice(0, -1)}`;
    }
    changes.push({ from, to, insert });
    at += removed.length;
    removed = added = "";
  };
  for (const line of lines(before.split("\n"), after.split("\n"))) {
    if (line.in === "both") {
      flush();
      at += line.text.length + 1;
    } else if (line.in === "mine") removed += `${line.text}\n`;
    else added += `${line.text}\n`;
  }
  flush();
  return changes;
}

/** Where `at` in a text is after `changes` to it. Within a replaced part it stays as far into it, if it can. */
export function placeAfter(changes: readonly TextChange[], at: number): number {
  let moved = 0;
  for (const { from, to, insert } of changes) {
    if (at <= from) break;
    if (at < to) return from + moved + Math.min(at - from, insert.length);
    moved += insert.length - (to - from);
  }
  return at + moved;
}

/** Where the last difference ends in `after`, compared to `before`. */
export function endOfChange(before: string, after: string): number {
  let end = 0;
  const shorter = Math.min(before.length, after.length);
  while (end < shorter && before[before.length - 1 - end] === after[after.length - 1 - end]) end++;
  return after.length - end;
}

/** A text on its own, in the shape of a comparison. */
export function wholeText(text: string): Diff {
  return [split(text).map((line, i): DiffLine => ({ in: "mine", number: i + 1, text: line }))];
}

/** The first `most` lines of a comparison, and how many that leaves out. */
export function firstLines(diff: Diff, most: number): { hunks: Diff; omitted: number } {
  const hunks: Diff = [];
  let left = most;
  let omitted = 0;
  for (const hunk of diff) {
    const shown = hunk.slice(0, left);
    if (shown.length > 0) hunks.push(shown);
    left -= shown.length;
    omitted += hunk.length - shown.length;
  }
  return { hunks, omitted };
}
