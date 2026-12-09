#!/usr/bin/env node
// Launch the built app with PENDULUM_DIAGNOSTICS set and collect what it reports on stdout.
//
//   npm run smoke                     # one launch: the workspace must load, then the app exits 0
//   npm run measure -- --runs 5       # startup, editor and PDF timings, plus memory
//
// Options: --app <binary> (defaults to this platform's release build), --runs <n>, --out <file.jsonl>.
// Run on an unlocked, awake display: web views pause animation frames in hidden windows, and the
// report flags it (env.rafMissed, env.hidden).
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import os from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const DEFAULT_APP = {
  darwin: "target/release/bundle/macos/Pendulum.app/Contents/MacOS/pendulum",
  linux: "target/release/pendulum",
  win32: "target/release/pendulum.exe",
}[process.platform];
const RUN_TIMEOUT_MS = 180_000;

const { values: opts } = parseArgs({
  options: {
    smoke: { type: "boolean", default: false },
    runs: { type: "string", default: "5" },
    app: { type: "string" },
    out: { type: "string" },
  },
});
const app = resolve(root, opts.app ?? DEFAULT_APP ?? "");
const mode = opts.smoke ? "smoke" : "measure";
const runs = opts.smoke ? 1 : Number(opts.runs);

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
  return Math.round((kb / 1024) * 10) / 10;
}

function launch(run) {
  return new Promise((resolveRun) => {
    const before = new Set(processes()?.keys() ?? []);
    const started = performance.now();
    const child = spawn(app, [], {
      env: { ...process.env, PENDULUM_DIAGNOSTICS: mode },
      stdio: ["ignore", "pipe", "inherit"],
    });
    const result = { run, mode, events: {}, memory: { readyMb: null, peakMb: null }, exitCode: null, error: null };
    let peak = 0;
    const sampler = setInterval(() => {
      const mb = memoryMb(child.pid, before);
      if (mb !== null) peak = Math.max(peak, mb);
    }, 250);
    const timer = setTimeout(() => {
      result.error = `timed out after ${RUN_TIMEOUT_MS / 1000} s`;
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

function summarize(results) {
  const flats = results.map(flatten);
  const keys = [...new Set(flats.flatMap(Object.keys))].sort();
  const warm = flats.slice(1);
  const rows = keys.map((key) => {
    const fmt = (v) => (v === null || v === undefined ? "–" : String(Math.round(v * 100) / 100));
    return `| \`${key}\` | ${fmt(flats[0]?.[key])} | ${fmt(median(warm.map((f) => f[key])))} |`;
  });
  return [
    `Runs: ${results.length} (first launch reported separately; "later" is the median of the rest).`,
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

const results = [];
for (let run = 1; run <= runs; run++) {
  const result = await launch(run);
  results.push(result);
  const ready = result.events.ready;
  console.log(
    `run ${run}: exit=${result.exitCode} launch→ready=${result.launchToReadyMs ?? "–"} ms ` +
      `pages=${ready?.["pdf.pages"] ?? "–"} memory(ready/peak)=${result.memory.readyMb ?? "–"}/${result.memory.peakMb ?? "–"} MB` +
      (result.error ? ` error=${result.error}` : ""),
  );
}

const env = environment();
if (opts.out || mode === "measure") {
  const out = resolve(root, opts.out ?? join("target", "measure", `${mode}-${Date.now()}.jsonl`));
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, results.map((r) => JSON.stringify({ env, ...r })).join("\n") + "\n");
  console.log(`raw results: ${out}`);
}

if (mode === "smoke") {
  const [r] = results;
  const ready = r.events.ready;
  const ok = r.exitCode === 0 && !r.error && r.events.done && ready?.["pdf.pages"] > 0 && ready?.["source.chars"] > 0;
  console.log(ok ? "SMOKE OK: the workspace loaded the source and the PDF, and the app exited cleanly." : "SMOKE FAILED");
  process.exit(ok ? 0 : 1);
} else {
  console.log(`\n${env.platform}/${env.arch}, ${env.cpu}, ${env.cores} cores, ${env.memoryGiB} GiB, OS ${env.osRelease}\n`);
  console.log(summarize(results));
  process.exit(results.every((r) => r.exitCode === 0 && r.events.done) ? 0 : 1);
}
