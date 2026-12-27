// The real viewer driven by fake pdf.js pages, in a preview laid out as a web view would.
// `offline.test.ts` renders real PDFs.
import type { PDFDocumentProxy, RenderTask } from "pdfjs-dist";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { layOutPreviews, PREVIEW } from "../../test/pdfLayout";
import type { PdfViewer as Viewer } from "./viewer";

vi.mock("pdfjs-dist", () => ({ getDocument: vi.fn(), GlobalWorkerOptions: {} }));
vi.mock("pdfjs-dist/build/pdf.renderer.min.mjs?url", () => ({ default: "renderer.js" }));
vi.mock("pdfjs-dist/build/pdf.worker.min.mjs?url", () => ({ default: "worker.js" }));

const { MAX_SCALE, PdfViewer, PREVIEW_BUDGET_BYTES } = await import("./viewer");

/** Fits pages 612 wide at scale 1. */
const FIT = { width: 612 + 24, height: 600 };
let size: { width: number; height: number };
let container: HTMLElement;
const resizes = new Set<() => void>();

class ResizeObserverFake {
  constructor(private readonly callback: () => void) {}
  observe = () => void resizes.add(this.callback);
  disconnect = () => void resizes.delete(this.callback);
}

beforeEach(() => {
  size = { ...FIT };
  layOutPreviews(size);
  vi.stubGlobal("ResizeObserver", ResizeObserverFake);
  container = document.createElement("div");
  container.className = "pdf-scroll";
  document.body.replaceChildren(container);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  resizes.clear();
});

type Render = (page: number) => Promise<unknown>;

/** A document of Letter pages. `render` draws them; a cancelled one rejects as pdf.js has it. */
function fakeDocument(pages: number, render: Render = async () => {}, viewBox = [0, 0, 612, 792]) {
  const [left, bottom, right, top] = viewBox as [number, number, number, number];
  const renders: number[] = [];
  const cleanup = vi.fn();
  const getPage = async (number: number) => ({
    getViewport: ({ scale }: { scale: number }) => ({
      width: (right - left) * scale,
      height: (top - bottom) * scale,
      viewBox,
      convertToViewportPoint: (x: number, y: number) => [(x - left) * scale, (top - y) * scale],
      convertToPdfPoint: (x: number, y: number) => [left + x / scale, top - y / scale],
    }),
    render: (): RenderTask => {
      renders.push(number);
      let cancel!: () => void;
      const cancelled = new Promise((_, reject) => {
        cancel = () => reject(Object.assign(new Error("Rendering cancelled"), { name: "RenderingCancelledException" }));
      });
      return { promise: Promise.race([render(number), cancelled]), cancel, isWorkerRendering: false } as unknown as RenderTask;
    },
    cleanup,
  });
  return { doc: { numPages: pages, getPage } as unknown as PDFDocumentProxy, renders, cleanup };
}

const never = () => new Promise(() => {});
const open = async (doc: PDFDocumentProxy, options?: Parameters<typeof PdfViewer.create>[2]) => (await PdfViewer.create(container, doc, options))!;
const pages = () => [...container.querySelectorAll<HTMLElement>(".pdf-page")];
const drawnPages = () => pages().flatMap((page, i) => (page.querySelector("canvas") ? [i + 1] : []));
const scrollBy = (by: number) => {
  container.scrollTop += by;
  container.dispatchEvent(new Event("scroll"));
};
const reading = ({ reading: { page, offset, scale, fitWidth } }: Viewer) => ({ page, offset: Math.round(offset * 1000) / 1000, scale, fitWidth });

