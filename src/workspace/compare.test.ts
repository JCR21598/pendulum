import { describe, expect, it } from "vitest";
import { compareTexts } from "./compare";

const lines = (n: number, prefix = "line") => Array.from({ length: n }, (_, i) => `${prefix} ${i + 1}`);

describe("compareTexts", () => {
  it("shows only where the texts differ, with a little around it", () => {
    const text = lines(20);
    const mine = [...text.slice(0, 9), "mine", ...text.slice(10)].join("\n");
    const theirs = [...text.slice(0, 9), "theirs", "and more", ...text.slice(10)].join("\r\n");
    const [a, b] = compareTexts(mine, theirs);
    expect(a).toEqual({ firstLine: 8, lines: ["line 8", "line 9", "mine", "line 11", "line 12"], omitted: 0 });
    expect(b).toEqual({ firstLine: 8, lines: ["line 8", "line 9", "theirs", "and more", "line 11", "line 12"], omitted: 0 });
  });

  it("copes with empty texts, repeated lines and long differences", () => {
    expect(compareTexts("", "a")).toEqual([
      { firstLine: 1, lines: [""], omitted: 0 },
      { firstLine: 1, lines: ["a"], omitted: 0 },
    ]);
    expect(compareTexts("x\nx", "x\nx\nx")[1]).toEqual({ firstLine: 1, lines: ["x", "x", "x"], omitted: 0 });
    const [long] = compareTexts(lines(100, "mine").join("\n"), "theirs");
    expect(long.lines).toHaveLength(40);
    expect(long.omitted).toBe(60);
  });
});
