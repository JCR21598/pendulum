#!/usr/bin/env node
// QA mode: drive the real app from the command line, for automated checks.
//
//   npm run qa                                 build a QA app (if needed), start it, wait until it's ready
//   npm run qa -- state [--text]               what the app shows, as JSON; with the texts of files and the PDF page
//   npm run qa -- open <dir> [--main <file>]   open another project folder
//   npm run qa -- edit <file> <line> <text>    replace a line in the editor (one past the end appends)
//   npm run qa -- save [<file>]                save one file, or every file with unsaved changes
//   npm run qa -- recover <id> <action>        settle an entry of the state's `recovery`: restore, keepBoth or discard
//   npm run qa -- compile [--no-wait]          compile, wait for that build, and exit 1 unless it succeeded
//   npm run qa -- cancel                       stop the build under way
//   npm run qa -- to-pdf <file> <line>         show a source line in the PDF; the state's `pdf.mark` says where
//   npm run qa -- to-source <page> <x> <y>     show the source of a place in the PDF (in points from the top left)
//   npm run qa -- preview [--page <n>] [--zoom <scale|fit>]   turn to a page and zoom
//   npm run qa -- kill                         kill the app outright, as a crash would, and keep its run folder
//   npm run qa -- start --resume               start again in that folder: same project, same app data
//   npm run qa -- close [--via quit]           close the window (or quit, macOS) as the user would
//   npm run qa -- screenshot [--out <f.png>]   save a PNG of the window (macOS)
//   npm run qa -- ping                         pid, branch, window mode and folders of the running app
//   npm run qa:stop                            stop this checkout's QA app and delete its run folder
//
// Each checkout runs at most one QA app, recorded in target/qa/run.json, so QA apps from different
// checkouts run side by side and `qa:stop` stops only this checkout's. Every run gets a fresh
// temporary folder for app data and a copy of the sample project, so QA never touches the user's
// app data or the fixtures. See README.md, "QA mode".
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { startVirtualDisplay } from "../virtual-display.mjs";
import { RUN_MARKER, RUN_PREFIX, removeRunDir, runsBinary } from "./ownership.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const BINARY = join(ROOT, "target", "qa", process.platform === "win32" ? "pendulum.exe" : "pendulum");
/** How long `start` waits for the app to be ready (overridable for tests). */
const startTimeoutMs = () => Number(process.env.PENDULUM_QA_START_TIMEOUT_MS) || 90_000;
const COMMAND_TIMEOUT_MS = 120_000;
/** Longer than the app waits for a build, which is five minutes and some. */
const COMPILE_TIMEOUT_MS = 420_000;

export class QaError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

/** Where this checkout keeps its run record (overridable so tests can stand in for another checkout). */
function stateDir() {
  return process.env.PENDULUM_QA_HOME ? resolve(process.env.PENDULUM_QA_HOME) : join(ROOT, "target", "qa");
}

const runFile = () => join(stateDir(), "run.json");

/** Resolve a path the user typed against the folder they ran npm from. */
function userPath(path) {
  return resolve(process.env.INIT_CWD ?? process.cwd(), path);
}

function branchName() {
  if (process.env.PENDULUM_QA_BRANCH) return process.env.PENDULUM_QA_BRANCH;
  try {
    const branch = execFileSync("git", ["rev-parse", "--abbrev-ref", "HEAD"], { cwd: ROOT, encoding: "utf8" }).trim();
    if (branch !== "HEAD") return branch;
    return execFileSync("git", ["rev-parse", "--short", "HEAD"], { cwd: ROOT, encoding: "utf8" }).trim();
  } catch {
    return basename(ROOT);
  }
}

function readRun() {
  try {
    return JSON.parse(readFileSync(runFile(), "utf8"));
  } catch {
    return null;
  }
}

/** Whether `pid` is alive and is this checkout's QA binary, not some other process that reused the pid. */
const isOurApp = (pid, binary = BINARY) => runsBinary(pid, binary);

/** Send one command to the running app and return its result. */
export function command(name, args, run = readRun()) {
  if (!run || !isOurApp(run.pid)) {
    throw new QaError("notRunning", "No QA app is running for this checkout. Start one with `npm run qa`.");
  }
  return send(run, name, args);
}

