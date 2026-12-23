// pdf.js page viewer tuned for WebKit, where the spike measured main-thread rendering at about
// twice Chromium's cost:
// - pages render in pdf.js's renderer worker (OffscreenCanvas) when the web view supports it, and
//   fall back to the main thread otherwise;
// - only pages near the viewport render, one at a time, visible pages first;
// - rendered pages stay cached (LRU), and on zoom the cached bitmap is stretched until the sharp
//   re-render replaces it, so pages never go blank.
import {
  getDocument,
  GlobalWorkerOptions,
  type PDFDocumentLoadingTask,
  type PDFDocumentProxy,
  type PDFPageProxy,
  type RenderTask,
} from "pdfjs-dist";
import rendererUrl from "pdfjs-dist/build/pdf.renderer.min.mjs?url";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { LruOrder } from "./lru";

GlobalWorkerOptions.workerSrc = workerUrl;
GlobalWorkerOptions.rendererSrc = rendererUrl;

export const MIN_SCALE = 0.25;
export const MAX_SCALE = 4;
/**
 * Rendered pages kept in memory. A Letter page at fit-width on a 2x laptop display is roughly
 * 2000 x 2600 px, about 20 MB of bitmap, so this caps page bitmaps around 250 MB.
 */
const MAX_CACHED_PAGES = 12;
const PAGE_GAP_PX = 12;

export interface OpenOptions {
  /** Render in pdf.js's renderer worker when supported (default), or force the main thread. */
  workerRendering?: boolean;
}

/** Release a document and its worker resources. */
export function closePdf(doc: PDFDocumentProxy): Promise<void> {
  return doc.loadingTask.destroy();
}

/**
 * Start loading a document. `destroy()` on the returned task releases it whether it is still
 * loading or already open, so callers that may go away mid-load should keep the task.
 */
export function loadPdf(data: Uint8Array, options: OpenOptions = {}): PDFDocumentLoadingTask {
  return getDocument({
    // pdf.js transfers the buffer to its worker; keep the caller's copy usable.
    data: data.slice(),
    enableXfa: false,
    disableWorkerRendering: options.workerRendering === false,
  });
}

export async function openPdf(data: Uint8Array, options: OpenOptions = {}): Promise<PDFDocumentProxy> {
  return loadPdf(data, options).promise;
}

/** A place in a document, for going back to it in a newer version of the same one. */
export interface PdfPlace {
  /** 1-based. */
  page: number;
  /** How far down that page the top of the preview is, as a share of its height. */
  offset: number;
  left: number;
  scale: number;
  fitWidth: boolean;
}

interface PageSlot {
  index: number;
  page: PDFPageProxy;
  width: number; // at scale 1, in CSS px
  height: number;
  element: HTMLDivElement;
  canvas: HTMLCanvasElement | null;
  renderedScale: number | null;
  /** Scale at which the last render failed; the pump won't retry until the scale changes. */
  failedScale: number | null;
  task: RenderTask | null;
  pending: Promise<number> | null;
}

export class PdfViewer {
  readonly pageCount: number;
  /** Resolves with the first page's render time once it is on screen; rejects if it can't render. */
  readonly firstRender: Promise<number>;

  #container: HTMLElement;
  #pagesEl: HTMLDivElement;
  #slots: PageSlot[];
  #scale = 1;
  #fitWidth = true;
  #visible = new Set<number>();
  #lru = new LruOrder<number>();
  #observer: IntersectionObserver;
  #resize: ResizeObserver;
  #listeners = new Set<() => void>();
  #pumping = false;
  #renders = 0;
  #workerRenders = 0;
  #destroyed = false;
  #resolveFirst!: (ms: number) => void;
  #rejectFirst!: (error: unknown) => void;

