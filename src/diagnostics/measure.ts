// The measurement workload (PENDULUM_DIAGNOSTICS=measure), run once the workspace is on screen.
// Editor timings follow the spike's probe: dispatch an edit, then wait for the next animation frame.
// That is not keypress-to-photon latency, but it is comparable across runs and platforms.
import type { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import type { PDFDocumentProxy } from "pdfjs-dist";
import type { ProjectPlatform } from "../platform";
import { createEditorState } from "../workspace/EditorPane";
import { closePdf, openPdf, PdfViewer, PREVIEW_BUDGET_BYTES } from "../workspace/pdf/viewer";
import type { DiagnosticsContext } from "./run";

type Metrics = Record<string, number>;

// Every source file of the sample project; concatenated (and repeated) for the large-document case.
const SAMPLE_SOURCES = [
  "main.tex",
  "preamble.tex",
  ...[1, 2, 3, 4, 5, 6].flatMap((s) => [
    `sections/0${s}/index.tex`,
    ...[1, 2, 3].map((n) => `sections/0${s}/sub/s0${n}.tex`),
  ]),
];
const LARGE_DOC_MIN_LINES = 10_000;
/** About the size of the large-file fixture (scripts/fixtures/large-file.mjs), under the 8 MiB limit. */
const HUGE_DOC_MIN_BYTES = 6_500_000;
const TYPING_EDITS = 200;
const SWITCH_RUNS = 20;
const RELOAD_RUNS = 10;
/** Enough versions of a PDF for a leak of one page in each to show. */
const VERSIONS = 40;
const SETTLED_AFTER = 10;
const MB = 1024 * 1024;

let rafFired = 0;
let rafMissed = 0;

/** Next animation frame, or null after 100 ms (WebKit pauses frames for hidden windows). */
function frame(): Promise<number | null> {
  return new Promise((resolve) => {
    let done = false;
    requestAnimationFrame(() => {
      if (done) return;
      done = true;
      rafFired++;
      resolve(performance.now());
    });
    setTimeout(() => {
      if (done) return;
      done = true;
      rafMissed++;
      resolve(null);
    }, 100);
  });
}

/** Time from `action` to the next frame (falls back to the synchronous time if frames are paused). */
async function toFrame(action: () => unknown | Promise<unknown>): Promise<number> {
  const started = performance.now();
  await action();
  const painted = await frame();
  return (painted ?? performance.now()) - started;
}

function quantile(values: number[], q: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(q * sorted.length) - 1))] ?? 0;
}

function stats(prefix: string, values: number[]): Metrics {
  const r = (x: number) => Math.round(x * 100) / 100;
  return {
    [`${prefix}.n`]: values.length,
    [`${prefix}.p50`]: r(quantile(values, 0.5)),
    [`${prefix}.p95`]: r(quantile(values, 0.95)),
    [`${prefix}.max`]: r(Math.max(...values)),
  };
}

async function typing(view: EditorView, at: number, prefix: string): Promise<Metrics> {
  const latencies: number[] = [];
  for (let i = 0; i < TYPING_EDITS; i++) {
    latencies.push(
      await toFrame(() => view.dispatch({ changes: { from: at + i, insert: "x" }, selection: { anchor: at + i + 1 } })),
    );
  }
  view.dispatch({ changes: { from: at, to: at + TYPING_EDITS } }); // undo the typing
  return stats(prefix, latencies);
}

/** `text` repeated until it has at least `lines` lines or `bytes` UTF-16 code units. */
function repeated(text: string, { lines = 0, bytes = 0 }: { lines?: number; bytes?: number }): string {
  const copies = Math.max(Math.ceil(lines / text.split("\n").length), Math.ceil(bytes / text.length), 1);
  return Array.from({ length: copies }, () => text).join("\n");
}

/**
 * Switching tabs: the editor view takes another file's kept state (text, selection, undo), as the
 * workspace does when a tab is chosen. Times each switch to the next frame, then restores the view.
 */
async function switching(view: EditorView, small: EditorState, large: EditorState): Promise<Metrics> {
  const home = view.state;
  const toLarge: number[] = [];
  const toSmall: number[] = [];
  for (let i = 0; i < SWITCH_RUNS; i++) {
    toLarge.push(await toFrame(() => view.setState(large)));
    toSmall.push(await toFrame(() => view.setState(small)));
  }
  view.setState(home);
  return { ...stats("editor.switch.toLarge", toLarge), ...stats("editor.switch.toSmall", toSmall) };
}

/**
 * A file the size of the large-file fixture: opening it in its own state and showing it, as a new
 * tab would, then typing in it. Typing goes through the shown file, as for the large document, so
 * the workspace's record of that file stays in step; its text is restored afterwards.
 */