function send(run, name, args) {
  const timeoutMs = name === "compile" ? COMPILE_TIMEOUT_MS : COMMAND_TIMEOUT_MS;
  const request = { token: run.token, command: name, ...(args === undefined ? {} : { args }) };
  return new Promise((resolvePromise, reject) => {
    const socket = net.connect({ host: "127.0.0.1", port: run.port });
    let buffered = "";
    socket.setEncoding("utf8");
    socket.setTimeout(timeoutMs, () => {
      socket.destroy();
      reject(new QaError("timeout", `The QA app did not answer \`${name}\` within ${timeoutMs / 1000} s.`));
    });
    socket.on("connect", () => socket.write(JSON.stringify(request) + "\n"));
    // A reply is one line. Don't wait for the connection to close: on Windows, a program the app starts
    // meanwhile inherits it, which keeps it open, and resets it once that program is stopped.
    socket.on("data", (chunk) => {
      buffered += chunk;
      if (buffered.endsWith("\n")) finish();
    });
    socket.on("error", (error) => reject(new QaError("unreachable", `The QA app is not reachable: ${error.message}`)));
    socket.on("end", finish);
    function finish() {
      socket.destroy();
      let reply;
      try {
        reply = JSON.parse(buffered);
      } catch {
        return reject(new QaError("io", "The QA app sent a reply that is not JSON."));
      }
      if (reply.ok) resolvePromise(reply.result);
      else reject(new QaError(reply.error.code, reply.error.message));
    }
  });
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function logTail(run) {
  try {
    return readFileSync(join(run.runDir, "app.log"), "utf8").trim().split("\n").slice(-15).join("\n");
  } catch {
    return "(no log)";
  }
}

/** Build the frontend and a QA binary (the `qa` Cargo feature, in its own profile). */
export function build({ quiet = false } = {}) {
  const stdio = quiet ? ["ignore", "ignore", "inherit"] : "inherit";
  const shell = process.platform === "win32";
  const vite = spawnSync("npx", ["vite", "build", "--logLevel", "warn"], { cwd: ROOT, stdio, shell });
  if (vite.status !== 0) throw new QaError("build", "The frontend build failed.");
  const cargo = spawnSync(
    "cargo",
    ["build", "-p", "pendulum-desktop", "--profile", "qa", "--features", "qa,tauri/custom-protocol"],
    { cwd: ROOT, stdio, shell },
  );
  if (cargo.status !== 0) throw new QaError("build", "The QA app build failed.");
}

/**
 * Start this checkout's QA app and wait until its workspace is ready. If one is already running,
 * return it. Options: window ("invisible" | "visible"), project (folder to open instead of a copy
 * of the sample), idleSecs, buildLimitSecs (stop builds after this long instead of five minutes), build (false to skip building), resume (continue the last run, after
 * `kill` or a crash, in its folder: same project, app data and window).
 */
export async function start(options = {}) {
  const existing = readRun();
  if (existing && isOurApp(existing.pid)) {
    return { alreadyRunning: true, ...(await command("ping", undefined, existing)) };
  }
  if (options.resume && !existing) throw new QaError("notRunning", "There is no earlier run to resume.");
  if (existing && !options.resume) {
    removeRunDir(existing.runDir, existing.token); // a run that ended without qa:stop
    rmSync(runFile(), { force: true });
  }
  if (options.build !== false) build({ quiet: options.quiet });
  if (!existsSync(BINARY)) throw new QaError("build", `No QA app at ${BINARY}.`);

  const token = options.resume ? existing.token : randomBytes(24).toString("hex");
  const runDir = options.resume ? existing.runDir : mkdtempSync(join(realpathSync(os.tmpdir()), RUN_PREFIX));
  // The app writes its port to the control file, so one from an earlier start must go first.
  rmSync(join(runDir, "control.json"), { force: true });
  writeFileSync(join(runDir, RUN_MARKER), token, { mode: 0o600 });
  // Only for tests: as if both apps were started by the same user.
  if (options.sharedAppData) symlinkSync(options.sharedAppData, join(runDir, "app-data"), "junction");
  let project = options.resume ? existing.project : options.project ? resolve(options.project) : null;
  if (!project) {
    project = join(runDir, "sample");
    cpSync(join(ROOT, "fixtures", "sample"), project, { recursive: true });
  }
  const branch = branchName();
  const window = options.window ?? (options.resume ? existing.window : "invisible");
  const log = openSync(join(runDir, "app.log"), options.resume ? "a" : "w");
  let display = null;
  if (window === "invisible" && process.platform === "linux") {
    display = await startVirtualDisplay(runDir).catch((error) => {
      if (!options.resume) removeRunDir(runDir, token);
      throw new QaError("display", error.message);
    });
  }
  const child = spawn(BINARY, [], {
    cwd: runDir,
    detached: true,
    stdio: ["ignore", log, log],
    env: {
      ...process.env,
      ...display?.env,
      PENDULUM_DIAGNOSTICS: "",
      PENDULUM_QA_RUN_DIR: runDir,
      PENDULUM_QA_TOKEN: token,
      PENDULUM_QA_BRANCH: branch,
      PENDULUM_QA_WINDOW: window,
      PENDULUM_QA_PROJECT: project,
      PENDULUM_QA_BUILD_LIMIT_SECS: String(options.buildLimitSecs ?? ""),
      PENDULUM_QA_IDLE_SECS: String(options.idleSecs ?? 1800),
    },
  });
  child.unref();
  const run = { pid: child.pid, port: null, token, runDir, branch, window, project, startedAt: new Date().toISOString() };
  mkdirSync(stateDir(), { recursive: true });
  writeFileSync(runFile(), JSON.stringify(run, null, 2), { mode: 0o600 });
  try {
    return await untilReady(run);
  } finally {
    display?.release();
  }
}

/** Wait until the app that `run` describes has its workspace ready, and return its details and state. */
async function untilReady(run) {
  const { runDir } = run;
  const timeoutMs = startTimeoutMs();
  const deadline = Date.now() + timeoutMs;
  while (!run.port) {
    if (!isOurApp(run.pid)) {
      throw new QaError("exited", `The QA app exited during startup. Log:\n${logTail(run)}`);
    }
    if (Date.now() > deadline) throw new QaError("timeout", `The QA app did not start. Log:\n${logTail(run)}`);
    try {
      run.port = JSON.parse(readFileSync(join(runDir, "control.json"), "utf8")).port;
    } catch {
      await sleep(100);
    }
  }
  writeFileSync(runFile(), JSON.stringify(run, null, 2), { mode: 0o600 });

  let state = null;
  while (!state?.ready && !state?.error) {
    if (Date.now() > deadline) {
      const hint = state && !state.window.rendering ? " The window is not drawing: is it hidden, covered or the screen locked?" : "";
      throw new QaError("timeout", `The QA app did not become ready within ${timeoutMs / 1000} s.${hint}`);
    }
    try {
      state = await send(run, "state", { text: false });
    } catch (error) {
      if (error.code !== "timeout") throw error;
    }
    if (!state?.ready) await sleep(200);
  }
  return { ...(await send(run, "ping")), state };
}

/**
 * Stop this checkout's QA app, and only it, then delete its run folder. It signals the recorded pid
 * only while that pid runs this checkout's QA binary, and never once the app there has turned down
 * the run's token: then the pid belongs to another run. `binary` is for tests.
 */
export async function stop({ binary = BINARY } = {}) {
  const run = readRun();
  if (!run) return { stopped: false, reason: "No QA app is recorded for this checkout." };
  let stopped = false;
  let reason;
  if (isOurApp(run.pid, binary)) {
    const refused = await send(run, "stop").then(
      () => null,
      (error) => error,
    );
    if (refused?.code === "unauthorized") {
      reason = `Process ${run.pid} is another QA run (it turned down this run's token), so it was left running.`;
    } else {
      for (let i = 0; i < 50 && isOurApp(run.pid, binary); i++) await sleep(100);
      if (isOurApp(run.pid, binary)) process.kill(run.pid, "SIGTERM");
      for (let i = 0; i < 30 && isOurApp(run.pid, binary); i++) await sleep(100);
      if (isOurApp(run.pid, binary)) process.kill(run.pid, "SIGKILL");
      stopped = true;
    }
  }
  removeRunDir(run.runDir, run.token);
  rmSync(runFile(), { force: true });
  return { stopped, pid: run.pid, ...(reason ? { reason } : {}) };
}

/** Kill this checkout's QA app without warning, as a crash would. Its run folder stays, for `start({ resume: true })`. */
export async function kill() {
  const run = readRun();
  if (!run || !isOurApp(run.pid)) throw new QaError("notRunning", "No QA app is running for this checkout.");
  await send(run, "ping"); // it takes this run's token, so the pid is this run's
  process.kill(run.pid, "SIGKILL");
  for (let i = 0; i < 50 && isOurApp(run.pid); i++) await sleep(100);
  if (isOurApp(run.pid)) throw new QaError("io", `Process ${run.pid} is still running.`);
  return { killed: true, pid: run.pid, runDir: run.runDir };
}

async function main(argv) {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      text: { type: "boolean", default: false },
      page: { type: "string" },
      zoom: { type: "string" },
      main: { type: "string" },
      out: { type: "string" },
      via: { type: "string", default: "window" },
      window: { type: "string" },
      project: { type: "string" },
      idle: { type: "string" },
      "build-limit": { type: "string" },
      "no-wait": { type: "boolean", default: false },
      "no-build": { type: "boolean", default: false },
      resume: { type: "boolean", default: false },
    },
  });
  const [name = "start", ...rest] = positionals;
  switch (name) {
    case "start":
      return start({
        window: values.window,
        project: values.project && userPath(values.project),
        idleSecs: values.idle && Number(values.idle),
        buildLimitSecs: values["build-limit"] && Number(values["build-limit"]),
        build: !values["no-build"],
        resume: values.resume,
      });
    case "stop":
      return stop();
    case "kill":
      return kill();
    case "build":
      build();
      return { built: BINARY };
    case "ping":
      return command("ping");
    case "state":
      return command("state", { text: values.text });
    case "open": {
      if (!rest[0]) throw new QaError("usage", "usage: open <dir> [--main <file>]");
      return command("open", { dir: userPath(rest[0]), main: values.main ?? null });
    }
    case "edit": {
      const [path, line, ...text] = rest;
      if (!path || !/^\d+$/.test(line ?? "")) throw new QaError("usage", "usage: edit <file> <line> <text>");
      return command("edit", { path, line: Number(line), text: text.join(" ") });
    }
    case "save":
      return command("save", { path: rest[0] ?? null });
    case "recover": {
      const [id, action] = rest;
      if (!id || !["restore", "keepBoth", "discard"].includes(action)) {
        throw new QaError("usage", "usage: recover <id> <restore|keepBoth|discard>");
      }
      return command("recover", { id, action });
    }
    case "compile": {
      const state = await command("compile", { wait: !values["no-wait"] });
      if (!values["no-wait"] && state.compile.status !== "succeeded") process.exitCode = 1;
      return state;
    }
    case "cancel":
      return command("cancelCompile");
    case "to-pdf": {
      const [path, line] = rest;
      if (!path || !/^\d+$/.test(line ?? "")) throw new QaError("usage", "usage: to-pdf <file> <line>");
      return command("showInPdf", { path, line: Number(line) });
    }
    case "to-source": {
      const [page, x, y] = rest.map(Number);
      if (!Number.isInteger(page) || !Number.isFinite(x) || !Number.isFinite(y)) {
        throw new QaError("usage", "usage: to-source <page> <x> <y>");
      }
      return command("showInSource", { page, x, y });
    }
    case "preview": {
      const { page, zoom } = values;
      if ((page && !/^\d+$/.test(page)) || (zoom && zoom !== "fit" && !(Number(zoom) > 0))) {
        throw new QaError("usage", "usage: preview [--page <n>] [--zoom <scale|fit>]");
      }
      return command("preview", { page: page ? Number(page) : null, zoom: zoom ? (zoom === "fit" ? 0 : Number(zoom)) : null });
    }
    case "close":
      return command("close", { via: values.via });
    case "screenshot": {
      const stamp = new Date().toISOString().replace(/[:.]/g, "-");
      const out = values.out ? userPath(values.out) : join(stateDir(), "screenshots", `${stamp}.png`);
      if (!isAbsolute(out)) throw new QaError("usage", "--out must resolve to an absolute path");
      return command("screenshot", { path: out });
    }
    default:
      throw new QaError("usage", `Unknown QA command "${name}". See scripts/qa/qa.mjs or README.md.`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    console.log(JSON.stringify(await main(process.argv.slice(2)), null, 2));
  } catch (error) {
    console.error(JSON.stringify({ error: { code: error.code ?? "error", message: error.message } }, null, 2));
    process.exit(1);
  }
}
