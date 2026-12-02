// Minimal Electron host for the probe: app:// protocol serving dist/, prints probe events to stdout,
// and the save/compile/PDF commands used by the edit-to-PDF and project-switch traces.
const { app, BrowserWindow, ipcMain, protocol, net } = require("electron");
const path = require("node:path");
const fs = require("node:fs/promises");
const { execFile } = require("node:child_process");
const { pathToFileURL } = require("node:url");
protocol.registerSchemesAsPrivileged([{ scheme: "app", privileges: { standard: true, secure: true, supportFetchAPI: true } }]);
const dist = path.join(__dirname, "..", "dist");

// Prepared by drive.py: PROBE_WORK/<project>/ holds a fixture with a warm latexmk build/.
const WORK = process.env.PROBE_WORK;
const TEXBIN = process.env.PROBE_TEXBIN || "/opt/homebrew/bin";
const MAIN = "main-bibtex.tex";
const PDF = "build/main-bibtex.pdf";
const texEnv = { PATH: `${TEXBIN}:/usr/bin:/bin:/usr/sbin:/sbin`, HOME: process.env.HOME, shell_escape: "f" };

const run = (cmd, args, cwd) => new Promise((resolve) =>
  execFile(cmd, args, { cwd, env: texEnv, maxBuffer: 64 << 20 }, (err, stdout) =>
    resolve({ rc: err ? (typeof err.code === "number" ? err.code : 1) : 0, stdout })));
const manifest = async (dir) => JSON.parse(await fs.readFile(path.join(dir, "fixture.json"), "utf8"));
const projectDir = (name) => {
  if (!WORK || !/^[a-z]+$/.test(name)) throw new Error("bad project");
  return path.join(WORK, name);
};

app.whenReady().then(() => {
  protocol.handle("app", (req) => {
    const u = new URL(req.url);
    return net.fetch(pathToFileURL(path.join(dist, decodeURIComponent(u.pathname))).toString());
  });
  ipcMain.on("report", (_e, msg) => {
    process.stdout.write(`PROBE ${msg}\n`);
    if (JSON.parse(msg).kind === "done" || JSON.parse(msg).kind === "error") app.quit();
  });
  ipcMain.handle("project_open", async (_e, { name }) => {
    const dir = projectDir(name);
    const m = await manifest(dir);
    return { editFile: m.edit_file, text: await fs.readFile(path.join(dir, m.edit_file), "utf8") };
  });
  ipcMain.handle("project_pdf", async (_e, { name }) => fs.readFile(path.join(projectDir(name), PDF)));
  ipcMain.handle("save_compile", async (_e, { name, text }) => {
    const dir = projectDir(name);
    const m = await manifest(dir);
    const target = path.join(dir, m.edit_file);
    const t0 = performance.now();
    await fs.writeFile(`${target}.tmp`, text); // atomic save: temp file then rename
    await fs.rename(`${target}.tmp`, target);
    const t1 = performance.now();
    const c = await run(`${TEXBIN}/latexmk`, ["-norc", "-pdf", "-synctex=1", "-interaction=nonstopmode",
      "-halt-on-error", "-file-line-error", "-outdir=build", MAIN], dir);
    const t2 = performance.now();
    const s = await run(`${TEXBIN}/synctex`, ["view", "-i", `${m.synctex_probe.line}:1:${target}`,
      "-o", path.join(dir, PDF), "-d", path.join(dir, "build")], dir);
    const t3 = performance.now();
    const pm = /Page:(\d+)/.exec(s.stdout);
    return { rc: c.rc, page: pm ? +pm[1] : null, saveMs: t1 - t0, compileMs: t2 - t1, synctexMs: t3 - t2 };
  });
  const win = new BrowserWindow({ width: 1200, height: 900,
    webPreferences: { preload: path.join(__dirname, "preload.cjs"), contextIsolation: true, sandbox: true, nodeIntegration: false } });
  // Keep the window visible for the whole run (both shells): covered or off-Space windows are reported
  // hidden, and hidden pages stop producing animation frames, which PDF.js rendering waits on.
  win.setAlwaysOnTop(true, "screen-saver");
  win.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true });
  win.loadURL("app://probe/index.html");
});