async function measureHuge(view: EditorView, project: string): Promise<Metrics> {
  const home = view.state;
  const text = repeated(project, { bytes: HUGE_DOC_MIN_BYTES });
  const metrics: Metrics = { "editor.huge.lines": text.split("\n").length, "editor.huge.chars": text.length };
  const started = performance.now();
  const state = createEditorState("huge.tex", text);
  metrics["editor.huge.openMs"] = Math.round((performance.now() - started) * 100) / 100;
  metrics["editor.huge.showMs"] = await toFrame(() => view.setState(state));
  view.setState(home);

  const original = view.state.doc.toString();
  view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
  metrics["editor.huge.jumpEndMs"] = await toFrame(() =>
    view.dispatch({ selection: { anchor: view.state.doc.length }, scrollIntoView: true }),
  );
  Object.assign(metrics, await typing(view, Math.floor(text.length / 2), "editor.huge.typing"));
  view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: original }, selection: { anchor: 0 } });
  return metrics;
}

async function measureEditor(core: ProjectPlatform, view: EditorView): Promise<Metrics> {
  const original = view.state.doc.toString();
  const metrics: Metrics = { ...(await typing(view, Math.floor(original.length / 2), "editor.typing")) };

  const sources = await Promise.all(SAMPLE_SOURCES.map((path) => core.readText(path)));
  const project = sources.map((s) => `% ${s.path}\n${s.text}`).join("\n");
  const large = repeated(project, { lines: LARGE_DOC_MIN_LINES });
  metrics["editor.large.lines"] = large.split("\n").length;
  Object.assign(
    metrics,
    await switching(view, createEditorState("small.tex", sources[0]!.text), createEditorState("large.tex", large)),
  );
  metrics["editor.large.loadMs"] = await toFrame(() =>
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: large } }),
  );
  metrics["editor.large.jumpEndMs"] = await toFrame(() =>
    view.dispatch({ selection: { anchor: view.state.doc.length }, scrollIntoView: true }),
  );
  Object.assign(metrics, await typing(view, Math.floor(large.length / 2), "editor.large.typing"));
  view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: original }, selection: { anchor: 0 } });
  Object.assign(metrics, await measureHuge(view, project));
  return metrics;
}

async function measureViewer(ctx: DiagnosticsContext): Promise<Metrics> {
  const viewer = ctx.pdfRef.current?.shown()?.viewer;
  if (!viewer) throw new Error("PDF viewer is not ready");
  viewer.clearCache();
  const cold: number[] = [];
  for (let page = 1; page <= viewer.pageCount; page++) {
    viewer.scrollToPage(page);
    cold.push(await viewer.renderPage(page));
  }
  const metrics: Metrics = {
    ...stats("pdf.pageRender", cold),
    "pdf.pageRender.workerShare": viewer.workerRenderShare,
    "pdf.scale": Math.round(viewer.scale * 1000) / 1000,
  };
  // The last pages are still cached: revisiting one only needs a frame.
  metrics["pdf.cachedRevisitMs"] = await toFrame(() => viewer.scrollToPage(viewer.pageCount - 1));
  // Page 1 was evicted: revisiting it re-renders.
  metrics["pdf.evictedRevisitMs"] = await toFrame(async () => {
    viewer.scrollToPage(1);
    await viewer.renderPage(1);
  });
  // Zoom: the stretched bitmap shows on the next frame; the sharp render follows.
  metrics["pdf.zoomPreviewMs"] = await toFrame(() => viewer.zoomBy(1.2));
  metrics["pdf.zoomSharpMs"] = await viewer.renderPage(1);
  // At the highest zoom level, where pages are largest.
  viewer.setScale(4);
  let most = 0;
  for (let page = 1; page <= Math.min(12, viewer.pageCount); page++) {
    viewer.scrollToPage(page);
    await viewer.drawn();
    most = Math.max(most, viewer.cachedBytes);
  }
  metrics["pdf.budgetMb"] = PREVIEW_BUDGET_BYTES / MB;
  metrics["pdf.maxCachedMb"] = Math.round(most / MB);
  viewer.fitToWidth();
  await viewer.drawn();
  return metrics;
}

