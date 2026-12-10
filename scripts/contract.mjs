#!/usr/bin/env node
// Regenerate the contract artifacts (src/platform/bindings.ts and the JSON Schema) from the Rust
// types in crates/pendulum-core. Commit the result; `npm test` fails while they are stale.
import { spawnSync } from "node:child_process";

const result = spawnSync("cargo", ["test", "-q", "-p", "pendulum-core", "--test", "artifacts"], {
  stdio: "inherit",
  env: { ...process.env, PENDULUM_UPDATE_CONTRACT: "1" },
  shell: process.platform === "win32",
});
process.exit(result.status ?? 1);
