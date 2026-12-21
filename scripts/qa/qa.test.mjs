// End-to-end checks of QA mode against the real app: `npm run test:qa`.
//
// Needs a desktop session with an awake, unlocked display (web views stop drawing otherwise), so
// it is not part of `npm test`. Builds the QA app first.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import os from "node:os";
import { join, resolve } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { build, command, start, stop } from "./qa.mjs";

const ROOT = resolve(fileURLToPath(import.meta.url), "../../..");
const SAMPLE_MAIN = readFileSync(join(ROOT, "fixtures/sample/project/main.tex"), "utf8");
const scratch = mkdtempSync(join(os.tmpdir(), "pendulum-qa-test-"));

/** Run `work` as if from another checkout: its own run record and branch name. */
async function as(home, branch, work) {
  const saved = { home: process.env.PENDULUM_QA_HOME, branch: process.env.PENDULUM_QA_BRANCH };
  process.env.PENDULUM_QA_HOME = home;
  process.env.PENDULUM_QA_BRANCH = branch;
  try {
    return await work();
  } finally {
    for (const [key, value] of [
      ["PENDULUM_QA_HOME", saved.home],
      ["PENDULUM_QA_BRANCH", saved.branch],
    ]) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
}

/** Whether `pid` is running. The apps are this process's children, so an exited one can linger as a zombie. */
const alive = (pid) => {
  if (process.platform === "win32") {
    try {
      process.kill(pid, 0);
      return true;
    } catch {
      return false;
    }
  }
  const stat = spawnSync("ps", ["-p", String(pid), "-o", "stat="], { encoding: "utf8" }).stdout.trim();
  return stat !== "" && !stat.startsWith("Z");
};

/** Where Tauri, WebKit and the OS keep this app's data for the user, per platform. */
function userAppDataDirs() {
  const home = os.homedir();
  const ids = ["app.pendulum.desktop", "pendulum"];
  if (process.platform === "darwin") {
    const lib = join(home, "Library");
    return ids.flatMap((id) => [
      join(lib, "Application Support", id),
      join(lib, "Caches", id),
      join(lib, "WebKit", id),
      join(lib, "HTTPStorages", id),
      join(lib, "Saved Application State", `${id}.savedState`),
      join(lib, "Preferences", `${id}.plist`),
    ]);
  }
  if (process.platform === "win32") {
    return ids.flatMap((id) => [join(process.env.APPDATA ?? "", id), join(process.env.LOCALAPPDATA ?? "", id)]);
  }
  return ids.flatMap((id) => [
    join(home, ".local/share", id),
    join(home, ".cache", id),
    join(home, ".config", id),
  ]);
}

/** Every file and folder under `dirs`, with size and modification time. */
function snapshot(dirs) {
  const entries = {};
  const walk = (path) => {
    let stat;
    try {
      stat = statSync(path);
    } catch {
      return; // absent stays absent in the comparison
    }
    entries[path] = `${stat.isDirectory() ? "dir" : stat.size} ${stat.mtimeMs}`;
    if (stat.isDirectory()) for (const name of readdirSync(path)) walk(join(path, name));
  };
  dirs.forEach(walk);
  return entries;
}

/** The QA app's window titles, from the window server (macOS only). */
function windowTitles(pid) {
  const script = `ObjC.import("CoreGraphics");
    const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionAll, 0)));
    JSON.stringify(list.filter((w) => w.kCGWindowOwnerPID === ${pid}).map((w) => w.kCGWindowName).filter(Boolean));`;
  return JSON.parse(execFileSync("osascript", ["-l", "JavaScript", "-e", script], { encoding: "utf8" }));
}

before(() => build({ quiet: true }));

after(async () => {
  for (const home of [undefined, ...["close-window", "close-quit", "clean-window", "clean-quit"].map((n) => join(scratch, n)), join(scratch, "other"), join(scratch, "idle"), join(scratch, "offscreen")]) {
    await as(home ?? join(ROOT, "target", "qa"), "cleanup", () => stop()).catch(() => {});
  }
  rmSync(scratch, { recursive: true, force: true });
});

describe("QA mode", () => {
  it("opens the sample, reads state, edits and saves a line, and takes a screenshot, without touching app data", async () => {
    const dataDirs = userAppDataDirs();
    const before = snapshot(dataDirs);
    const started = await as(join(scratch, "main"), "qa-test/main", () => start({ build: false }));
    try {
      const { state, runDir, appDataDir } = started;
      assert.equal(state.ready, true);
      assert.deepEqual(
        { name: state.workspace.name, mainFile: state.workspace.mainFile, pdfFile: state.workspace.pdfFile },
        { name: "sample", mainFile: "main.tex", pdfFile: "main.pdf" },
      );
      assert.equal(state.activeFile, "main.tex");
      assert.equal(state.pdf.status, "ready");
      assert.equal(state.pdf.pages, 31);
      assert.equal(state.pdf.currentPage, 1);
      assert.equal(state.window.rendering, true);
      assert.ok(appDataDir.startsWith(runDir) && existsSync(appDataDir), "app data lives in the run folder");

      await as(join(scratch, "main"), "qa-test/main", async () => {
        const edited = await command("edit", { path: "main.tex", line: 3, text: "% edited by QA" });
        assert.equal(edited.unsavedChanges, true);
        const withText = await command("state", { text: true });
        assert.equal(withText.openFiles[0].text.split("\n")[2], "% edited by QA");

        const saved = await command("save", { path: null });
        assert.equal(saved.unsavedChanges, false);
        const onDisk = readFileSync(join(runDir, "sample/project/main.tex"), "utf8");
        assert.equal(onDisk.split("\n")[2], "% edited by QA");
        assert.equal(readFileSync(join(ROOT, "fixtures/sample/project/main.tex"), "utf8"), SAMPLE_MAIN);

        if (process.platform === "darwin") {
          const out = join(scratch, "shot.png");
          const shot = await command("screenshot", { path: out });
          assert.ok(shot.width > 0 && shot.height > 0);
          const png = readFileSync(out);
          assert.deepEqual([...png.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
        }
      });
    } finally {
      await as(join(scratch, "main"), "qa-test/main", () => stop());
    }
    assert.equal(alive(started.pid), false);
    assert.equal(existsSync(started.runDir), false, "qa:stop deletes the run folder");
    assert.deepEqual(snapshot(dataDirs), before, "the user's app data is unchanged");
  });

  it("asks before a quit or a closed window drops unsaved changes, and closes when nothing is unsaved", async () => {
    for (const via of process.platform === "darwin" ? ["window", "quit"] : ["window"]) {
      await as(join(scratch, `close-${via}`), `qa-test/close-${via}`, async () => {
        const { pid } = await start({ build: false });
        try {
          await command("edit", { path: "main.tex", line: 1, text: "% unsaved" });
          await command("close", { via });
          // Longer than the host waits for the page to react before it offers to close anyway.
          await new Promise((r) => setTimeout(r, 6000));
          assert.equal(alive(pid), true, `${via}: stays open`);
          const state = await command("save", { path: null });
          assert.equal(state.unsavedChanges, false);
        } finally {
          await stop();
        }
      });
      await as(join(scratch, `clean-${via}`), `qa-test/clean-${via}`, async () => {
        const { pid } = await start({ build: false });
        try {
          await command("close", { via });
          for (let i = 0; i < 50 && alive(pid); i++) await new Promise((r) => setTimeout(r, 100));
          assert.equal(alive(pid), false, `${via}: closes when nothing is unsaved`);
        } finally {
          await stop();
        }
      });
    }
  });

  it("runs QA apps from two checkouts side by side, and qa:stop stops only its own", async () => {
    const one = await as(join(scratch, "one"), "qa-test/one", () => start({ build: false }));
    const two = await as(join(scratch, "other"), "qa-test/two", () => start({ build: false }));
    try {
      assert.notEqual(one.pid, two.pid);
      assert.equal(one.title, "Pendulum QA · qa-test/one");
      assert.equal(two.title, "Pendulum QA · qa-test/two");
      if (process.platform === "darwin") {
        assert.deepEqual(windowTitles(one.pid), [one.title]);
        assert.deepEqual(windowTitles(two.pid), [two.title]);
      }
      // Each has its own project copy: an edit in one doesn't show in the other.
      await as(join(scratch, "one"), "qa-test/one", () => command("edit", { path: "main.tex", line: 1, text: "% one" }));
      const other = await as(join(scratch, "other"), "qa-test/two", () => command("state", { text: false }));
      assert.equal(other.unsavedChanges, false);

      await as(join(scratch, "other"), "qa-test/two", () => stop());
      assert.equal(alive(two.pid), false);
      assert.equal(alive(one.pid), true, "the other checkout's app keeps running");
      const ping = await as(join(scratch, "one"), "qa-test/one", () => command("ping"));
      assert.equal(ping.pid, one.pid);
    } finally {
      await as(join(scratch, "one"), "qa-test/one", () => stop());
      await as(join(scratch, "other"), "qa-test/two", () => stop());
    }
  });

  it("fails to start, with the app's log, when the app exits during startup", async () => {
    await as(join(scratch, "broken"), "qa-test/broken", async () => {
      try {
        // The app rejects this window mode before it opens anything.
        await assert.rejects(start({ build: false, window: "no-such-mode" }), (error) => {
          assert.equal(error.code, "exited");
          assert.match(error.message, /unknown PENDULUM_QA_WINDOW/);
          return true;
        });
      } finally {
        await stop();
      }
    });
  });

  it("closes itself when idle", async () => {
    const run = await as(join(scratch, "idle"), "qa-test/idle", () => start({ build: false, idleSecs: 3 }));
    for (let i = 0; i < 100 && alive(run.pid); i++) await new Promise((r) => setTimeout(r, 200));
    assert.equal(alive(run.pid), false);
  });

  it("reports a window that isn't drawing instead of hanging", { skip: process.platform !== "darwin" }, async () => {
    // A window on no display never draws on macOS.
    process.env.PENDULUM_QA_START_TIMEOUT_MS = "8000";
    try {
      await as(join(scratch, "offscreen"), "qa-test/offscreen", async () => {
        await assert.rejects(start({ build: false, window: "offscreen" }), (error) => {
          assert.equal(error.code, "timeout");
          assert.match(error.message, /not drawing/);
          return true;
        });
        const state = await command("state", { text: false });
        assert.equal(state.window.rendering, false);
        await assert.rejects(command("screenshot", { path: join(scratch, "never.png") }), { code: "notRendering" });
      });
    } finally {
      delete process.env.PENDULUM_QA_START_TIMEOUT_MS;
      await as(join(scratch, "offscreen"), "qa-test/offscreen", () => stop());
    }
  });
});
