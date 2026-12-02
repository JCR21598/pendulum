// Spike probe page: identical workload in every shell. Reports via host bridge.
import { EditorView, basicSetup } from "codemirror";
import { EditorState } from "@codemirror/state";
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
// Visibility generation: bumped on every visibilitychange; a sample that spans a change is excluded.
let visGen = 0, hiddenEvents = 0;
const TRACE_N = { paper: 20, thesis: 10, switch: 20 };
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

// Host commands (save, compile, read PDF) — same contract in both shells.
const call = (cmd, args) => window.probeHost ? window.probeHost.invoke(cmd, args) : window.__TAURI__.core.invoke(cmd, args);
const asBytes = (x) => (x instanceof Uint8Array ? x : new Uint8Array(x));
const cmExtensions = [basicSetup, StreamLanguage.define(stex)];
const scale = () => 1.5 * (window.devicePixelRatio || 1);

async function renderPage(doc, n, canvas) {
  const page = await doc.getPage(n);
  const vp = page.getViewport({ scale: scale() });
  canvas.width = vp.width; canvas.height = vp.height;
  await page.render({ canvas, canvasContext: canvas.getContext("2d"), viewport: vp }).promise;
  return page;
}

// Edit -> atomic save -> latexmk incremental -> SyncTeX forward -> PDF bytes to the page -> render the
// synced page -> next frame. The marker is verified in the rendered page's text layer.
async function editToPdfCase(view, canvas, name, n) {
  const opened = await call("project_open", { name });
  view.setState(EditorState.create({ doc: opened.text, extensions: cmExtensions }));
  let doc = await pdfjs.getDocument({ data: asBytes(await call("project_pdf", { name })) }).promise;
  await renderPage(doc, 1, canvas);
  const rows = [];
  const seed = Date.now() % 1e8;
  for (let i = 1; i <= n; i++) {
    const marker = `EDITMARKER${seed}${String(i).padStart(2, "0")}`;
    const g0 = visGen;
    const src = view.state.doc.toString();
    const m = /EDITMARKER\d+/.exec(src);
    const t0 = performance.now();
    view.dispatch({ changes: { from: m.index, to: m.index + m[0].length, insert: marker } });
    const t1 = performance.now();
    const r = await call("save_compile", { name, text: view.state.doc.toString() });
    const t2 = performance.now();
    const data = asBytes(await call("project_pdf", { name }));
    const t3 = performance.now();
    const pdfBytes = data.byteLength; // read before PDF.js transfers (detaches) the buffer
    await doc.loadingTask.destroy();
    doc = await pdfjs.getDocument({ data }).promise;
    const page = await renderPage(doc, r.page || 1, canvas);
    const t4 = performance.now();
    const f = await frame();
    const t5 = f === null ? null : f;
    const text = (await page.getTextContent()).items.map((it) => it.str).join("").replace(/\s+/g, "");
    rows.push({ ok: r.rc === 0 && r.page !== null && text.includes(marker), visible: visGen === g0 && !document.hidden,
      rc: r.rc, page: r.page,
      totalMs: t5 === null ? null : +(t5 - t0).toFixed(1), editMs: +(t1 - t0).toFixed(2),
      saveMs: +r.saveMs.toFixed(1), compileMs: +r.compileMs.toFixed(1), synctexMs: +r.synctexMs.toFixed(1),
      ipcOverheadMs: +((t2 - t1) - r.saveMs - r.compileMs - r.synctexMs).toFixed(1),
      pdfTransferMs: +(t3 - t2).toFixed(1), pdfBytes, loadRenderMs: +(t4 - t3).toFixed(1),
      frameMs: t5 === null ? null : +(t5 - t4).toFixed(1) });
  }
  await doc.loadingTask.destroy();
  const ok = rows.filter((r) => r.ok && r.visible && r.totalMs !== null);
  const col = (k) => stats(ok.map((r) => r[k]));
  return { name, n, correct: rows.filter((r) => r.ok).length, passed: ok.length, total: ok.length ? col("totalMs") : null,
    compile: ok.length ? col("compileMs") : null, pdfTransfer: ok.length ? col("pdfTransferMs") : null,
    loadRender: ok.length ? col("loadRenderMs") : null, ipcOverhead: ok.length ? col("ipcOverheadMs") : null, rows };
}

// Project switch: read the other project's source, replace the editor state, load its PDF, render page 1,
// next frame. Alternates thesis <-> paper; the previous PDF document is destroyed each time.
async function projectSwitchCase(view, canvas, n) {
  const rows = [];
  let doc = null;
  for (let i = 0; i < n; i++) {
    const name = i % 2 === 0 ? "paper" : "thesis";
    const g0 = visGen;
    const t0 = performance.now();
    const opened = await call("project_open", { name });
    const t1 = performance.now();
    view.setState(EditorState.create({ doc: opened.text, extensions: cmExtensions }));
    const t2 = performance.now();
    const data = asBytes(await call("project_pdf", { name }));
    const t3 = performance.now();
    if (doc) await doc.loadingTask.destroy();
    doc = await pdfjs.getDocument({ data }).promise;
    await renderPage(doc, 1, canvas);
    const t4 = performance.now();
    const f = await frame();
    rows.push({ to: name, visible: visGen === g0 && !document.hidden, totalMs: f === null ? null : +(f - t0).toFixed(1), readSourceMs: +(t1 - t0).toFixed(1),
      editorMs: +(t2 - t1).toFixed(1), pdfTransferMs: +(t3 - t2).toFixed(1), loadRenderMs: +(t4 - t3).toFixed(1) });
  }
  if (doc) await doc.loadingTask.destroy();
  const ok = rows.filter((r) => r.visible && r.totalMs !== null);
  const by = (to) => { const xs = ok.filter((r) => r.to === to).map((r) => r.totalMs); return xs.length ? stats(xs) : null; };
  return { n, framed: ok.length, toPaper: by("paper"), toThesis: by("thesis"), rows };
}

async function main() {
  document.addEventListener("visibilitychange", () => {
    visGen++; if (document.hidden) hiddenEvents++;
    report("visibility", { hidden: document.hidden });
  });
  await frame();
  report("ready", { ua: navigator.userAgent, dpr: window.devicePixelRatio, hidden: document.hidden });
  await sleep(5000); // driver samples idle memory during this window
  report("work-start", {});
  const host = document.getElementById("editor");
  const chapter = await (await fetch("./assets/chapter.tex")).text();
  const large = await (await fetch("./assets/large.tex")).text();
  const results = {};
  const gWork = visGen;
  results.chapter = await editorCase("chapter", chapter, host);
  results.large = await editorCase("large", large, host);
  results.pdf = await pdfCase(new URL("./assets/thesis.pdf", location.href).href);
  results.workloadVisible = visGen === gWork;
  report("trace-start", {});
  {
    const view = new EditorView({ doc: "", extensions: cmExtensions, parent: host });
    const canvas = document.createElement("canvas");
    document.body.appendChild(canvas);
    results.editToPdf = { paper: await editToPdfCase(view, canvas, "paper", TRACE_N.paper),
                          thesis: await editToPdfCase(view, canvas, "thesis", TRACE_N.thesis) };
    results.projectSwitch = await projectSwitchCase(view, canvas, TRACE_N.switch);
    canvas.remove();
    view.destroy();
  }
  results.frames = { rafFired, rafMissed, hiddenAtEnd: document.hidden, hiddenEvents };
  report("result", { results });
  await sleep(3000); // driver samples post-work memory
  report("done", {});
}
main().catch((e) => report("error", { error: String(e && e.stack || e) }));
