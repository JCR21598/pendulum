import { spawnSync } from "node:child_process";
import { closeSync, mkdtempSync, openSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const lint = ["lint:eslint", "lint:types", "lint:fmt", "lint:clippy"];
const tests = ["test:web", "test:scripts", "test:core"];
const group = process.env.npm_lifecycle_event;
const steps = group === "lint" ? lint : group === "test" ? tests : [...lint, ...tests];
const directory = group === "check" ? mkdtempSync(join(tmpdir(), "pendulum-check-")) : null;

try {
  for (const step of steps) {
    const log = directory && join(directory, "output.log");
    const output = log && openSync(log, "w");
    const result = spawnSync(process.execPath, [process.env.npm_execpath, "run", step], {
      stdio: log ? ["ignore", output, output] : "inherit",
    });
    if (log) closeSync(output);
    if (result.status !== 0) {
      console.error(`FAIL ${step}`);
      if (log) process.stderr.write(readFileSync(log));
      if (result.error) console.error(result.error.message);
      process.exitCode = result.status ?? 1;
      break;
    }
    if (log) console.log(`PASS ${step}`);
  }
} finally {
  if (directory) rmSync(directory, { recursive: true, force: true });
}
