// @vitest-environment node
// Real PDFs drawn by pdf.js with the network cut off: all they need comes from the app's own files.
// `scripts/qa/qa.test.mjs` does the same in the packaged app.
import { readFile } from "node:fs/promises";
import { createCanvas } from "@napi-rs/canvas";
import { getDocument } from "pdfjs-dist/legacy/build/pdf.mjs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { needsAssets } from "../../test/makePdf";
import { assetOptions } from "./assets";

/** Where the app's page is, on macOS and Linux. */
const APP = "tauri://localhost/";
const PDFJS = new URL("../../../node_modules/pdfjs-dist/", import.meta.url);
let fetched: string[];

beforeEach(() => {
  fetched = [];
  vi.stubGlobal("fetch", async (url: string) => {
    const file = String(url).split(`${APP}pdfjs/`)[1];
    if (!file) throw new Error(`Offline: ${url}`);
    fetched.push(file);
    return new Response(await readFile(new URL(file, PDFJS)));
  });
});
afterEach(() => void vi.unstubAllGlobals());

async function open(data: Uint8Array) {
  const doc = await getDocument({ data, ...assetOptions(APP), verbosity: 0 }).promise;
  return {
    doc,
    text: async (page: number) => {
      const { items } = await (await doc.getPage(page)).getTextContent();
      return items.map((item) => ("str" in item ? item.str : "")).join("");
    },
    /** The share of the pixels between two places across the page, from 0 to 1, that are dark. */
    ink: async (number: number, from = 0, to = 1) => {
      const page = await doc.getPage(number);
      const viewport = page.getViewport({ scale: 1 });
      const [width, height] = [Math.floor(viewport.width), Math.floor(viewport.height)];
      const canvas = createCanvas(width, height);
      await page.render({ canvas: canvas as unknown as HTMLCanvasElement, viewport }).promise;
      const left = Math.round(from * width);
      const { data } = canvas.getContext("2d").getImageData(left, 0, Math.round(to * width) - left, height);
      let dark = 0;
      for (let i = 0; i < data.length; i += 4) if (data[i]! < 128) dark++;
      return dark / (data.length / 4);
    },
  };
}

it("draws a standard font that the PDF leaves out", async () => {
  const pdf = await open(needsAssets());
  expect(await pdf.text(1)).toBe("Offline");
  expect(await pdf.ink(1)).toBeGreaterThan(0.02);
  expect(fetched).toEqual([expect.stringMatching(/^standard_fonts\//)]);
  await pdf.doc.loadingTask.destroy();
});

it("reads Japanese text by its character map", async () => {
  const pdf = await open(needsAssets());
  expect(await pdf.text(2)).toBe("日本語");
  expect(fetched).toContain("cmaps/UniJIS-UTF16-H.bcmap");
  await pdf.doc.loadingTask.destroy();
});

it.each([
  { page: 3, format: "JPEG 2000", decoder: "wasm/openjpeg.wasm" },
  { page: 4, format: "JBIG2", decoder: "wasm/jbig2.wasm" },
])("decodes $format images", async ({ page, decoder }) => {
  const pdf = await open(needsAssets());
  expect(await pdf.ink(page, 0, 0.48)).toBe(1);
  expect(await pdf.ink(page, 0.52, 1)).toBe(0);
  expect(fetched).toEqual([decoder]);
  await pdf.doc.loadingTask.destroy();
});

it("draws a paper made by LaTeX without fetching anything", async () => {
  const pdf = await open(new Uint8Array(await readFile(new URL("../../../fixtures/sample/output/main.pdf", import.meta.url))));
  expect(pdf.doc.numPages).toBe(31);
  for (const page of [1, 16, 31]) {
    expect((await pdf.text(page)).length).toBeGreaterThan(100);
    expect(await pdf.ink(page)).toBeGreaterThan(0.005);
  }
  expect(fetched).toEqual([]);
  await pdf.doc.loadingTask.destroy();
}, 30_000);

it("has a security policy that lets the page reach only the app itself", async () => {
  const config = await readFile(new URL("../../../src-tauri/tauri.conf.json", import.meta.url), "utf8");
  const { csp } = (JSON.parse(config) as { app: { security: { csp: Record<string, string> } } }).app.security;
  expect(csp["default-src"]).toBe("'self'");
  // Tauri's own channel to the core, by its two names.
  const remote = Object.values(csp).flatMap((sources) => sources.split(" ").filter((source) => /^(\*|\w+:)/.test(source)));
  expect(new Set(remote)).toEqual(new Set(["data:", "blob:", "ipc:", "http://ipc.localhost"]));
});
