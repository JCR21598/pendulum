import { expect, it } from "vitest";
import type { Diagnostic } from "../platform";
import { sampleBuild } from "../test/fakePlatform";
import { problemsOf } from "./problems";

const found = (severity: Diagnostic["severity"], message: string, file: string | null = null, line: number | null = null): Diagnostic => ({
  severity,
  message,
  file,
  line,
});

it("puts errors first and lists what repeats once, with every place", () => {
  const diagnostics = [
    found("warning", "Citation `nope' on page 1 undefined on input line 6.", "main.tex", 6),
    found("warning", "Reference `x' on page 1 undefined on input line 7.", "main.tex", 7),
    found("warning", "Citation `nope' on page 12 undefined on input line 40.", "chapters/one.tex", 40),
    found("warning", "Citation `nope' on page 13 undefined on input line 40.", "chapters/one.tex", 40),
    found("error", "Undefined control sequence.", "main.tex", 9),
  ];
  expect(problemsOf(sampleBuild({ outcome: "failed", diagnostics }))).toEqual([
    { severity: "error", message: "Undefined control sequence.", places: [{ file: "main.tex", line: 9 }] },
    {
      severity: "warning",
      message: "Citation `nope' undefined.",
      places: [
        { file: "main.tex", line: 6 },
        { file: "chapters/one.tex", line: 40 },
      ],
    },
    { severity: "warning", message: "Reference `x' undefined.", places: [{ file: "main.tex", line: 7 }] },
  ]);
});

it("keeps what a message says about its line when that is all there is", () => {
  const diagnostics = [found("warning", "Empty `x' on input line 6."), found("warning", "Empty `x' on input line 9.", "a.tex")];
  expect(problemsOf(sampleBuild({ diagnostics })).map((p) => p.message)).toEqual(diagnostics.map((d) => d.message));
});

it("begins with why the build failed when no error says so", () => {
  const report = sampleBuild({ outcome: "timedOut", message: "It took longer than 5 minutes.", diagnostics: [found("warning", "x")] });
  expect(problemsOf(report)[0]).toEqual({ severity: "error", message: "It took longer than 5 minutes.", places: [] });
});
