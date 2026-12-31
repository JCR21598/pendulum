#!/usr/bin/env node
// Launch the built app with PENDULUM_DIAGNOSTICS set and collect what it reports on stdout.
//
//   npm run smoke                     # one launch: the workspace must load, then the app exits 0
//   npm run measure -- --runs 5       # startup, editor and PDF timings, plus memory
//
// Options: --app <binary> (defaults to this platform's release build), --runs <n>, --out <file.jsonl>.
// The app runs in the background: its window can't be seen and never takes focus. On Linux that takes
// a virtual display (Xvfb), which draws in software, so compare timings only with other such runs.
// Run on an unlocked, awake display: web views pause animation frames in hidden windows, and the
// report flags it (env.rafMissed, env.hidden).
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { startVirtualDisplay } from "../virtual-display.mjs";
import { watchFocus } from "./focus.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const DEFAULT_APP = {
  darwin: "target/release/bundle/macos/Pendulum.app/Contents/MacOS/pendulum",
  linux: "target/release/pendulum",
  win32: "target/release/pendulum.exe",
}[process.platform];

const { values: opts } = parseArgs({
  options: {
    smoke: { type: "boolean", default: false },
    runs: { type: "string" },
    app: { type: "string" },
    out: { type: "string" },
  },
});
const app = resolve(root, opts.app ?? DEFAULT_APP ?? "");
const mode = opts.smoke ? "smoke" : "measure";
const runs = Number(opts.runs ?? (opts.smoke ? 1 : 5));
/** Whether to check that the app leaves the focus alone. On Linux it has a display of its own. */
const CHECK_FOCUS = mode === "smoke" && process.platform !== "linux";
const RUN_TIMEOUT_MS = mode === "smoke" ? 60_000 : 180_000;

/** pid → { ppid, rssKb, comm } for every process, where `ps` exists (macOS, Linux). */
function processes() {
  if (process.platform === "win32") return null;
  const out = execFileSync("ps", ["-A", "-o", "pid=,ppid=,rss=,comm="], { encoding: "utf8" });
  const table = new Map();
  for (const line of out.split("\n")) {
    const m = line.trim().match(/^(\d+)\s+(\d+)\s+(\d+)\s+(.*)$/);
    if (m) table.set(Number(m[1]), { ppid: Number(m[2]), rssKb: Number(m[3]), comm: m[4] });
  }
  return table;
}

/**
 * RSS of the app's process tree plus the web view's helper processes. On macOS WKWebView's
 * WebContent/Networking/GPU processes are launchd children, so they're matched as WebKit
 * processes that didn't exist before launch (keep the machine otherwise quiet). RSS overcounts
 * shared pages; treat it as a comparison figure, not a footprint.
 */
function memoryMb(pid, before) {
  const table = processes();
  if (!table?.has(pid)) return null;
  const tree = new Set([pid]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const [p, info] of table) {
      if (!tree.has(p) && tree.has(info.ppid)) {
        tree.add(p);
        grew = true;
      }
    }
  }
  if (process.platform === "darwin") {
    for (const [p, info] of table) if (/WebKit/.test(info.comm) && !before.has(p)) tree.add(p);
  }
  let kb = 0;
  for (const p of tree) kb += table.get(p)?.rssKb ?? 0;
  return kb ? Math.round((kb / 1024) * 10) / 10 : null; // 0 means the process was already exiting
}

async function launch(run) {
  const displayDir = process.platform === "linux" ? mkdtempSync(join(os.tmpdir(), "pendulum-display-")) : null;
  let display;
  let focus;
  try {
    display = displayDir && (await startVirtualDisplay(displayDir));
    // Smoke only: asking this often would slow down what a measurement run times.
    focus = CHECK_FOCUS ? await watchFocus() : null;
    const before = focus?.pids.length;
    const { pid, ...result } = await runApp(run, display?.env);
    const seen = focus?.pids.slice(before) ?? [];
    return { ...result, focus: { checks: seen.length, taken: seen.includes(pid) } };
  } finally {
    focus?.stop();
    display?.release();
    if (displayDir) rmSync(displayDir, { recursive: true, force: true });
  }
}

function runApp(run, env) {
  return new Promise((resolveRun) => {
    const before = new Set(processes()?.keys() ?? []);
    const started = performance.now();
    const child = spawn(app, [], {
      env: { ...process.env, ...env, PENDULUM_DIAGNOSTICS: mode },
      stdio: ["ignore", "pipe", "inherit"],
    });
    const result = {
      pid: child.pid,
      run,
      mode,
      events: {},
      memory: { readyMb: null, peakMb: null },
      hiddenEvents: 0,
      exitCode: null,
      error: null,
    };
    let peak = 0;
    const sampler = setInterval(() => {
      const mb = memoryMb(child.pid, before);
      if (mb !== null) peak = Math.max(peak, mb);
    }, 250);
    const timer = setTimeout(() => {
      result.error =
        result.events.visibility?.hidden === 1
          ? `timed out after ${RUN_TIMEOUT_MS / 1000} s with the window hidden: WebKit pauses rendering for hidden windows, so keep the screen unlocked and awake`
          : `timed out after ${RUN_TIMEOUT_MS / 1000} s`;
      child.kill("SIGKILL");
    }, RUN_TIMEOUT_MS);

    let buffered = "";
    child.stdout.on("data", (chunk) => {
      buffered += chunk;
      const lines = buffered.split("\n");
      buffered = lines.pop();
      for (const line of lines) {
        if (!line.startsWith("PENDULUM_DIAG ")) continue;
        const report = JSON.parse(line.slice("PENDULUM_DIAG ".length));
        result.events[report.event] = { ...report.metrics, sinceProcessStartMs: report.sinceProcessStartMs };
        if (report.event.startsWith("measure.")) result.events[report.event].memoryMb = memoryMb(child.pid, before);
        if (report.event === "visibility" && report.metrics.hidden === 1) result.hiddenEvents++;
        if (report.event === "ready") {
          result.launchToReadyMs = Math.round((performance.now() - started) * 10) / 10;
          result.memory.readyMb = memoryMb(child.pid, before);
        }
      }
    });
    child.on("error", (error) => {
      result.error = error.message;
    });
    child.on("exit", (code) => {
      clearInterval(sampler);
      clearTimeout(timer);
      result.exitCode = code;
      result.memory.peakMb = peak || null;
      resolveRun(result);
    });
  });
}

