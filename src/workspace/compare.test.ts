import { describe, expect, it } from "vitest";
import { changesBetween, compareTexts, type Diff, endOfChange, firstLines, wholeText, placeAfter, type TextChange } from "./compare";

const lines = (n: number, prefix = "line") => Array.from({ length: n }, (_, i) => `${prefix} ${i + 1}`);
const SIGN = { both: " ", mine: "+", disk: "-" };
const show = (diff: Diff) => diff.map((hunk) => hunk.map((l) => `${SIGN[l.in]}${l.number} ${l.text}`));

describe("compareTexts", () => {
  it("shows only where the texts differ, with a little around it", () => {
    const text = lines(20);
    const mine = [...text.slice(0, 9), "mine", ...text.slice(10)].join("\n");
    const disk = [...text.slice(0, 9), "theirs", "and more", ...text.slice(10)].join("\r\n");
    expect(show(compareTexts(mine, disk))).toEqual([
      [" 8 line 8", " 9 line 9", "-10 theirs", "-11 and more", "+10 mine", " 11 line 11", " 12 line 12"],
    ]);
  });

  it("matches lines up between differences, and joins those that are close", () => {
    const disk = lines(30);
    const mine = [...disk];
    mine.splice(20, 1); // line 21 taken out
    mine.splice(5, 0, "new"); // before line 6
    mine.splice(3, 1, "changed"); // line 4
    expect(show(compareTexts(mine.join("\n"), disk.join("\n")))).toEqual([
      [" 2 line 2", " 3 line 3", "-4 line 4", "+4 changed", " 5 line 5", "+6 new", " 7 line 6", " 8 line 7"],
      [" 20 line 19", " 21 line 20", "-21 line 21", " 22 line 22", " 23 line 23"],
    ]);
  });

  it("marks the words that differ within a line", () => {
    const hunks = compareTexts("The method works very well here.", "The method works badly here.");
    const [disk, mine] = hunks[0]!;
    expect(disk!.text.slice(...disk!.mark!)).toBe("badly");
    expect(mine!.text.slice(...mine!.mark!)).toBe("very well");
    // Nothing to point at when they are different lines altogether.
    expect(compareTexts("abc", "xyz")[0]![0]!.mark).toBeUndefined();
  });

  it("marks whole words, and none that are the same", () => {
    const marked = (mine: string, disk: string) =>
      compareTexts(mine, disk)[0]!.map((line) => (line.mark ? line.text.slice(...line.mark) : null));
    expect(marked("hello foo", "hello foo bar")).toEqual([" bar", ""]);
    expect(marked("a longer time", "a long time")).toEqual(["long", "longer"]);
    expect(marked("déjà vue ici", "déjà vu ici")).toEqual(["vu", "vue"]);
    // Too long to line up: the same line can stand on both sides, with nothing marked in it.
    const long = (end: string) => [`first ${end}`, ...lines(3000, "the same"), `last ${end}`].join("\n");
    const both = compareTexts(long("a"), long("b")).flat().filter((line) => line.text === "the same 7");
    expect(both.map((line) => line.mark)).toEqual([undefined, undefined]);
  });

  it("copes with empty and equal texts, and repeated lines", () => {
    expect(show(compareTexts("", "a"))).toEqual([["-1 a", "+1 "]]);
    expect(compareTexts("a\nb", "a\nb")).toEqual([]);
    expect(show(compareTexts("x\nx\nx", "x\nx"))).toEqual([[" 1 x", " 2 x", "+3 x"]]);
  });

  it("stays quick when everything differs in two long texts", () => {
    const started = performance.now();
    const diff = compareTexts(lines(200_000, "mine").join("\n"), lines(200_000, "disk").join("\n"));
    expect(diff.flat()).toHaveLength(400_000);
    expect(performance.now() - started).toBeLessThan(2000);
  });
});

describe("changesBetween", () => {
  const apply = (before: string, changes: readonly TextChange[]) => {
    let out = "";
    let at = 0;
    for (const { from, to, insert } of changes) {
      expect(from).toBeGreaterThanOrEqual(at);
      out += before.slice(at, from) + insert;
      at = to;
    }
    expect(at).toBeLessThanOrEqual(before.length);
    return out + before.slice(at);
  };

  it("replaces only what differs", () => {
    const before = "one\ntwo\nthree\nfour";
    expect(changesBetween(before, before)).toEqual([]);
    expect(changesBetween(before, "zero\none\ntwo\nthree!\nfour")).toEqual([
      { from: 0, to: 0, insert: "zero\n" },
      { from: 13, to: 13, insert: "!" },
    ]);
    expect(changesBetween(before, "one\nfour")).toEqual([{ from: 4, to: 14, insert: "" }]);
  });

  it("leads from one text to the other, whatever lines come or go", () => {
    const lines = ["a", "b", "", "a longer line", "a longer lane", "😀", "😁 x"];
    let seed = 7;
    const random = (n: number) => (seed = (seed * 48271) % 2147483647) % n;
    const text = () => Array.from({ length: random(6) }, () => lines[random(lines.length)]).join("\n");
    for (let i = 0; i < 3000; i++) {
      const [before, after] = [text(), text()];
      const changes = changesBetween(before, after);
      expect(apply(before, changes), JSON.stringify([before, after])).toBe(after);
      for (const { insert } of changes) expect(insert, "no half characters").not.toMatch(/\p{Cs}/u);
    }
  });

  it("says where a place in the text went", () => {
    const changes = changesBetween("one\ntwo\nthree", "zero\none\nTWO!\nthree");
    const at = (place: number) => placeAfter(changes, place);
    expect([0, 1, 5, 9].map(at)).toEqual([0, 6, 10, 15]);
    expect(placeAfter([{ from: 2, to: 9, insert: "ab" }], 8), "the part it was in is shorter now").toBe(4);
  });
});

describe("endOfChange", () => {
  it("is where the last thing typed ends", () => {
    expect(endOfChange("one two", "one and a half two")).toBe("one and a half".length);
    expect(endOfChange("one", "one two")).toBe(7);
    expect(endOfChange("one two", "one")).toBe(3);
    expect(endOfChange("same", "same")).toBe(0);
    expect(endOfChange("", "new")).toBe(3);
  });
});

describe("wholeText", () => {
  it("is every line of a text", () => {
    expect(show(wholeText("a\nb"))).toEqual([["+1 a", "+2 b"]]);
  });
});

describe("firstLines", () => {
  it("cuts a comparison off, and says how much is left", () => {
    const diff = [...wholeText("a\nb"), ...wholeText("c\nd\ne")];
    const { hunks, omitted } = firstLines(diff, 3);
    expect(show(hunks)).toEqual([["+1 a", "+2 b"], ["+1 c"]]);
    expect(omitted).toBe(2);
    expect(firstLines(diff, 2).hunks).toHaveLength(1);
    expect(firstLines(diff, 9)).toEqual({ hunks: diff, omitted: 0 });
  });
});
