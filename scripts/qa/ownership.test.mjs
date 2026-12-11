// `qa:stop` must only stop this checkout's QA app and delete its own run folder. These checks need
// no app or display, so they run with `npm test`.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { RUN_MARKER, processCommand, removeRunDir, runsBinary } from "./ownership.mjs";
import { stop } from "./qa.mjs";

const scratch = realpathSync(mkdtempSync(join(os.tmpdir(), "pendulum-ownership-test-")));
after(() => rmSync(scratch, { recursive: true, force: true }));

/** A fake system temp folder holding a run folder `name` with a marker for `token`. */
function runFolder(name, token = "t0ken") {
  const tmp = mkdtempSync(join(scratch, "tmp-"));
  const dir = join(tmp, name);
  mkdirSync(dir);
  writeFileSync(join(dir, RUN_MARKER), token);
  writeFileSync(join(dir, "app.log"), "log");
  return { tmp, dir };
}

/** A folder outside the temp folder that cleanup must never delete. */
function sentinel(token = "t0ken") {
  const dir = mkdtempSync(join(scratch, "sentinel-"));
  writeFileSync(join(dir, RUN_MARKER), token);
  return dir;
}

describe("removeRunDir", () => {
  it("deletes this run's folder", () => {
    const { tmp, dir } = runFolder("pendulum-qa-abc");
    assert.equal(removeRunDir(dir, "t0ken", { tmp }), true);
    assert.equal(existsSync(dir), false);
  });

  it("keeps a folder made for another run, or without a marker", () => {
    const { tmp, dir } = runFolder("pendulum-qa-abc");
    assert.equal(removeRunDir(dir, "other", { tmp }), false);
    rmSync(join(dir, RUN_MARKER));
    assert.equal(removeRunDir(dir, "t0ken", { tmp }), false);
    assert.equal(existsSync(dir), true);
  });

  it("keeps folders outside the temp folder or not directly in it", () => {
    const { tmp } = runFolder("unused");
    const outside = sentinel();
    const nested = join(tmp, "a", "pendulum-qa-nested");
    mkdirSync(nested, { recursive: true });
    writeFileSync(join(nested, RUN_MARKER), "t0ken");
    for (const dir of [outside, nested, join(tmp, "..", "pendulum-qa-up"), "pendulum-qa-relative", "", null]) {
      assert.equal(removeRunDir(dir, "t0ken", { tmp }), false, String(dir));
    }
    assert.equal(existsSync(outside), true);
    assert.equal(existsSync(nested), true);
  });

  it("does not follow a symlinked run folder or ancestor out of the temp folder", () => {
    const { tmp } = runFolder("unused");
    const target = sentinel();
    const link = join(tmp, "pendulum-qa-link");
    symlinkSync(target, link);
    assert.equal(removeRunDir(link, "t0ken", { tmp }), false);

    const outsideTmp = mkdtempSync(join(scratch, "elsewhere-"));
    const victim = join(outsideTmp, "pendulum-qa-victim");
    mkdirSync(victim);
    writeFileSync(join(victim, RUN_MARKER), "t0ken");
    const ancestor = join(tmp, "pendulum-qa-ancestor");
    symlinkSync(outsideTmp, ancestor);
    assert.equal(removeRunDir(join(ancestor, "pendulum-qa-victim"), "t0ken", { tmp }), false);
    assert.equal(removeRunDir(join(tmp, "pendulum-qa-victim"), "t0ken", { tmp: ancestor }), false);

    assert.equal(existsSync(join(target, RUN_MARKER)), true);
    assert.equal(existsSync(victim), true);
  });
});

describe("runsBinary", () => {
  const binary = "C:\\checkout\\target\\qa\\pendulum.exe";
  const windows = (stdout, status = 0) => ({
    platform: "win32",
    run: () => ({ status, stdout }),
  });

  it("on Windows, accepts only the QA binary's path", () => {
    assert.equal(runsBinary(42, binary, windows("c:\\checkout\\target\\qa\\pendulum.exe\r\n")), true);
    assert.equal(runsBinary(42, binary, windows("C:\\Windows\\notepad.exe")), false);
  });

  it("says no when it can't tell", () => {
    assert.equal(runsBinary(42, binary, windows("", 1)), false);
    assert.equal(runsBinary(42, binary, { platform: "win32", run: () => ({ error: new Error("no powershell") }) }), false);
    assert.equal(runsBinary(0, binary), false);
    assert.equal(runsBinary(Number.NaN, binary), false);
  });

  it("on Unix, accepts the binary but not another file starting with its path", () => {
    const unix = (stdout) => ({ platform: "darwin", run: () => ({ status: 0, stdout }) });
    assert.equal(runsBinary(42, "/c/target/qa/pendulum", unix("/c/target/qa/pendulum\n")), true);
    assert.equal(runsBinary(42, "/c/target/qa/pendulum", unix("/c/target/qa/pendulum --flag")), true);
    assert.equal(runsBinary(42, "/c/target/qa/pendulum", unix("/c/target/qa/pendulum-other")), false);
  });

  it("finds real processes", { skip: process.platform === "win32" }, () => {
    assert.match(processCommand(process.pid), /node/);
  });
});

describe("stop", { skip: process.platform === "win32" }, () => {
  it("leaves a process running when it turns down the run's token", async () => {
    // Stand in for a QA app from another run: the same binary at the recorded pid, but a token
    // it doesn't know.
    const app = spawn("/bin/sleep", ["30"], { stdio: "ignore" });
    const server = net.createServer((socket) => {
      socket.once("data", () =>
        socket.end(JSON.stringify({ ok: false, error: { code: "unauthorized", message: "wrong token" } }) + "\n"),
      );
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const home = mkdtempSync(join(scratch, "home-"));
    const { dir: runDir } = runFolder("pendulum-qa-stale");
    writeFileSync(
      join(home, "run.json"),
      JSON.stringify({ pid: app.pid, port: server.address().port, token: "t0ken", runDir }),
    );
    process.env.PENDULUM_QA_HOME = home;
    try {
      const result = await stop({ binary: "/bin/sleep" });
      assert.equal(result.stopped, false);
      assert.match(result.reason, /another QA run/);
      assert.equal(app.exitCode, null);
      assert.equal(app.signalCode, null);
      assert.equal(existsSync(join(home, "run.json")), false, "the stale record is cleared");
    } finally {
      delete process.env.PENDULUM_QA_HOME;
      server.close();
      app.kill("SIGKILL");
    }
  });
});