function environment() {
  const cpus = os.cpus();
  return {
    platform: process.platform,
    arch: process.arch,
    osRelease: os.release(),
    cpu: cpus[0]?.model ?? "unknown",
    cores: cpus.length,
    memoryGiB: Math.round(os.totalmem() / 2 ** 30),
  };
}

function median(values) {
  const sorted = values.filter((v) => typeof v === "number").sort((a, b) => a - b);
  if (!sorted.length) return null;
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

/** Flatten a run into `event:metric` → value, plus the launcher's own measurements. */
function flatten(result) {
  const flat = {
    "launcher.launchToReadyMs": result.launchToReadyMs,
    "launcher.readyMemoryMb": result.memory.readyMb,
    "launcher.peakMemoryMb": result.memory.peakMb,
  };
  for (const [event, metrics] of Object.entries(result.events)) {
    for (const [name, value] of Object.entries(metrics)) flat[`${event}:${name}`] = value;
  }
  return flat;
}

const complete = (r) => r.exitCode === 0 && !r.error && !!r.events.done;

function summarize(results) {
  const used = results.filter(complete);
  const excluded = results.filter((r) => !complete(r)).map((r) => `run ${r.run} (${r.error ?? `exit ${r.exitCode}`})`);
  const flats = used.map(flatten);
  const keys = [...new Set(flats.flatMap(Object.keys))].sort();
  const warm = flats.slice(1);
  const rows = keys.map((key) => {
    const fmt = (v) => (v === null || v === undefined ? "–" : String(Math.round(v * 100) / 100));
    return `| \`${key}\` | ${fmt(flats[0]?.[key])} | ${fmt(median(warm.map((f) => f[key])))} |`;
  });
  return [
    `Complete runs: ${used.length} of ${results.length}. The first complete run is reported separately; ` +
      `"later" is the median of the rest.`,
    ...(excluded.length ? [`Excluded: ${excluded.join("; ")}.`] : []),
    "",
    "| Metric | First launch | Later launches (median) |",
    "|---|---:|---:|",
    ...rows,
  ].join("\n");
}

if (!DEFAULT_APP && !opts.app) {
  console.error(`No default app path for ${process.platform}; pass --app.`);
  process.exit(2);
}

// Keep the display awake (macOS): a sleeping display hides the window and pauses rendering.
const keepAwake =
  process.platform === "darwin"
    ? setInterval(() => spawn("caffeinate", ["-u", "-t", "1"], { stdio: "ignore" }).on("error", () => {}), 20_000)
    : null;

const results = [];
for (let run = 1; run <= runs; run++) {
  const result = await launch(run).catch((error) => {
    console.error(error.message); // no virtual display
    process.exit(1);
  });
  results.push(result);
  const ready = result.events.ready;
  console.log(
    `run ${run}: exit=${result.exitCode} launch→ready=${result.launchToReadyMs ?? "–"} ms ` +
      `pages=${ready?.["pdf.pages"] ?? "–"} memory(ready/peak)=${result.memory.readyMb ?? "–"}/${result.memory.peakMb ?? "–"} MB` +
      (result.hiddenEvents ? ` window-hidden×${result.hiddenEvents}` : "") +
      (result.error ? ` error=${result.error}` : ""),
  );
}

clearInterval(keepAwake);
const env = environment();
if (opts.out || mode === "measure") {
  const out = resolve(root, opts.out ?? join("target", "measure", `${mode}-${Date.now()}.jsonl`));
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, results.map((r) => JSON.stringify({ env, ...r })).join("\n") + "\n");
  console.log(`raw results: ${out}`);
}

if (mode === "smoke") {
  const focusProblem = (r) => {
    if (!CHECK_FOCUS) return null;
    if (r.focus.taken) return "the app took focus from the one in use; automated runs must stay in the background";
    return r.focus.checks ? null : "could not check whether the app took focus: the system didn't name the app in front";
  };
  for (const r of results) if (focusProblem(r)) console.log(`run ${r.run}: ${focusProblem(r)}`);
  const passed = results.filter(
    (r) => complete(r) && r.events.ready?.["pdf.pages"] > 0 && r.events.ready?.["source.chars"] > 0 && !focusProblem(r),
  ).length;
  const ok = passed === results.length;
  console.log(
    ok
      ? `SMOKE OK (${passed}/${results.length}): the workspace loaded the source and the PDF, and the app exited cleanly.`
      : `SMOKE FAILED (${passed}/${results.length} passed)`,
  );
  process.exit(ok ? 0 : 1);
} else {
  console.log(`\n${env.platform}/${env.arch}, ${env.cpu}, ${env.cores} cores, ${env.memoryGiB} GiB, OS ${env.osRelease}\n`);
  console.log(summarize(results));
  process.exit(results.every(complete) ? 0 : 1);
}