  private constructor(container: HTMLElement, slots: PageSlot[], pagesEl: HTMLDivElement) {
    this.#container = container;
    this.#slots = slots;
    this.#pagesEl = pagesEl;
    this.pageCount = slots.length;
    this.firstRender = new Promise((resolve, reject) => {
      this.#resolveFirst = resolve;
      this.#rejectFirst = reject;
    });
    // Callers that never await it (measurement runs) shouldn't see an unhandled rejection.
    this.firstRender.catch(() => {});

    this.#observer = new IntersectionObserver((entries) => this.#onIntersect(entries), {
      root: container,
      rootMargin: "50% 0px",
    });
    for (const slot of slots) this.#observer.observe(slot.element);

    let resizeTimer: ReturnType<typeof setTimeout> | undefined;
    this.#resize = new ResizeObserver(() => {
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => this.#fitWidth && this.#applyScale(this.#fitWidthScale()), 80);
    });
    this.#resize.observe(container);
  }

  /**
   * Show `doc` in `container`. In place of `previous`, an earlier version of the same document, it opens
   * at the same place and zoom, and the pages in view stay until the new ones are drawn. Resolves `null`,
   * and shows nothing, if it is no longer `wanted` once it could be shown.
   */
  static async create(
    container: HTMLElement,
    doc: PDFDocumentProxy,
    { previous, wanted = () => true }: { previous?: () => PdfViewer | null; wanted?: () => boolean } = {},
  ): Promise<PdfViewer | null> {
    const pages = await Promise.all(Array.from({ length: doc.numPages }, (_, i) => doc.getPage(i + 1)));
    if (!wanted()) return null;
    const before = previous?.();
    const pagesEl = document.createElement("div");
    pagesEl.className = "pdf-pages";
    const slots = pages.map((page, index): PageSlot => {
      const { width, height } = page.getViewport({ scale: 1 });
      const element = document.createElement("div");
      element.className = "pdf-page";
      element.dataset.page = String(index + 1);
      element.setAttribute("role", "img");
      element.setAttribute("aria-label", pageLabel(index, pages.length));
      pagesEl.append(element);
      return { index, page, width, height, element, canvas: null, renderedScale: null, failedScale: null, task: null, pending: null };
    });
    const place = before?.place;
    container.replaceChildren(pagesEl);
    const viewer = new PdfViewer(container, slots, pagesEl);
    if (before) viewer.#borrow(before);
    viewer.#fitWidth = place?.fitWidth ?? true;
    viewer.#applyScale(place && !place.fitWidth ? place.scale : viewer.#fitWidthScale());
    if (place) viewer.#goTo(place);
    return viewer;
  }

  get scale(): number {
    return this.#scale;
  }

  /** Share of page renders that ran in pdf.js's renderer worker rather than on the main thread. */
  get workerRenderShare(): number {
    return this.#renders ? this.#workerRenders / this.#renders : 0;
  }

  get fitWidth(): boolean {
    return this.#fitWidth;
  }

  /** The page at the top of the preview (1-based): the first one whose bottom edge is in view. */
  get currentPage(): number {
    const top = this.#container.getBoundingClientRect().top;
    const slot = this.#slots.find((s) => s.element.getBoundingClientRect().bottom > top + 1);
    return slot ? slot.index + 1 : this.pageCount;
  }

  get place(): PdfPlace {
    const page = this.currentPage;
    const { top } = this.#container.getBoundingClientRect();
    const box = this.#slots[page - 1]?.element.getBoundingClientRect();
    const offset = box && box.height > 0 ? (top - box.top) / box.height : 0;
    return { page, offset, left: this.#container.scrollLeft, scale: this.#scale, fitWidth: this.#fitWidth };
  }

  /** Subscribe to scale changes. Returns an unsubscribe function. */
  onChange(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  zoomBy(factor: number) {
    this.#fitWidth = false;
    this.#applyScale(this.#scale * factor);
  }

  setScale(scale: number) {
    this.#fitWidth = false;
    this.#applyScale(scale);
  }

  fitToWidth() {
    this.#fitWidth = true;
    this.#applyScale(this.#fitWidthScale());
  }

  scrollToPage(pageNumber: number) {
    const slot = this.#slots[pageNumber - 1];
    if (slot) this.#container.scrollTop = this.#topOf(slot) - PAGE_GAP_PX;
  }

  /** Render one page at the current scale now (cache hits return 0). Used by measurement runs. */
  renderPage(pageNumber: number): Promise<number> {
    const slot = this.#slots[pageNumber - 1];
    if (!slot) return Promise.reject(new RangeError(`no page ${pageNumber}`));
    return this.#render(slot);
  }

  /** Drop every cached bitmap so the next renders start cold. Used by measurement runs. */
  clearCache() {
    for (const slot of this.#slots) this.#evict(slot);
  }

  destroy() {
    this.#destroyed = true;
    this.#observer.disconnect();
    this.#resize.disconnect();
    for (const slot of this.#slots) {
      slot.task?.cancel();
      this.#evict(slot);
    }
    this.#listeners.clear();
    this.#pagesEl.remove();
  }

  /** How far down in the preview a page starts, wherever the preview itself is in the window. */
  #topOf({ element }: PageSlot): number {
    return element.getBoundingClientRect().top - this.#container.getBoundingClientRect().top + this.#container.scrollTop;
  }

  /** Scroll to `place`, or to the end if the document has become shorter than that. */
  #goTo({ page, offset, left }: PdfPlace) {
    const slot = this.#slots[page - 1];
    this.#container.scrollTop = slot ? this.#topOf(slot) + offset * slot.element.getBoundingClientRect().height : this.#container.scrollHeight;
    this.#container.scrollLeft = left;
  }

  /** Show what `previous` has drawn of the pages in view, until they are drawn anew. */
  #borrow(previous: PdfViewer) {
    for (const index of previous.#visible) {
      const [from, to] = [previous.#slots[index]!, this.#slots[index]];
      if (!to || !from.canvas || from.width !== to.width || from.height !== to.height) continue;
      to.canvas = from.canvas;
      to.element.append(from.canvas);
      from.canvas = null;
      from.renderedScale = null;
    }
  }

  #fitWidthScale(): number {
    const widest = Math.max(...this.#slots.map((s) => s.width), 1);
    const available = this.#container.clientWidth - 2 * PAGE_GAP_PX;
    return available > 0 ? available / widest : 1;
  }

  #applyScale(requested: number) {
    const scale = Math.min(MAX_SCALE, Math.max(MIN_SCALE, requested));
    const anchor = this.#container.scrollHeight > 0 ? this.#container.scrollTop / this.#container.scrollHeight : 0;
    const changed = Math.abs(scale - this.#scale) > 1e-3;
    this.#scale = scale;
    for (const slot of this.#slots) {
      slot.element.style.width = `${Math.floor(slot.width * scale)}px`;
      slot.element.style.height = `${Math.floor(slot.height * scale)}px`;
      if (changed && slot.task) slot.task.cancel();
    }
    this.#container.scrollTop = anchor * this.#container.scrollHeight;
    this.#listeners.forEach((listener) => listener());
    void this.#pump();
  }

  #onIntersect(entries: IntersectionObserverEntry[]) {
    for (const entry of entries) {
      const index = Number((entry.target as HTMLElement).dataset.page) - 1;
      if (entry.isIntersecting) this.#visible.add(index);
      else this.#visible.delete(index);
    }
    void this.#pump();
  }

  /** Render visible pages that are stale, one at a time, in page order. Failed pages wait for a new scale. */
  async #pump() {
    if (this.#pumping) return;
    this.#pumping = true;
    try {
      for (;;) {
        if (this.#destroyed) return;
        const next = [...this.#visible]
          .sort((a, b) => a - b)
          .map((i) => this.#slots[i]!)
          .find((slot) => slot.renderedScale !== this.#scale && slot.failedScale !== this.#scale);
        if (!next) return;
        await this.#render(next).catch(() => {});
      }
    } finally {
      this.#pumping = false;
    }
  }

  async #render(slot: PageSlot): Promise<number> {
    if (slot.renderedScale === this.#scale && slot.canvas) {
      this.#lru.touch(slot.index);
      return 0;
    }
    if (slot.pending) return slot.pending;
    const scale = this.#scale;
    const run = async () => {
      const started = performance.now();
      const viewport = slot.page.getViewport({ scale });
      const ratio = window.devicePixelRatio || 1;
      const canvas = document.createElement("canvas");
      canvas.width = Math.floor(viewport.width * ratio);
      canvas.height = Math.floor(viewport.height * ratio);
      const task = slot.page.render({
        canvas,
        viewport,
        transform: ratio === 1 ? undefined : [ratio, 0, 0, ratio, 0, 0],
      });
      slot.task = task;
      this.#renders++;
      if (task.isWorkerRendering) this.#workerRenders++;
      try {
        await task.promise;
      } catch (error) {
        // A render cancelled by a scale change is expected; the pump renders at the new scale.
        if (!isCancellation(error) && !this.#destroyed) this.#markFailed(slot, scale, error);
        throw error;
      } finally {
        slot.task = null;
      }
      if (this.#destroyed) return 0;
      if (slot.failedScale !== null) this.#markRecovered(slot);
      // Swap in the sharp render; until now the old bitmap (if any) was shown stretched.
      if (slot.canvas) releaseCanvas(slot.canvas);
      slot.element.append(canvas);
      slot.canvas = canvas;
      slot.renderedScale = scale;
      this.#lru.touch(slot.index);
      this.#evictOverflow();
      const ms = performance.now() - started;
      if (slot.index === 0 || this.#lru.size === 1) this.#resolveFirst(ms);
      return ms;
    };
    slot.pending = run().finally(() => (slot.pending = null));
    return slot.pending;
  }

  #markFailed(slot: PageSlot, scale: number, error: unknown) {
    slot.failedScale = scale;
    slot.element.setAttribute("aria-label", `${pageLabel(slot.index, this.pageCount)} (could not be rendered)`);
    if (slot.index === 0 || this.#lru.size === 0) this.#rejectFirst(error);
  }

  #markRecovered(slot: PageSlot) {
    slot.failedScale = null;
    slot.element.setAttribute("aria-label", pageLabel(slot.index, this.pageCount));
  }

  #evictOverflow() {
    for (const index of this.#lru.overflow(MAX_CACHED_PAGES, (i) => this.#visible.has(i))) {
      this.#evict(this.#slots[index]!);
    }
  }

  #evict(slot: PageSlot) {
    if (slot.canvas) releaseCanvas(slot.canvas);
    slot.canvas = null;
    slot.renderedScale = null;
    this.#lru.delete(slot.index);
  }
}

function pageLabel(index: number, count: number) {
  return `Page ${index + 1} of ${count}`;
}

function isCancellation(error: unknown) {
  return error instanceof Error && error.name === "RenderingCancelledException";
}

/** Free a canvas's bitmap now rather than at GC. Canvases handed to the renderer worker can't be resized. */
function releaseCanvas(canvas: HTMLCanvasElement) {
  try {
    canvas.width = 0;
  } catch {
    // transferred to OffscreenCanvas; removing it is enough
  }
  canvas.remove();
}
