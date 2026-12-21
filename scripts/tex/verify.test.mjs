import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { expectedCases, verify } from "./verify.mjs";

const CASES = ["small/main.tex", "special-names/main file.tex"];
const PASSED = "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s";

/** Run `verify` against a stand-in suite that prints `lines` and exits with `code`. */
async function run(lines, code = 0) {
  const script = `console.log(${JSON.stringify(lines.join("\n"))}); process.exitCode = ${code};`;
  const logged = [];
  const exit = await verify({
    command: process.execPath,
    args: ["-e", script],
    cases: CASES,
    write: (text) => logged.push(text),
  });
  return { exit, text: logged.join("") };
}

describe("real TeX verification", () => {
  it("passes when every case was verified, even on a line libtest started", async () => {
    const { exit, text } = await run([`test project_small ... VERIFIED ${CASES[0]}`, `VERIFIED ${CASES[1]}`, PASSED]);
    assert.equal(exit, 0, text);
  });

  it("keeps the suite's failing exit code", async () => {
    const { exit } = await run([...CASES.map((name) => `VERIFIED ${name}`), "test result: FAILED. 1 passed; 1 failed"], 101);
    assert.equal(exit, 101);
  });

  it("fails when a case was skipped although the suite passed", async () => {
    const { exit, text } = await run([`VERIFIED ${CASES[0]}`, PASSED]);
    assert.equal(exit, 1);
    assert.match(text, /special-names\/main file\.tex was not verified/);
  });

  it("fails when tests were ignored or filtered out", async () => {
    const verified = CASES.map((name) => `VERIFIED ${name}`);
    for (const summary of [PASSED.replace("0 ignored", "1 ignored"), PASSED.replace("0 filtered", "1 filtered")]) {
      const { exit, text } = await run([...verified, summary]);
      assert.equal(exit, 1);
      assert.match(text, /tests were ignored and/);
    }
  });

  it("fails when the suite can't be started", async () => {
    assert.equal(await verify({ command: "pendulum-no-such-command", args: [], cases: CASES, write: () => {} }), 1);
  });

  it("asks the suite to fail instead of skipping when TeX is missing", async () => {
    const script = "process.exitCode = process.env.PENDULUM_REQUIRE_TEX === '1' ? 42 : 0;";
    assert.equal(await verify({ command: process.execPath, args: ["-e", script], cases: CASES, write: () => {} }), 42);
  });

  it("expects both bibliography variants and leaves security projects to their own suite", () => {
    const cases = expectedCases();
    for (const name of ["small/main.tex", "paper/main-biber.tex", "thesis/main-bibtex.tex", "thesis/main-biber.tex"]) {
      assert.ok(cases.includes(name), name);
    }
    assert.ok(!cases.some((name) => name.startsWith("shell-escape/")));
  });
});
