#!/usr/bin/env node
// Run the real TeX correctness suite and fail unless every case really ran: `npm run test:tex:required`.
//
// `cargo test` also succeeds when a test is ignored, filtered out, deleted or returns early, so its
// exit code alone can't show that the intended cases ran. The suite prints `VERIFIED <project>/<main>`
// after checking each document; this compares those lines with the fixtures' `expected.json` files.
import { spawn } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const SUITE = ["test", "-p", "fake-latexmk", "--test", "real_tex", "--locked", "--", "--nocapture"];

/** Every document the suite must verify, as `<project>/<main file>`. Security projects have their own suite. */
export function expectedCases(projects = join(ROOT, "fixtures", "test-projects")) {
  return readdirSync(projects, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => JSON.parse(readFileSync(join(projects, entry.name, "expected.json"), "utf8")))
    .filter((project) => project.category !== "security")
    .flatMap((project) => project.mains.map((main) => `${project.name}/${main}`))
    .sort();
}

/** Why a run that exited 0 still doesn't count as a pass; empty when every case ran. */
export function problems(output, cases) {
  const verified = new Set([...output.matchAll(/VERIFIED (.+?)\r?$/gm)].map((match) => match[1]));
  const found = cases.filter((name) => !verified.has(name)).map((name) => `${name} was not verified`);
  if (cases.length === 0) found.push("no test projects were found");
  const summary = output.match(/test result: ok\. \d+ passed; 0 failed; (\d+) ignored; \d+ measured; (\d+) filtered out/);
  if (!summary) found.push("the suite printed no passing summary");
  else if (summary[1] !== "0" || summary[2] !== "0") {
    found.push(`${summary[1]} tests were ignored and ${summary[2]} filtered out`);
  }
  return found;
}

/** Run the suite, passing its output through, and return the exit code. The options are for tests. */
export async function verify({ command = "cargo", args = SUITE, cases = expectedCases(), write = (text) => process.stdout.write(text) } = {}) {
  const log = (line) => write(`${line}\n`);
  const child = spawn(command, args, {
    cwd: ROOT,
    stdio: ["ignore", "pipe", "inherit"],
    env: { ...process.env, PENDULUM_REQUIRE_TEX: "1" },
  });
  let output = "";
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    output += chunk;
    write(chunk);
  });
  const code = await new Promise((done) => {
    child.on("error", (error) => {
      log(`${command} could not be started: ${error.message}`);
      done(1);
    });
    child.on("close", (status) => done(status ?? 1)); // null when a signal ended it
  });
  const found = code === 0 ? problems(output, cases) : [`the suite exited with ${code}`];
  if (found.length === 0) {
    log(`TEX OK: all ${cases.length} documents were verified with real TeX.`);
    return 0;
  }
  const prefix = process.env.GITHUB_ACTIONS === "true" ? "::error title=Real TeX correctness::" : "TEX FAILED: ";
  for (const problem of found) log(`${prefix}${problem}`);
  return code || 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = await verify();
}