describe("PdfViewer", () => {
  it("opens at the first page in the width of the preview, and draws only the pages near it", async () => {
    const { doc, renders } = fakeDocument(20);
    const viewer = await open(doc);
    expect([viewer.pageCount, viewer.currentPage, viewer.scale, viewer.fitWidth]).toEqual([20, 1, 1, true]);
    await viewer.drawn();
    expect(renders).toEqual([1, 2]);
    viewer.scrollToPage(10);
    await viewer.drawn();
    expect(viewer.currentPage).toBe(10);
    expect(renders).toEqual([1, 2, 10, 9, 11]);
  });

  it("tells which page is at the top while scrolling", async () => {
    const viewer = await open(fakeDocument(3).doc);
    const told: number[] = [];
    viewer.onChange(() => told.push(viewer.currentPage));
    scrollBy(790);
    expect(told).toEqual([]);
    scrollBy(20); // past the bottom of page 1
    scrollBy(-20);
    expect(told).toEqual([2, 1]);
    viewer.scrollToPage(3);
    expect(viewer.currentPage).toBe(3);
  });

  it("stays at the same line when zooming, as far as zooming goes", async () => {
    const viewer = await open(fakeDocument(20).doc);
    viewer.scrollToPage(8);
    scrollBy(300);
    const before = reading(viewer);
    viewer.zoomBy(1.5);
    expect(reading(viewer)).toEqual({ ...before, scale: 1.5, fitWidth: false });
    // The middle of the page's width is still in the middle.
    expect(container.scrollLeft).toBeCloseTo((612 * 1.5 + 24 - size.width) / 2, 0);
    viewer.zoomBy(100);
    expect(viewer.scale).toBe(MAX_SCALE);
    viewer.fitToWidth();
    expect(reading(viewer)).toEqual(before);
  });

  it("follows the preview's width, and stops with the viewer", async () => {
    vi.useFakeTimers();
    const viewer = await open(fakeDocument(3).doc);
    const resize = (width: number) => {
      size.width = width;
      for (const callback of resizes) callback();
    };
    resize(2 * 612 + 24);
    resize(612 / 2 + 24);
    expect(viewer.scale).toBe(1);
    vi.advanceTimersByTime(100);
    expect(viewer.scale).toBe(0.5);
    viewer.setScale(2);
    resize(612 + 24);
    vi.advanceTimersByTime(100);
    expect(viewer.scale).toBe(2);

    viewer.fitToWidth();
    resize(2 * 612 + 24);
    viewer.destroy();
    expect(resizes.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("PdfViewer render failures", () => {
  const broken = async () => {
    throw new Error("broken font");
  };

  it("stops retrying a page that keeps failing, says so, and shows the others", async () => {
    const { doc, renders } = fakeDocument(2, (page) => (page === 1 ? broken() : Promise.resolve()));
    const viewer = await open(doc);
    await viewer.drawn();
    expect(renders).toEqual([1, 2]);
    expect(viewer.problem).toEqual({ page: 1, message: "broken font" });
    expect(pages()[0]!.getAttribute("aria-label")).toMatch(/could not be drawn/);
    expect(pages()[0]!.dataset.problem).toBe("This page could not be drawn.");
    expect(drawnPages()).toEqual([2]);
    viewer.scrollToPage(2);
    expect(viewer.problem).toBeNull();
  });

  it("tries a failed page once more at a new zoom level", async () => {
    let fail = true;
    const { doc, renders } = fakeDocument(1, () => (fail ? broken() : Promise.resolve()));
    const viewer = await open(doc);
    fail = false;
    viewer.zoomBy(2);
    await viewer.drawn();
    expect(renders).toEqual([1, 1]);
    expect(viewer.problem).toBeNull();
    expect(pages()[0]!.dataset.problem).toBeUndefined();
  });

  it("re-renders after a render cancelled by zooming, including back at the old scale", async () => {
    const { doc, renders } = fakeDocument(1, () => (renders.length === 2 || renders.length === 3 ? never() : Promise.resolve()));
    const viewer = await open(doc);
    viewer.zoomBy(2);
    viewer.zoomBy(1.5); // cancels that render
    await vi.waitFor(() => expect(renders).toHaveLength(3));
    viewer.setScale(2); // and that one
    await viewer.drawn();
    expect(renders).toHaveLength(4);
    expect(drawnPages()).toEqual([1]);
  });
});

describe("PdfViewer in place of an earlier version", () => {
  /** Halfway down the second page, at another zoom. */
  async function reader() {
    const viewer = await open(fakeDocument(3).doc);
    viewer.setScale(1.5);
    viewer.scrollToPage(2);
    scrollBy(400);
    await viewer.drawn();
    return viewer;
  }

  it("opens at the same place and zoom, and stays out of view until all pages in view are drawn", async () => {
    const old = await reader();
    const before = reading(old);
    expect(before).toMatchObject({ page: 2, scale: 1.5, fitWidth: false });
    const [shown] = container.children;
    const draws = new Map<number, () => void>();
    const { doc, renders } = fakeDocument(4, (page) => new Promise<void>((resolve) => draws.set(page, resolve)));
    const opening = open(doc, { previous: () => old });
    await vi.waitFor(() => expect(renders).toEqual([2]));
    old.scrollToPage(2);
    scrollBy(792 * 1.5 - 300); // now the third page is in view too
    const later = reading(old);
    draws.get(2)!();
    await vi.waitFor(() => expect(renders).toEqual([2, 3]));
    expect([...container.children]).toEqual([shown]);
    draws.get(3)!();
    const viewer = await opening;
    old.destroy();
    expect(reading(viewer)).toEqual(later);
    expect(viewer.pageCount).toBe(4);
    expect(container.querySelectorAll(".pdf-pages")).toHaveLength(1);
    expect(drawnPages()).toEqual([2, 3]);
  });

  it("isn't shown when any page in view can't be drawn, not only the first", async () => {
    const old = await reader();
    old.scrollToPage(2);
    scrollBy(792 * 1.5 - 300);
    await old.drawn();
    const canvases = [...container.querySelectorAll("canvas")];
    const broken = fakeDocument(3, (page) => (page === 3 ? Promise.reject(new Error("broken font")) : Promise.resolve()));
    await expect(open(broken.doc, { previous: () => old })).rejects.toThrow("broken font");
    expect([...container.querySelectorAll("canvas")]).toEqual(canvases);
    expect(old.problem).toBeNull();
  });

  it("goes to where the reader is by the time it is there", async () => {
    const old = await reader();
    let draw!: () => void;
    let drawing = 0;
    const { doc } = fakeDocument(3, () => (drawing++ ? Promise.resolve() : new Promise<void>((resolve) => (draw = resolve))));
    const opening = open(doc, { previous: () => old });
    await vi.waitFor(() => expect(draw).toBeDefined());
    old.scrollToPage(1);
    old.fitToWidth();
    draw();
    expect(reading(await opening)).toMatchObject({ page: 1, scale: 1, fitWidth: true });
  });

  it("goes to the end when the document has become shorter", async () => {
    const old = await reader();
    old.scrollToPage(3);
    await open(fakeDocument(1).doc, { previous: () => old });
    expect(container.scrollTop).toBe(1.5 * 792 + 24 - size.height);
  });

  it("leaves the preview alone when it is no longer wanted, or can't be drawn", async () => {
    const old = await reader();
    const shown = [...container.children];
    let wanted = true;
    const late = fakeDocument(3, async () => void (wanted = false));
    expect(await PdfViewer.create(container, late.doc, { previous: () => old, wanted: () => wanted })).toBeNull();
    expect(late.cleanup).toHaveBeenCalled();

    const broken = fakeDocument(3, () => Promise.reject(new Error("broken font")));
    await expect(open(broken.doc, { previous: () => old })).rejects.toThrow("broken font");
    expect([...container.children]).toEqual(shown);
    expect(drawnPages()).toContain(2);
    old.scrollToPage(1); // it still works
    await old.drawn();
    expect(old.currentPage).toBe(1);
  });
});

describe("PdfViewer problems", () => {
  it("tells about any page in view that can't be drawn", async () => {
    const viewer = await open(fakeDocument(4, (page) => (page === 2 ? Promise.reject(new Error("bad image")) : Promise.resolve())).doc);
    await viewer.drawn();
    const heard = vi.fn();
    viewer.onChange(heard);
    expect(viewer.problem).toBeNull(); // the second page is below the view
    scrollBy(400);
    expect(viewer.currentPage).toBe(1);
    expect(viewer.problem).toEqual({ page: 2, message: "bad image" });
    expect(heard).toHaveBeenCalled();
  });

  it("has nothing to mark on a page that isn't there", async () => {
    const viewer = await open(fakeDocument(3).doc);
    expect(viewer.reveal({ page: 4, x: 0, y: 0, width: 10, height: 10 })).toBe(false);
    expect(viewer.mark).toBeNull();
  });
});

describe("PdfViewer memory", () => {
  /** Every canvas made, to see what bitmaps are kept. */
  function countBitmaps() {
    const canvases: HTMLCanvasElement[] = [];
    const create = document.createElement.bind(document);
    vi.spyOn(document, "createElement").mockImplementation((name: string) => {
      const element = create(name);
      if (element instanceof HTMLCanvasElement) canvases.push(element);
      return element;
    });
    return () => canvases.reduce((sum, { width, height }) => sum + width * height * 4, 0);
  }

  it("keeps rendered pages within the budget at every zoom level, and those in view always", async () => {
    vi.stubGlobal("devicePixelRatio", 2);
    const bitmaps = countBitmaps();
    let most = 0;
    // Also while pages are being drawn, with the old bitmaps still there.
    const look = async () => void (most = Math.max(most, bitmaps()));
    const viewer = await open(fakeDocument(40, look).doc);
    for (const scale of [0.25, 1, 2, 4, 1, 0.25, 4, 1.63, 1.96]) {
      viewer.setScale(scale);
      for (let page = 1; page <= viewer.pageCount; page++) {
        viewer.scrollToPage(page);
        await viewer.drawn();
        await look();
        expect(drawnPages()).toContain(viewer.currentPage);
      }
      expect(bitmaps()).toBe(viewer.cachedBytes);
    }
    expect(most).toBeLessThanOrEqual(PREVIEW_BUDGET_BYTES);
    expect(most).toBeGreaterThan(PREVIEW_BUDGET_BYTES / 2); // it is put to use
  });

  it("stays within the budget when more pages come into view, and while a new version is made ready", async () => {
    vi.stubGlobal("devicePixelRatio", 2);
    const bitmaps = countBitmaps();
    let most = 0;
    const look = async () => void (most = Math.max(most, bitmaps()));
    const wide = [0, 0, 2000, 500];
    Object.assign(size, { width: 2024, height: 600 });
    let viewer = await open(fakeDocument(40, look, wide).doc);
    for (const height of [600, 3000, 5000, 600, 5000]) {
      size.height = height;
      for (const callback of [...resizes]) callback();
      await viewer.drawn();
      await look();
      expect(bitmaps()).toBe(viewer.cachedBytes);
      const next = await open(fakeDocument(40, look, wide).doc, { previous: () => viewer });
      await look();
      viewer.destroy();
      viewer = next;
      await viewer.drawn();
      expect(viewer.problem).toBeNull();
    }
    expect(most).toBeLessThanOrEqual(PREVIEW_BUDGET_BYTES);
    // No page in view is left out for it.
    expect(drawnPages().length).toBeGreaterThanOrEqual(5000 / 512);
  });

  it("releases everything of the versions it replaces, over many reloads and resizes", async () => {
    const bitmaps = countBitmaps();
    const [added, removed] = [vi.spyOn(container, "addEventListener"), vi.spyOn(container, "removeEventListener")];
    let viewer = await open(fakeDocument(10).doc);
    await viewer.drawn();
    const once = bitmaps();
    for (let run = 0; run < 50; run++) {
      const next = await open(fakeDocument(10).doc, { previous: () => viewer });
      viewer.destroy();
      viewer = next;
      size.width = 612 + 24 + (run % 2);
      for (const callback of [...resizes]) callback();
      await viewer.drawn();
    }
    expect(bitmaps()).toBe(once);
    expect(resizes.size).toBe(1);
    expect(added.mock.calls.length - removed.mock.calls.length).toBe(1);
    expect(container.querySelectorAll("canvas").length).toBe(drawnPages().length);
    viewer.destroy();
    expect([bitmaps(), viewer.cachedBytes, resizes.size, container.childElementCount]).toEqual([0, 0, 0, 0]);
    expect(added.mock.calls.length).toBe(removed.mock.calls.length);
  });

  it("releases a page that was being drawn when it was closed", async () => {
    const bitmaps = countBitmaps();
    const viewer = await open(fakeDocument(2, (page) => (page === 1 ? Promise.resolve() : never())).doc);
    viewer.destroy();
    await vi.waitFor(() => expect(bitmaps()).toBe(0));
  });
});

describe("PdfViewer places", () => {
  const place = { page: 5, x: 100, y: 300, width: 400, height: 12 };

  it("scrolls to a place and marks it, but stays put when it is in view already", async () => {
    const viewer = await open(fakeDocument(10).doc);
    expect(viewer.mark).toBeNull();
    viewer.reveal(place);
    expect(viewer.currentPage).toBe(5);
    expect(viewer.mark).toEqual({ ...place, inView: true });
    const mark = container.querySelector(".pdf-mark")!;
    expect(mark.parentElement).toBe(pages()[4]);
    expect(mark.getBoundingClientRect().top).toBeCloseTo(PREVIEW.top + size.height / 3);

    const at = container.scrollTop;
    viewer.reveal({ ...place, y: 340 });
    expect(container.scrollTop).toBe(at);
    expect(container.querySelectorAll(".pdf-mark")).toHaveLength(1);
    viewer.scrollToPage(1);
    expect(viewer.mark!.inView).toBe(false);
    viewer.reveal({ ...place, page: 11 }); // there is no such page
    expect(viewer.mark!.page).toBe(5);
  });

  it("scrolls sideways to a place in a page that is zoomed in", async () => {
    const viewer = await open(fakeDocument(10).doc);
    viewer.setScale(4);
    viewer.reveal({ ...place, x: 50 });
    expect(viewer.mark!.inView).toBe(true);
    expect(container.scrollLeft).toBeLessThan(4 * 50 + 12);
  });

  it("tells the point under the pointer and in the middle, also of a page that starts elsewhere", async () => {
    const viewer = await open(fakeDocument(10, undefined, [20, 30, 632, 822]).doc);
    viewer.setScale(2);
    viewer.reveal(place);
    const box = container.querySelector(".pdf-mark")!.getBoundingClientRect();
    const point = viewer.pointAt(box.left, box.top)!;
    expect([point.page, Math.round(point.x), Math.round(point.y)]).toEqual([5, 100, 300]);
    expect(viewer.pointAt(PREVIEW.left - 5000, box.top)).toBeNull();
    expect(viewer.middle).toMatchObject({ page: 5 });

    viewer.scrollToPage(6);
    scrollBy(-300); // the gap between the pages is in the middle
    expect(viewer.middle).toMatchObject({ page: 5 });
  });
});
