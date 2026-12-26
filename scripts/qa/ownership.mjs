// Checks that keep `npm run qa:stop` to this checkout's own QA app and run folder: it signals a
// process only if it runs this checkout's QA binary, and deletes a folder only if this run made it.
import { spawnSync } from "node:child_process";
import { lstatSync, readFileSync, realpathSync, rmSync } from "node:fs";
import os from "node:os";
import { basename, dirname, isAbsolute, join } from "node:path";

export const RUN_PREFIX = "pendulum-qa-";
/** A file in each run folder holding the run's token, so cleanup can tell the folder is ours. */
export const RUN_MARKER = ".pendulum-qa-run";

/**
 * The command line (Unix) or executable path (Windows) of process `pid`, or null when there is no
 * such process or it can't be found out. `platform` and `run` are for tests.
 */
export function processCommand(pid, { platform = process.platform, run = spawnSync } = {}) {
  if (!Number.isInteger(pid) || pid <= 0) return null;
  const result =
    platform === "win32"
      ? run(
          "powershell.exe",
          ["-NoProfile", "-NonInteractive", "-Command", `(Get-Process -Id ${pid} -ErrorAction Stop).Path`],
          { encoding: "utf8" },
        )
      : run("ps", ["-p", String(pid), "-o", "command="], { encoding: "utf8" });
  if (result.error || result.status !== 0) return null;
  return result.stdout?.trim() || null;
}

/**
 * Whether `pid` runs `binary`, and so isn't some other process that reused the pid. Says no when it
 * can't tell.
 */
export function runsBinary(pid, binary, options = {}) {
  const platform = options.platform ?? process.platform;
  const command = processCommand(pid, { ...options, platform });
  if (!command) return false;
  if (platform === "win32") return command.toLowerCase() === binary.toLowerCase();
  return command === binary || command.startsWith(`${binary} `);
}

/**
 * Delete a run folder, but only one this script made for the run with `token`: a real folder (no
 * symlinks anywhere in its path) directly inside the system temp folder, holding the run's marker.
 * Returns whether it deleted it. `tmp` is for tests.
 */
export function removeRunDir(dir, token, { tmp = realpathSync(os.tmpdir()) } = {}) {
  if (typeof dir !== "string" || typeof token !== "string" || !token) return false;
  if (!isAbsolute(dir) || dirname(dir) !== tmp || !basename(dir).startsWith(RUN_PREFIX)) return false;
  try {
    if (!lstatSync(dir).isDirectory() || realpathSync(dir) !== dir) return false;
    const marker = join(dir, RUN_MARKER);
    if (!lstatSync(marker).isFile() || readFileSync(marker, "utf8") !== token) return false;
  } catch {
    return false;
  }
  // On Windows the web view's processes keep files in it open for a moment after the app has ended.
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  return true;
}
