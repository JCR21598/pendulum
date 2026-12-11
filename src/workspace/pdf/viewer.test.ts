// The real viewer driven by a fake pdf.js page, to check how it handles render failures.
import type { PDFDocumentProxy, RenderTask } from "pdfjs-dist";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("pdfjs-dist", () => ({ getDocument: vi.fn(), GlobalWorkerOptions: {} }));
vi.mock("pdfjs-dist/build/pdf.renderer.min.mjs?url", () => ({ default: "renderer.js" }));
vi.mock("pdfjs-dist/build/pdf.worker.min.mjs?url", () => ({ default: "worker.js" }));

const { PdfViewer } = await import("./viewer");

type Intersect = (entries: Array<{ target: Element; isIntersecting: boolean }>) => void;
let intersect: Intersect;

class IntersectionObserverStub {
  constructor(callback: Intersect) {
    intersect = callback;
  }
  observe() {}
  unobserve() {}
  disconnect() {}
}

beforeEach(() => {
  vi.stubGlobal("IntersectionObserver", IntersectionObserverStub);
});

/** A render that fails at once; after 40 calls it never settles, so an endless retry loop ends. */
function failing(message: string) {
  let calls = 0;
  return vi.fn((): RenderTask => {
    calls++;
    const promise = calls > 40 ? new Promise<void>(() => {}) : Promise.reject(new Error(message));
    return { promise, cancel() {}, isWorkerRendering: false } as unknown as RenderTask;
  });
}

function cancelledError() {
  return Object.assign(new Error("Rendering cancelled"), { name: "RenderingCancelledException" });
}

async function open(render: () => RenderTask, pages = 1) {
  const page = { getViewport: ({ scale }: { scale: number }) => ({ width: 100 * scale, height: 130 * scale }), render };
  const doc = { numPages: pages, getPage: async () => page } as unknown as PDFDocumentProxy;
  const container = document.createElement("div");
  document.body.append(container);
  const viewer = await PdfViewer.create(container, doc);
  const elements = [...container.querySelectorAll(".pdf-page")];
  intersect(elements.map((target) => ({ target, isIntersecting: true })));
  return { viewer, elements };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("PdfViewer render failures", () => {
  it("stops retrying a page that keeps failing and reports it to the pane", async () => {
    const render = failing("broken font");
    const { viewer, elements } = await open(render);
    await expect(viewer.firstRender).rejects.toThrow("broken font");
    await settle();
    expect(render).toHaveBeenCalledTimes(1);
    expect(elements[0]!.getAttribute("aria-label")).toMatch(/could not be rendered/);
  });

  it("tries a failed page once more at a new zoom level", async () => {
    const render = failing("broken font");
    const { viewer } = await open(render);
    await viewer.firstRender.catch(() => {});
    viewer.zoomBy(2);
    await settle();
    expect(render).toHaveBeenCalledTimes(2);
  });

  it("re-renders after a render cancelled by zooming, including back at the old scale", async () => {
    const calls: number[] = [];
    const render = vi.fn((): RenderTask => {
      calls.push(calls.length);
      if (calls.length > 2) return { promise: Promise.resolve(), cancel() {}, isWorkerRendering: false } as never;
      let reject!: (error: Error) => void;
      const promise = new Promise<void>((_, r) => (reject = r));
      return { promise, cancel: () => reject(cancelledError()), isWorkerRendering: false } as never;
    });
    const { viewer, elements } = await open(render);
    viewer.zoomBy(2); // cancels the first render
    await settle();
    viewer.zoomBy(0.5); // back to the first scale; cancels the second
    await settle();
    await expect(viewer.firstRender).resolves.toEqual(expect.any(Number));
    expect(render).toHaveBeenCalledTimes(3);
    expect(elements[0]!.querySelector("canvas")).toBeTruthy();
  });
});

describe("PdfViewer current page", () => {
  it("is the first page whose bottom edge is below the top of the preview", async () => {
    const done = () => ({ promise: Promise.resolve(), cancel() {}, isWorkerRendering: false }) as never;
    const { viewer, elements } = await open(vi.fn(done), 3);
    const rect = (top: number, bottom: number) => () => ({ top, bottom }) as DOMRect;
    const container = elements[0]!.parentElement!.parentElement!;
    container.getBoundingClientRect = rect(100, 600);
    // Page 1 has scrolled out of view; page 2 is partly visible at the top.
    elements[0]!.getBoundingClientRect = rect(-500, 90);
    elements[1]!.getBoundingClientRect = rect(102, 700);
    elements[2]!.getBoundingClientRect = rect(712, 1300);
    expect(viewer.currentPage).toBe(2);
    elements[0]!.getBoundingClientRect = rect(112, 700);
    expect(viewer.currentPage).toBe(1);
  });
});
