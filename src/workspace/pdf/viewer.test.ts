// The real viewer driven by a fake pdf.js page, to check how it handles render failures.
import type { PDFDocumentProxy, RenderTask } from "pdfjs-dist";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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

afterEach(() => void vi.restoreAllMocks());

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

function fakeDocument(render: () => RenderTask, pages: number) {
  const page = { getViewport: ({ scale }: { scale: number }) => ({ width: 100 * scale, height: 130 * scale }), render };
  return { numPages: pages, getPage: async () => page } as unknown as PDFDocumentProxy;
}

async function open(render: () => RenderTask, pages = 1) {
  const doc = fakeDocument(render, pages);
  const container = document.createElement("div");
  document.body.append(container);
  const viewer = (await PdfViewer.create(container, doc))!;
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

describe("PdfViewer in place of an earlier version", () => {
  const done = () => ({ promise: Promise.resolve(), cancel() {}, isWorkerRendering: false }) as never;
  const pending = () => ({ promise: new Promise(() => {}), cancel() {}, isWorkerRendering: false }) as never;

  /** Three pages, each 100 high, with the preview scrolled halfway down the second one, at another zoom. */
  async function reading() {
    const { viewer, elements } = await open(vi.fn(done), 3);
    const container = elements[0]!.parentElement!.parentElement!;
    viewer.setScale(1.5);
    await settle();
    container.getBoundingClientRect = () => ({ top: 0, bottom: 100 }) as DOMRect;
    elements.forEach((el, i) => (el.getBoundingClientRect = () => ({ top: i * 100 - 150, bottom: i * 100 - 50, height: 100 }) as DOMRect));
    // jsdom lays nothing out.
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(100);
    vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
      return this.dataset.page ? (Number(this.dataset.page) - 1) * 100 : 0;
    });
    return { viewer, container };
  }

  it("opens at the same place and zoom, with the old pages in view until the new ones are drawn", async () => {
    const { viewer, container } = await reading();
    const old = container.querySelectorAll("canvas")[1]!;
    const next = (await PdfViewer.create(container, fakeDocument(vi.fn(pending), 4), { previous: () => viewer }))!;
    viewer.destroy();
    expect(container.scrollTop).toBe(150);
    expect([next.scale, next.fitWidth, next.pageCount]).toEqual([1.5, false, 4]);
    expect(container.querySelectorAll(".pdf-pages")).toHaveLength(1);
    expect(container.querySelectorAll(".pdf-page")[1]!.contains(old)).toBe(true);
    expect(old.width).toBeGreaterThan(0); // not released with the old viewer
  });

  it("goes to the end when the document has become shorter", async () => {
    const { viewer, container } = await reading();
    vi.spyOn(container, "scrollHeight", "get").mockReturnValue(100);
    await PdfViewer.create(container, fakeDocument(vi.fn(pending), 1), { previous: () => viewer });
    expect(container.scrollTop).toBe(100);
  });

  it("leaves the preview alone when it is no longer wanted", async () => {
    const { viewer, container } = await reading();
    const next = await PdfViewer.create(container, fakeDocument(vi.fn(pending), 1), { previous: () => viewer, wanted: () => false });
    expect(next).toBeNull();
    expect(container.querySelectorAll(".pdf-page")).toHaveLength(3);
  });
});