/** The time between frames while `work` runs. */
async function whileCounting(work: () => Promise<void>): Promise<number[]> {
  const gaps: number[] = [];
  let last = performance.now();
  let going = true;
  const tick = () => {
    const now = performance.now();
    gaps.push(now - last);
    last = now;
    if (going) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
  await work();
  going = false;
  return gaps;
}

/**
 * One version of the PDF after another in the same preview, each read somewhere else and in another width,
 * as when compiling for hours. What the app takes is sampled when an event arrives (see
 * `scripts/measure/run.mjs`), so compare that of `measure.versions.settled` and `measure.versions`.
 */
async function measureVersions(ctx: DiagnosticsContext, report: Report): Promise<Metrics> {
  const container = document.createElement("div");
  container.className = "pdf-scroll";
  Object.assign(container.style, { position: "fixed", inset: "0 auto 0 0", width: "60vw", zIndex: "10" });
  document.body.append(container);
  const bytes = await ctx.core.readPdf(ctx.info.pdfFile!);
  let viewer: PdfViewer | null = null;
  let shown: PDFDocumentProxy | null = null;
  const [reloads, resizes]: [number[], number[]] = [[], []];
  let most = 0;
  const look = () => ({ cachedMb: Math.round((viewer?.cachedBytes ?? 0) / MB), canvases: container.querySelectorAll("canvas").length });
  const gaps = await whileCounting(async () => {
    for (let version = 1; version <= VERSIONS; version++) {
      const started = performance.now();
      const doc = await openPdf(bytes);
      const [before, last]: [PdfViewer | null, PDFDocumentProxy | null] = [viewer, shown];
      viewer = await PdfViewer.create(container, doc, { previous: () => before, wanted: () => true });
      shown = doc;
      before?.destroy();
      if (last) await closePdf(last);
      await viewer!.drawn();
      reloads.push(performance.now() - started);
      viewer!.scrollToPage(((version * 7) % viewer!.pageCount) + 1);
      await viewer!.drawn();
      container.style.width = version % 2 ? "50vw" : "60vw";
      const resized = performance.now();
      await new Promise((resolve) => setTimeout(resolve, 100)); // it waits for the width to settle
      await viewer!.drawn();
      resizes.push(performance.now() - resized);
      most = Math.max(most, viewer!.cachedBytes);
      if (version === SETTLED_AFTER) await report("measure.versions.settled", look());
    }
  });
  const metrics = {
    ...stats("pdf.versions.reload", reloads),
    ...stats("pdf.versions.resize", resizes),
    ...stats("pdf.versions.frame", gaps),
    "pdf.versions.maxCachedMb": Math.round(most / MB),
    ...look(),
  };
  await report("measure.versions", metrics);
  viewer!.destroy();
  await closePdf(shown!);
  metrics.canvases = container.querySelectorAll("canvas").length;
  container.remove();
  return { canvases: metrics.canvases };
}

/**
 * The spike's "synced page reload" in isolation: fetch the PDF over IPC, open it, render one page.
 * Run with pdf.js's renderer worker and on the main thread to compare them in this web view.
 */
async function measureReload(ctx: DiagnosticsContext, scale: number): Promise<Metrics> {
  const metrics: Metrics = {};
  const ipc: number[] = [];
  for (const mode of ["worker", "main"] as const) {
    const totals: number[] = [];
    let inWorker = 0;
    for (let run = 0; run < RELOAD_RUNS; run++) {
      const started = performance.now();
      const ipcStarted = performance.now();
      const bytes = await ctx.core.readPdf(ctx.info.pdfFile!);
      ipc.push(performance.now() - ipcStarted);
      const doc = await openPdf(bytes, { workerRendering: mode === "worker" });
      const page = await doc.getPage(Math.min(5, doc.numPages));
      const viewport = page.getViewport({ scale });
      const canvas = document.createElement("canvas");
      canvas.width = Math.floor(viewport.width * devicePixelRatio);
      canvas.height = Math.floor(viewport.height * devicePixelRatio);
      const transform = devicePixelRatio === 1 ? undefined : [devicePixelRatio, 0, 0, devicePixelRatio, 0, 0];
      const task = page.render({ canvas, viewport, transform });
      if (task.isWorkerRendering) inWorker++;
      await task.promise;
      totals.push(performance.now() - started);
      await closePdf(doc);
    }
    Object.assign(metrics, stats(`pdf.reload.${mode}`, totals), {
      [`pdf.reload.${mode}.workerShare`]: inWorker / RELOAD_RUNS,
    });
  }
  return { ...metrics, ...stats("ipc.readPdf", ipc) };
}

/** Tell the core about an event, which the runner takes the app's memory use at. */
type Report = (event: string, metrics: Metrics) => Promise<void>;

export async function measureWorkload(ctx: DiagnosticsContext, report: Report): Promise<void> {
  const view = ctx.editorRef.current?.view();
  if (!view) throw new Error("editor is not ready");
  // First, so that memory isn't about what the others leave to be collected.
  await report("measure.versions.closed", await measureVersions(ctx, report));
  await report("measure.editor", await measureEditor(ctx.core, view));
  const viewer = await measureViewer(ctx);
  await report("measure.pdf", viewer);
  await report("measure.reload", await measureReload(ctx, viewer["pdf.scale"] ?? 1));
  const env: Metrics = {
    "env.devicePixelRatio": devicePixelRatio,
    "env.offscreenCanvas": typeof OffscreenCanvas === "undefined" ? 0 : 1,
    "env.hidden": document.visibilityState === "hidden" ? 1 : 0,
    "env.rafFired": rafFired,
    "env.rafMissed": rafMissed,
  };
  await report("measure.env", env);
}
