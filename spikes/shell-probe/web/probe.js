// Spike probe page: identical workload in every shell. Reports via host bridge.
import { EditorView, basicSetup } from "codemirror";
import { StreamLanguage } from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import * as pdfjs from "pdfjs-dist";

pdfjs.GlobalWorkerOptions.workerSrc = new URL("./pdf.worker.mjs", import.meta.url).href;

const report = (kind, data) => {
  const msg = JSON.stringify({ kind, t: performance.now(), ...data });
  if (window.probeHost) window.probeHost.report(msg); // Electron preload
  else if (window.__TAURI__) window.__TAURI__.core.invoke("report", { msg });
  else console.log(msg);
};
// Frame wait that also works when the OS hides the window (locked screen / display asleep):
// WebKit pauses requestAnimationFrame for hidden pages, Chromium may not. We race rAF against a
// 100 ms timeout and count whether rAF actually fired, so frame-based numbers are only trusted
// when frames were really produced.
let rafFired = 0, rafMissed = 0;
const frame = () => new Promise((r) => {
  let done = false;
  requestAnimationFrame(() => { if (!done) { done = true; rafFired++; r(performance.now()); } });
  setTimeout(() => { if (!done) { done = true; rafMissed++; r(null); } }, 100);
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const q = (arr, p) => {
  const s = [...arr].sort((a, b) => a - b);
  return +s[Math.min(s.length - 1, Math.ceil((p / 100) * s.length) - 1)].toFixed(2);
};
const stats = (a) => ({ n: a.length, median: q(a, 50), p95: q(a, 95), max: +Math.max(...a).toFixed(2) });

async function typing(view, n, pos) {
  // Synthetic: dispatch one-character insert, measure until the next animation frame callback.
  // Not true keypress-to-photon latency; comparable across shells only.
  const lat = [], sync = [];
  for (let i = 0; i < n; i++) {
    const t0 = performance.now();
    view.dispatch({ changes: { from: pos + i, insert: "x" }, selection: { anchor: pos + i + 1 } });
    sync.push(performance.now() - t0); // synchronous main-thread cost of the edit (DOM update, no paint)
    const t1 = await frame();
    if (t1 !== null) lat.push(t1 - t0);
  }
  return { syncDispatch: stats(sync), toNextFrame: lat.length === n ? stats(lat) : `frames missed (${n - lat.length}/${n})` };
}

async function editorCase(name, text, host) {
  const t0 = performance.now();
  const view = new EditorView({ doc: text, extensions: [basicSetup, StreamLanguage.define(stex)], parent: host });
  const construct = performance.now() - t0;
  const ff = await frame();
  const firstFrame = ff === null ? null : ff - t0;
  const mid = Math.floor(text.length / 2);
  // jump = dispatch until next frame when frames are produced, else synchronous dispatch cost only
  const jump = async (anchor) => {
    const ts = performance.now();
    view.dispatch({ selection: { anchor }, scrollIntoView: true });
    const sync = performance.now() - ts;
    const f = await frame();
    return f === null ? sync : f - ts;
  };
  const jumpMiddle = await jump(mid);
  const jumpEnd = await jump(text.length);
  const type = await typing(view, 200, mid);
  view.destroy();
  return { name, bytes: text.length, lines: text.split("\n").length, constructMs: +construct.toFixed(1),
           firstFrameMs: firstFrame === null ? null : +firstFrame.toFixed(1),
           jumpMiddleMs: +jumpMiddle.toFixed(1), jumpEndMs: +jumpEnd.toFixed(1), typing: type };
}

async function pdfCase(url) {
  const t0 = performance.now();
  const doc = await pdfjs.getDocument({ url }).promise;
  const openMs = performance.now() - t0;
  const canvas = document.createElement("canvas");
  document.body.appendChild(canvas);
  const render = async (n) => {
    const page = await doc.getPage(n);
    const vp = page.getViewport({ scale: 1.5 * (window.devicePixelRatio || 1) });
    canvas.width = vp.width; canvas.height = vp.height;
    const s = performance.now();
    await page.render({ canvas, canvasContext: canvas.getContext("2d"), viewport: vp }).promise;
    return performance.now() - s;
  };
  const first = await render(1);
  const seq = [];
  for (let n = 2; n <= Math.min(21, doc.numPages); n++) seq.push(await render(n));
  const far = await render(Math.min(150, doc.numPages));
  // reopen = what a "PDF reloaded after recompile" costs (new document, render the page you were on)
  const r0 = performance.now();
  const doc2 = await pdfjs.getDocument({ url: url + "?v=2" }).promise;
  const p = await doc2.getPage(Math.min(65, doc2.numPages));
  const vp = p.getViewport({ scale: 1.5 * (window.devicePixelRatio || 1) });
  canvas.width = vp.width; canvas.height = vp.height;
  await p.render({ canvas, canvasContext: canvas.getContext("2d"), viewport: vp }).promise;
  const reload = performance.now() - r0;
  canvas.remove();
  return { pages: doc.numPages, openMs: +openMs.toFixed(1), firstPageMs: +first.toFixed(1),
           pages2to21: stats(seq), page150Ms: +far.toFixed(1), reloadAndRenderPage65Ms: +reload.toFixed(1) };
}

async function main() {
  await frame();
  report("ready", { ua: navigator.userAgent, dpr: window.devicePixelRatio, hidden: document.hidden });
  await sleep(5000); // driver samples idle memory during this window
  report("work-start", {});
  const host = document.getElementById("editor");
  const chapter = await (await fetch("./assets/chapter.tex")).text();
  const large = await (await fetch("./assets/large.tex")).text();
  const results = {};
  results.chapter = await editorCase("chapter", chapter, host);
  results.large = await editorCase("large", large, host);
  results.pdf = await pdfCase(new URL("./assets/thesis.pdf", location.href).href);
  results.frames = { rafFired, rafMissed, hiddenAtEnd: document.hidden };
  report("result", { results });
  await sleep(3000); // driver samples post-work memory
  report("done", {});
}
main().catch((e) => report("error", { error: String(e && e.stack || e) }));
