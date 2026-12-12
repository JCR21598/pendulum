import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

function check(context, failure = "", args = []) {
  const directory = mkdtempSync(join(tmpdir(), "pendulum-check-"));
  context.after(() => rmSync(directory, { recursive: true, force: true }));
  const npm = join(directory, "npm.mjs");
  writeFileSync(npm, `
    console.log("verbose output");
    if (process.argv.at(-1) === process.env.FAIL_STEP) {
      console.error("diagnostic");
      process.exit(7);
    }
  `);
  return spawnSync(process.execPath, [fileURLToPath(new URL("check.mjs", import.meta.url)), ...args], {
    encoding: "utf8",
    env: { ...process.env, npm_execpath: npm, npm_lifecycle_event: "check", FAIL_STEP: failure },
  });
}

test("reports each successful check without tool output", (context) => {
  const result = check(context);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  assert.deepEqual(result.stdout.trim().split(/\r?\n/), [
    "PASS lint:eslint", "PASS lint:types", "PASS lint:fmt", "PASS lint:clippy",
    "PASS test:web", "PASS test:scripts", "PASS test:core",
  ]);
});

test("stops at a failed step and shows its output and exit code", (context) => {
  const result = check(context, "lint:types", ["test"]);
  assert.equal(result.status, 7);
  assert.equal(result.stdout.trim(), "PASS lint:eslint");
  assert.match(result.stderr, /FAIL lint:types/);
  assert.match(result.stderr, /verbose output/);
  assert.match(result.stderr, /diagnostic/);
});
