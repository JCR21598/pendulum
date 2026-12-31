// End-to-end checks of QA mode against the real app: `npm run test:qa`.
//
// Needs a desktop session with an awake, unlocked display (web views stop drawing otherwise), so
// it is not part of `npm test`. Builds the QA app first.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import { basename, delimiter, join, resolve } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { needsAssets } from "../../src/test/makePdf.ts";
import { build, command, kill, start, stop } from "./qa.mjs";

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

/** Wait until `check` returns something truthy, and return it. */
async function until(what, check, seconds = 10) {
  for (let i = 0; i < seconds * 10; i++) {
    const result = await check();
    if (result) return result;
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail(`timed out waiting until ${what}`);
}

/** The files under `dir` called `name`. */
const filesNamed = (dir, name) =>
  readdirSync(dir, { recursive: true }).filter((path) => basename(path) === name).map((path) => join(dir, path));

/** A PDF with this many empty pages. */
function pdfOf(pages) {
  const kids = Array.from({ length: pages }, (_, i) => `${i + 3} 0 R`).join(" ");
  const objects = [
    "<</Type/Catalog/Pages 2 0 R>>",
    `<</Type/Pages/Kids[${kids}]/Count ${pages}>>`,
    ...Array.from({ length: pages }, () => "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]>>"),
  ];
  let pdf = "%PDF-1.4\n";
  const offsets = objects.map((object, i) => {
    const at = pdf.length;
    pdf += `${i + 1} 0 obj${object}endobj\n`;
    return `${String(at).padStart(10, "0")} 00000 n \n`;
  });
  const start = pdf.length;
  return `${pdf}xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${offsets.join("")}trailer<</Size ${objects.length + 1}/Root 1 0 R>>\nstartxref\n${start}\n%%EOF\n`;
}

/**
 * A LaTeX installation whose latexmk does what `plays` was last told, so these checks don't depend on the
 * one on this computer. See `crates/fake-latexmk`.
 */
function fakeLatex(dir) {
  const exe = process.platform === "win32" ? ".exe" : "";
  execFileSync("cargo", ["build", "-q", "-p", "fake-latexmk"], { cwd: ROOT, stdio: "inherit" });
  mkdirSync(dir, { recursive: true });
  for (const name of ["latexmk", "pdflatex", "xelatex", "lualatex", "kpsewhich"]) {
    copyFileSync(join(ROOT, "target", "debug", `fake-latexmk${exe}`), join(dir, `${name}${exe}`));
  }
  const plays = (scenario) => {
    const json = { version: "4.87-fake", pid_file: null, record_file: null, ...scenario };
    writeFileSync(join(dir, "fake-latexmk.json"), JSON.stringify(json));
  };
  return { dir, plays, makes: (pages) => plays({ output_files: { "main.pdf": pdfOf(pages), "main.log": "This is a fake engine\n" } }) };
}

/** Run `work` with the programs in `dir` found before any others. */
async function withPath(dir, work) {
  const before = process.env.PATH;
  process.env.PATH = `${dir}${delimiter}${before}`;
  try {
    return await work();
  } finally {
    process.env.PATH = before;
  }
}

before(() => build({ quiet: true }));

after(async () => {
  for (const home of [undefined, ...["close-window", "close-quit", "clean-window", "clean-quit", "crash", "sessions", "disk", "owner", "second", "compile", "automatic", "preview", "assets", "real-latex"].map((n) => join(scratch, n)), join(scratch, "other"), join(scratch, "idle"), join(scratch, "offscreen")]) {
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

  // The one check that events from the core's background work reach the page of a real window.
  it("finishes looking for LaTeX for each project it opens, also when that is the same one again", async () => {
    const project = join(scratch, "small-project");
    cpSync(join(ROOT, "fixtures/test-projects/small"), project, { recursive: true });
    await as(join(scratch, "sessions"), "qa-test/sessions", async () => {
      const searched = async (session) => {
        const state = await until(`the search for LaTeX of session ${session} is over`, async () => {
          const state = await command("state", { text: false });
          return state.toolchain.status !== "checking" && state;
        }, 120); // the first search on Windows has Biber unpack itself
        assert.equal(state.toolchain.status, "checked");
        assert.equal(state.workspace.session, session);
      };
      const { state } = await start({ build: false, project });
      try {
        assert.equal(state.workspace.session, 1);
        await searched(1);
        for (const session of [2, 3]) {
          await command("open", { dir: project, main: null });
          await searched(session);
        }
      } finally {
        await stop();
      }
    });
  });

  it("follows files changed by other programs, and never loses unsaved edits to them", async () => {
    const project = join(scratch, "disk-project");
    mkdirSync(join(project, "chapters"), { recursive: true });
    const main = join(project, "main.tex");
    writeFileSync(main, "one\ntwo\n");
    await as(join(scratch, "disk"), "qa-test/disk", async () => {
      await start({ build: false, project });
      const file = async () => (await command("state", { text: true })).openFiles.find(({ path }) => path === "main.tex");
      const shows = (text) => until(`the editor shows ${JSON.stringify(text)}`, async () => (await file()).text === text);
      try {
        writeFileSync(main, "zero\none\ntwo\n");
        await shows("zero\none\ntwo\n");
        // The way many editors save: a new file takes the place of the old one.
        writeFileSync(join(project, "main.tex~"), "zero\none\ntwo\nthree\n");
        renameSync(join(project, "main.tex~"), main);
        await shows("zero\none\ntwo\nthree\n");
        assert.deepEqual([(await file()).dirty, (await file()).conflict], [false, false]);

        await command("edit", { path: "main.tex", line: 1, text: "% mine" });
        await until("the app's own save is on disk", () => readFileSync(main, "utf8") === "% mine\none\ntwo\nthree\n");
        await new Promise((r) => setTimeout(r, 1500)); // its own save is noticed too, and is no change
        assert.deepEqual([(await file()).dirty, (await file()).conflict], [false, false]);

        await command("edit", { path: "main.tex", line: 1, text: "% mine, unsaved" });
        writeFileSync(main, "theirs\n");
        await until("the conflict is noticed", async () => (await file()).conflict);
        assert.equal((await file()).text, "% mine, unsaved\none\ntwo\nthree\n");
        assert.equal(readFileSync(main, "utf8"), "theirs\n");
      } finally {
        await stop();
      }
    });
  });

  it("compiles and waits for that build, and tells success, failure, timeout and cancelling apart", async () => {
    const latex = fakeLatex(join(scratch, "latex"));
    latex.makes(1);
    const project = join(scratch, "Compile projét");
    mkdirSync(project);
    writeFileSync(join(project, "main.tex"), "one\n");
    const compile = () => command("compile", { wait: true });
    await as(join(scratch, "compile"), "qa-test/compile", async () => {
      const { state, appDataDir } = await withPath(latex.dir, () => start({ build: false, project, buildLimitSecs: 8 }));
      /** Whether what the endless latexmk of the build under way started is still running. */
      const child = () => until("the build runs", () => filesNamed(appDataDir, "child.pid").map((file) => Number(readFileSync(file, "utf8")))[0], 60);
      try {
        assert.deepEqual([state.compile.status, state.pdf.status], ["notCompiled", "missing"]);
        await command("edit", { path: "main.tex", line: 1, text: "two" });
        const built = await compile();
        assert.deepEqual([built.compile.status, built.pdf.status, built.pdf.pages], ["succeeded", "ready", 1]);
        assert.equal(readFileSync(join(project, "main.tex"), "utf8"), "two\n", "it was saved first");
        assert.deepEqual(readdirSync(project), ["main.tex"], "builds leave nothing in the project");

        latex.makes(2);
        assert.equal((await compile()).pdf.pages, 2);

        const log = "./main.tex:3: Undefined control sequence.\n";
        latex.plays({ exit_code: 12, output_files: { "main.log": log } });
        const failed = await compile();
        assert.deepEqual([failed.compile.status, failed.pdf.status, failed.pdf.pages], ["failed", "ready", 2]);
        assert.deepEqual(failed.diagnostics, [{ severity: "error", message: "Undefined control sequence.", file: "main.tex", line: 3 }]);

        latex.plays({ hang: true, pid_file: "child.pid" });
        const cancelled = compile();
        const first = await child();
        await command("cancelCompile");
        assert.equal((await cancelled).compile.status, "cancelled");
        await until("the cancelled build has ended", () => !alive(first));

        const timedOut = await compile();
        assert.equal(timedOut.compile.status, "timedOut", timedOut.compile.message);

        // One that something newer takes the place of isn't mixed up with it.
        for (const file of filesNamed(appDataDir, "child.pid")) rmSync(file);
        const replaced = compile();
        const second = await child();
        await command("edit", { path: "main.tex", line: 1, text: "three" });
        latex.makes(3);
        const newer = await compile();
        assert.equal((await replaced).compile.status, "superseded");
        assert.deepEqual([newer.compile.status, newer.pdf.pages], ["succeeded", 3]);
        await until("the replaced build has ended", () => !alive(second));
      } finally {
        await stop();
      }
    });
  });

  it("shows the document as last edited, where the reader was, and goes between it and its sources", async () => {
    const latex = fakeLatex(join(scratch, "latex-preview"));
    latex.plays({ typesets: true });
    const project = join(scratch, "Vorschau übung");
    const nested = "Kapitel eins/Einführung (1).tex";
    mkdirSync(join(project, "Kapitel eins"), { recursive: true });
    writeFileSync(join(project, nested), "\\section{Eins}\nEins\n\nZwei mit Umlaut: ü\n");
    const chapters = Array.from({ length: 8 }, (_, i) => `Page ${i + 1} starts\n${"More of it\n".repeat(20)}`);
    const main = ["\\begin{document}", "MARKER", "BAR", chapters.join("\\newpage\n"), `\\input{${nested}}`, "\\end{document}"].join("\n");
    writeFileSync(join(project, "main.tex"), main);
    const compile = () => command("compile", { wait: true });
    const page = async () => (await command("state", { text: true })).pdf;
    await as(join(scratch, "preview"), "qa-test/preview", async () => {
      await withPath(latex.dir, () => start({ build: false, project }));
      try {
        // Every answer is about the build that was asked for, not the one on screen before it.
        // The text is that of the document. The bar tells which version's pixels are on screen.
        for (const [build, marker, bar] of [[1, "Quokka-4711", 100], [2, "Numbat-0815", 400], [3, "Bilby-1234", 250]]) {
          await command("edit", { path: "main.tex", line: 2, text: marker });
          await command("edit", { path: "main.tex", line: 3, text: `\\bar{${bar}}` });
          const { compile: result, pdf } = await compile();
          assert.deepEqual([result.status, pdf.status, pdf.build, pdf.pages], ["succeeded", "ready", build, 8]);
          const { shown } = await page();
          assert.match(shown.text, new RegExp(`^${marker}\n`));
          // The text itself takes about a hundredth of the page.
          assert.ok(shown.ink > bar / 792 && shown.ink < bar / 792 + 0.04, `build ${build} is drawn: ${shown.ink}, for ${bar / 792}`);
        }

        const turned = await command("preview", { page: 5, zoom: 1.5 });
        assert.deepEqual([turned.pdf.currentPage, turned.pdf.zoom], [5, 1.5]);
        assert.match(turned.pdf.shown.text, /^Page 5 starts/);
        assert.ok(turned.pdf.shown.ink > 0.001);
        await command("edit", { path: "main.tex", line: 2, text: "Again" });
        const { pdf } = await compile();
        assert.deepEqual([pdf.build, pdf.currentPage, pdf.zoom], [4, 5, 1.5], "it opens where the reader was");

        const { activeFile, activeLine, pdf: marked } = await command("showInPdf", { path: nested, line: 4 });
        assert.deepEqual([activeFile, activeLine, marked.currentPage], [nested, 4, 8]);
        const { mark, shown } = marked;
        assert.deepEqual([mark.page, mark.inView], [8, true]);
        assert.match(shown.text, /Zwei mit Umlaut: ü/);
        // The last of the page's lines, each 20 points below the one before.
        const lines = shown.text.trim().split("\n").length;
        assert.ok(Math.abs(mark.y + mark.height - (72 + 20 * lines + 3)) < 1, JSON.stringify({ mark, lines }));

        await command("showInPdf", { path: "main.tex", line: 2 });
        const back = await command("showInSource", { page: 8, x: mark.x + 5, y: mark.y + 5 });
        assert.deepEqual([back.activeFile, back.activeLine], [nested, 4]);
        assert.deepEqual((await command("showInSource", { page: 1, x: 80, y: 90 })).activeLine, 2);
        await assert.rejects(command("showInPdf", { path: "main.tex", line: 9999 }), { code: "invalidRequest" });

        // What can't be shown leaves the last PDF that could.
        latex.plays({ output_files: { "main.pdf": "%PDF-1.4\nxref\n0 0\ntrailer<<>>\nstartxref\n9\n%%EOF\n" } });
        const broken = await compile();
        assert.deepEqual([broken.compile.status, broken.pdf.status, broken.pdf.pages], ["succeeded", "error", 8]);
        assert.equal(broken.pdf.build, 4);
        assert.ok(broken.pdf.message);
        assert.match((await command("preview", { page: 3, zoom: null })).pdf.shown.text, /^Page 3 starts/);
        latex.plays({ typesets: true });
        const fixed = await compile();
        assert.deepEqual([fixed.pdf.status, fixed.pdf.build, fixed.pdf.currentPage, fixed.pdf.message], ["ready", 6, 3, null]);
      } finally {
        await stop();
      }
    });
  });

  it("draws PDFs that need the fonts, character maps and image decoders that come with the app", async () => {
    const latex = fakeLatex(join(scratch, "latex-assets"));
    latex.plays({ output_files: { "main.pdf": Buffer.from(needsAssets()).toString("latin1") } });
    const project = join(scratch, "assets-project");
    mkdirSync(project);
    writeFileSync(join(project, "main.tex"), "one\n");
    await as(join(scratch, "assets"), "qa-test/assets", async () => {
      await withPath(latex.dir, () => start({ build: false, project }));
      try {
        assert.equal((await command("compile", { wait: true })).pdf.pages, 4);
        const shows = async (page) => (await command("preview", { page, zoom: 4 })).pdf.shown;
        const [font, characters] = [await shows(1), await shows(2)];
        assert.deepEqual([font.text, characters.text], ["Offline", "日本語"]);
        assert.ok(font.ink > 0.02, `Helvetica is drawn (${font.ink})`);
        for (const [page, format] of [[3, "JPEG 2000"], [4, "JBIG2"]]) {
          const { ink } = await shows(page);
          assert.ok(Math.abs(ink - 0.5) < 0.02, `half of the ${format} image is black (${ink})`);
        }
      } finally {
        await stop();
      }
    });
  });

  // `PENDULUM_REQUIRE_TEX=1 npm run test:qa`, with what `fixtures/test-projects` needs installed.
  it("builds, turns and searches real documents", { skip: !process.env.PENDULUM_REQUIRE_TEX }, async () => {
    const [thesis, special] = ["thesis", "special-names"].map((name) => {
      const project = join(scratch, `real ${name}`);
      cpSync(join(ROOT, "fixtures/test-projects", name), project, { recursive: true });
      return project;
    });
    await as(join(scratch, "real-latex"), "qa-test/real-latex", async () => {
      await start({ build: false, project: special });
      try {
        const accented = "chapters/capítulo 1.tex";
        assert.equal((await command("compile", { wait: true })).pdf.status, "ready");
        const there = await command("showInPdf", { path: accented, line: 1 });
        assert.deepEqual([there.pdf.mark.page, there.pdf.mark.inView], [1, true]);
        const { x, y, height } = there.pdf.mark;
        const back = await command("showInSource", { page: 1, x: x + 60, y: y + height / 2 });
        assert.deepEqual([back.activeFile, back.activeLine], [accented, 1]);

        await command("open", { dir: thesis, main: "main-bibtex.tex" });
        const marker = "Quokka-4711 lives here.";
        const chapter = "chapters/04-part/sub/s01.tex";
        const { openFiles } = await command("showInPdf", { path: chapter, line: 3 }).catch(() => command("state", { text: true }));
        assert.ok(openFiles.some(({ path }) => path === chapter));
        const { lines } = openFiles.find(({ path }) => path === chapter);
        await command("edit", { path: chapter, line: lines, text: `\n${marker}` });
        const { compile: result, pdf } = await command("compile", { wait: true });
        assert.equal(result.status, "succeeded", result.message);
        assert.ok(pdf.pages > 170);
        for (const [page, zoom] of [[90, 0], [pdf.pages, 0.5], [2, 2]]) {
          const { shown, ...at } = (await command("preview", { page, zoom })).pdf;
          assert.ok(at.currentPage === page || page === pdf.pages, `${at.currentPage} is ${page}`);
          assert.ok(shown.ink > 0.001 && shown.text.length > 20, `page ${page} is drawn (${shown.ink})`);
        }
        const found = (await command("showInPdf", { path: chapter, line: lines + 1 })).pdf;
        assert.ok(found.mark.inView && found.mark.page > 50, JSON.stringify(found.mark));
        const { shown } = (await command("preview", { page: found.mark.page, zoom: null })).pdf;
        assert.ok(shown.text.includes("Quokka-4711"), shown.text);
      } finally {
        await stop();
      }
    });
  });

  it("compiles a trusted project when it opens and after edits, without being asked", async () => {
    const latex = fakeLatex(join(scratch, "latex-automatic"));
    latex.makes(1);
    const project = join(scratch, "trusted-project");
    mkdirSync(project);
    writeFileSync(join(project, "main.tex"), "one\n");
    const appData = join(scratch, "trusting");
    mkdirSync(appData);
    const path = `${process.platform === "win32" ? "\\\\?\\" : ""}${realpathSync.native(project)}`;
    writeFileSync(join(appData, "trusted-projects.json"), JSON.stringify({ version: 1, projects: [path] }));
    await as(join(scratch, "automatic"), "qa-test/automatic", async () => {
      const { state } = await withPath(latex.dir, () => start({ build: false, project, sharedAppData: appData }));
      const shows = (pages) =>
        until(`the PDF has ${pages} pages`, async () => (await command("state", { text: false })).pdf.pages === pages, 60);
      try {
        assert.equal(state.workspace.buildTrusted, true);
        await shows(1);
        latex.makes(2);
        await command("edit", { path: "main.tex", line: 1, text: "two" });
        await shows(2);
        assert.equal(readFileSync(join(project, "main.tex"), "utf8"), "two\n");
      } finally {
        await stop();
      }
    });
  });

  it("lets only one of two running apps change a project, until that one is gone", async () => {
    const project = join(scratch, "shared-project");
    mkdirSync(project);
    const main = join(project, "main.tex");
    writeFileSync(main, "one\n");
    const owner = (work) => as(join(scratch, "owner"), "qa-test/owner", work);
    const second = (work) => as(join(scratch, "second"), "qa-test/second", work);
    const { appDataDir, state } = await owner(() => start({ build: false, project }));
    try {
      assert.equal(state.workspace.readOnly, false);
      const other = await second(() => start({ build: false, project, sharedAppData: appDataDir }));
      assert.equal(other.state.workspace.readOnly, true);
      await second(() => assert.rejects(command("edit", { path: "main.tex", line: 1, text: "% second" }), /readOnly|another window/));

      await owner(() => command("edit", { path: "main.tex", line: 1, text: "% owner" }));
      await until("the second app shows what the first one saved", () =>
        second(async () => (await command("state", { text: true })).openFiles[0].text === "% owner\n"));

      await owner(() => kill());
      const reopened = await second(() => command("open", { dir: project, main: null }));
      assert.equal(reopened.workspace.readOnly, false);
      await second(() => command("edit", { path: "main.tex", line: 1, text: "% second" }));
      await until("the second app saves", () => readFileSync(main, "utf8") === "% second\n");
    } finally {
      await second(() => stop());
      await owner(() => stop());
    }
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

  // Windows ignores the read-only folder that keeps this test's edits from being autosaved.
  it("autosaves, and recovers unsaved files after the app is killed", { skip: process.platform === "win32" }, async () => {
    const project = join(scratch, "crash-project");
    const chapters = join(project, "chapters");
    mkdirSync(chapters, { recursive: true });
    const read = (path) => readFileSync(join(project, path), "utf8");
    writeFileSync(join(project, "main.tex"), "main\nend\n");
    for (const name of ["one", "two"]) writeFileSync(join(chapters, `${name}.tex`), `${name}\nend\n`);
    const mine = (name) => `% ${name}, never saved: ünï © 漢字 🎓 \\"o $x^2$`;

    await as(join(scratch, "crash"), "qa-test/crash", async () => {
      const { pid, appDataDir } = await start({ build: false, project });
      const kept = () => {
        const dir = join(appDataDir, "recovery");
        const names = existsSync(dir) ? readdirSync(dir).filter((name) => name.endsWith(".json")) : [];
        return names.map((name) => readFileSync(join(dir, name), "utf8"));
      };
      try {
        // Nobody asks to save.
        await command("edit", { path: "main.tex", line: 2, text: "% autosaved" });
        await until("the edit is autosaved", async () => !(await command("state", { text: false })).unsavedChanges);
        assert.equal(read("main.tex"), "main\n% autosaved\n");

        // Three files that can't be autosaved: one changed on disk, two in a read-only folder.
        chmodSync(chapters, 0o555);
        await command("edit", { path: "main.tex", line: 1, text: mine("main") });
        writeFileSync(join(project, "main.tex"), "changed by something else\n");
        for (const name of ["one", "two"]) await command("edit", { path: `chapters/${name}.tex`, line: 1, text: mine(name) });
        await until("every edit is kept for recovery", () => ["main", "one", "two"].every((name) => kept().some((entry) => entry.includes(mine(name).slice(0, 25)))));
        await until("the changed file is noticed", async () =>
          (await command("state", { text: false })).openFiles.find((file) => file.path === "main.tex").conflict);

        await kill();
        assert.equal(alive(pid), false);
        chmodSync(chapters, 0o755);
        assert.equal(read("main.tex"), "changed by something else\n");
        assert.equal(read("chapters/one.tex"), "one\nend\n");
        // As if it had also been killed while moving a file to the Trash.
        const stage = join(project, ".pendulum-trash-1-0");
        mkdirSync(stage);
        writeFileSync(join(stage, ".pendulum-origin.json"), JSON.stringify({ path: "refs.bib" }));
        writeFileSync(join(stage, "refs.bib"), "@book{a}\n");

        const { state, pid: again } = await start({ build: false, resume: true });
        assert.notEqual(again, pid);
        const edits = Object.fromEntries(state.recovery.edits.map((edit) => [edit.path, edit]));
        assert.deepEqual(
          Object.fromEntries(Object.values(edits).map((edit) => [edit.path, edit.disk])),
          { "main.tex": "changed", "chapters/one.tex": "unchanged", "chapters/two.tex": "unchanged" },
        );
        assert.deepEqual(state.recovery.stranded.map((entry) => entry.path), ["refs.bib"]);

        await command("recover", { id: edits["chapters/one.tex"].id, action: "restore" });
        const shown = await command("state", { text: true });
        assert.equal(shown.openFiles.find((file) => file.path === "chapters/one.tex").text, `${mine("one")}\nend\n`);
        assert.deepEqual(shown.recovery.edits.map((edit) => edit.path).sort(), ["chapters/two.tex", "main.tex"]);

        await command("recover", { id: edits["main.tex"].id, action: "keepBoth" });
        assert.equal(read("main.tex"), "changed by something else\n");
        assert.equal(read("main-recovered.tex"), `${mine("main")}\n% autosaved\n`);

        await command("recover", { id: edits["chapters/two.tex"].id, action: "discard" });
        assert.equal(read("chapters/two.tex"), "two\nend\n");

        const after = await command("recover", { id: state.recovery.stranded[0].id, action: "restore" });
        assert.equal(read("refs.bib"), "@book{a}\n");
        assert.deepEqual(after.recovery, { edits: [], stranded: [] });
        // Autosave waits while the recovery dialog is open, which it was until now.
        await until("the restored edit is autosaved", () => read("chapters/one.tex") === `${mine("one")}\nend\n`);
        await until("nothing is kept any more", () => kept().length === 0);
      } finally {
        chmodSync(chapters, 0o755);
        await stop();
      }
    });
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

  it("runs on a display of its own, which ends with the app", { skip: process.platform !== "linux" }, async () => {
    await as(join(scratch, "display"), "qa-test/display", async () => {
      const run = await start({ build: false });
      try {
        const env = readFileSync(`/proc/${run.pid}/environ`, "utf8").split("\0");
        const display = env.find((entry) => entry.startsWith("DISPLAY=:"))?.slice("DISPLAY=:".length);
        assert.ok(display && `:${display}` !== process.env.DISPLAY, "not the user's display");
        assert.ok(!env.some((entry) => entry.startsWith("WAYLAND_DISPLAY=")));
        const socket = `/tmp/.X11-unix/X${display}`;
        assert.ok(existsSync(socket));
        await stop();
        await until("the display is gone", () => !existsSync(socket));
      } finally {
        await stop();
      }
    });
  });

  it("leaves no display behind when the launcher is killed before the app starts", { skip: process.platform !== "linux" }, async () => {
    const script = `import { startVirtualDisplay } from ${JSON.stringify(join(ROOT, "scripts/virtual-display.mjs"))};
      console.log((await startVirtualDisplay(${JSON.stringify(scratch)})).env.DISPLAY);`;
    const launcher = spawn(process.execPath, ["--input-type=module", "-e", script], { stdio: ["ignore", "pipe", "inherit"] });
    const display = await new Promise((resolve) => launcher.stdout.once("data", (line) => resolve(String(line).trim().slice(1))));
    const socket = `/tmp/.X11-unix/X${display}`;
    assert.ok(existsSync(socket));
    launcher.kill("SIGKILL");
    await until("the display is gone", () => !existsSync(socket));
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
