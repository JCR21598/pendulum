// pdf.js page viewer tuned for WebKit, where the spike measured main-thread rendering at about
// twice Chromium's cost:
// - pages render in pdf.js's renderer worker (OffscreenCanvas) when the web view supports it, and
//   fall back to the main thread otherwise;
// - only pages near the viewport render, one at a time, pages in view first;
// - rendered pages stay cached up to PREVIEW_BUDGET_BYTES (least recently used go first), and on zoom
//   the cached bitmap is stretched until the sharp re-render replaces it, so pages never go blank;
// - fonts, character maps and image decoders come with the app (see vite.config.ts): nothing is downloaded.
import {
  getDocument,
  GlobalWorkerOptions,
  type PageViewport,
  type PDFDocumentLoadingTask,
  type PDFDocumentProxy,
  type PDFPageProxy,
  type RenderTask,
} from "pdfjs-dist";
import rendererUrl from "pdfjs-dist/build/pdf.renderer.min.mjs?url";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import type { PdfPlace } from "../../platform";
import { assetOptions } from "./assets";
import { ByteLru } from "./lru";

GlobalWorkerOptions.workerSrc = workerUrl;
GlobalWorkerOptions.rendererSrc = rendererUrl;

export const MIN_SCALE = 0.25;
export const MAX_SCALE = 4;
/**
 * The most that the bitmaps of rendered pages may take, 4 bytes a pixel. A Letter page at fit-width on a
 * 2x laptop display is about 20 MB, so this keeps a dozen of them. See docs/perf/README.md.
 */
export const PREVIEW_BUDGET_BYTES = 256 * 1024 * 1024;
/**
 * How the budget is shared out, so that a page on screen never has to go for another one: the pages near the
 * view get this share together, those of a newer version that is made ready as much again, and half of it stays
 * free for the page that is being drawn, while its old bitmap is still shown. One page gets half of it at most.
 * With many pages near the view, or at the highest zoom levels, they are therefore drawn less sharp than the
 * display could show.
 */
const NEAR_BYTES = PREVIEW_BUDGET_BYTES * 0.4;
const KEPT_BYTES = PREVIEW_BUDGET_BYTES - NEAR_BYTES / 2;
/** A bitmap with less than this share of the pixels it could have is drawn again. */
const TOO_BLURRY = 0.45;
/** With less than this share of the pixels it should have, drawing a page isn't worth it. */
const USELESS = 0.25;
const BYTES_PER_PIXEL = 4;
const PAGE_GAP_PX = 12;
const RESIZE_SETTLES_MS = 80;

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
    ...assetOptions(document.baseURI),
  });
}

export async function openPdf(data: Uint8Array, options: OpenOptions = {}): Promise<PDFDocumentProxy> {
  return loadPdf(data, options).promise;
}

/** What the preview shows, for going back to it in a newer version of the same document. */
interface Reading {
  /** 1-based. */
  page: number;
  /** How far down that page the top of the preview is, as a share of its height. */
  offset: number;
  left: number;
  scale: number;
  fitWidth: boolean;
}

/** A point on a page, as SyncTeX counts: in points from the top left corner. */
export interface PdfPoint {
  /** 1-based. */
  page: number;
  x: number;
  y: number;
}

export interface PageProblem {
  /** 1-based. */
  page: number;
  message: string;
}

interface PageSlot {
  index: number;
  page: PDFPageProxy;
  /** At scale 1, in CSS px. */
  viewport: PageViewport;
  element: HTMLDivElement;
  canvas: HTMLCanvasElement | null;
  /** What it was drawn at. Until it is drawn anew at the current scale, it is shown stretched. */
  renderedScale: number | null;
  /**
   * Scale at which the last render failed, and why; the pump won't retry until the scale changes. Without
   * enough memory it wasn't even tried, so then it is as soon as there is.
   */
  failed: { scale: number; message: string; tried: boolean } | null;
  /** How often it was drawn, and how long that took the last time. */
  draws: number;
  drawMs: number;
  task: RenderTask | null;
}

/** What the versions of a document in one preview share: the budget, and the turn to draw a page. */
class Shared {
  static readonly #of = new WeakMap<HTMLElement, Shared>();
  readonly viewers = new Set<PdfViewer>();
  #turn: Promise<unknown> = Promise.resolve();

  static in(container: HTMLElement): Shared {
    const shared = Shared.#of.get(container) ?? new Shared();
    Shared.#of.set(container, shared);
    return shared;
  }

  /** Draw something once nothing else is being drawn. */
  inTurn<T>(draw: () => Promise<T>): Promise<T> {
    const drawn = this.#turn.then(draw);
    this.#turn = drawn.catch(() => {});
    return drawn;
  }
}

export class PdfViewer {
  readonly pageCount: number;

  readonly #container: HTMLElement;
  readonly #pagesEl: HTMLDivElement;
  readonly #slots: PageSlot[];
  #scale = 1;
  #fitWidth = true;
  #page = 1;
  /** Pages in view or close to it, those in view first. */
  #near = new Set<number>();
  #inView: number[] = [];
  readonly #shared: Shared;
  /** Whether it is on screen or on its way there. If not, its bitmaps can go. */
  #wanted: () => boolean;
  readonly #cache = new ByteLru<number>();
  #mark: { place: PdfPlace; element: HTMLDivElement } | null = null;
  #resize: ResizeObserver | null = null;
  #resizeTimer: ReturnType<typeof setTimeout> | undefined;
  readonly #listeners = new Set<() => void>();
  #pumping: Promise<void> | null = null;
  #firstPageMs = 0;
  #renders = 0;
  #workerRenders = 0;
  #destroyed = false;

  private constructor(container: HTMLElement, pages: PDFPageProxy[], wanted: () => boolean) {
    this.#container = container;
    this.#wanted = wanted;
    this.#shared = Shared.in(container);
    this.#shared.viewers.add(this);
    this.pageCount = pages.length;
    this.#pagesEl = document.createElement("div");
    this.#pagesEl.className = "pdf-pages";
    this.#slots = pages.map((page, index) => {
      const element = document.createElement("div");
      element.className = "pdf-page";
      element.dataset.page = String(index + 1);
      element.setAttribute("role", "img");
      element.setAttribute("aria-label", pageLabel(index, pages.length));
      this.#pagesEl.append(element);
      const viewport = page.getViewport({ scale: 1 });
      return { index, page, viewport, element, canvas: null, renderedScale: null, failed: null, draws: 0, drawMs: 0, task: null };
    });
  }

  /**
   * Show `doc` in `container`, once its first page is drawn. In place of `previous`, an earlier version of the
   * same document, it opens at the same place and zoom, once all pages in view are drawn: what is on screen is
   * always of one version. Resolves `null`, and shows nothing, if it is no longer `wanted` once it could be
   * shown. Rejects, and leaves `previous` as it was, if it can't draw what that shows.
   */
  static async create(
    container: HTMLElement,
    doc: PDFDocumentProxy,
    { previous = () => null, wanted = () => true }: { previous?: () => PdfViewer | null; wanted?: () => boolean } = {},
  ): Promise<PdfViewer | null> {
    const pages = await Promise.all(Array.from({ length: doc.numPages }, (_, i) => doc.getPage(i + 1)));
    if (!wanted()) return null;
    const viewer = new PdfViewer(container, pages, wanted);
    try {
      // The reader can scroll and zoom meanwhile, so look again before each page.
      while (wanted()) {
        const next = viewer.#stage(previous());
        if (!next) return viewer.#show(previous());
        // The version on screen may be about to make do with less.
        if (!viewer.#hasRoom(next)) await previous()?.drawn();
        await viewer.#shared.inTurn(async () => {
          const page = wanted() && viewer.#stage(previous());
          const took = page ? await viewer.#draw(page) : 0;
          viewer.#firstPageMs ||= took;
        });
      }
    } catch (error) {
      // Without an earlier version, one with a page missing is better than none.
      if (wanted() && !previous()) return viewer.#show(null);
      viewer.destroy();
      if (!wanted()) return null;
      throw error;
    }
    viewer.destroy();
    return null;
  }

  get scale(): number {
    return this.#scale;
  }

  get fitWidth(): boolean {
    return this.#fitWidth;
  }

  /** The page at the top of the preview (1-based): the first one whose bottom edge is in view. */
  get currentPage(): number {
    return this.#page;
  }

  /** How long the first page shown took to draw. */
  get firstPageMs(): number {
    return this.#firstPageMs;
  }

  /** The first page in view that could not be drawn, and why. */
  get problem(): PageProblem | null {
    const slot = this.#inView.map((i) => this.#slots[i]!).find(({ failed }) => failed);
    return slot ? { page: slot.index + 1, message: slot.failed!.message } : null;
  }

  /** Share of page renders that ran in pdf.js's renderer worker rather than on the main thread. */
  get workerRenderShare(): number {
    return this.#renders ? this.#workerRenders / this.#renders : 0;
  }

  /** What the bitmaps of rendered pages take. */
  get cachedBytes(): number {
    return this.#cache.bytes;
  }

  /** The place `reveal` showed last, and whether it is in view. */
  get mark(): (PdfPlace & { inView: boolean }) | null {
    if (!this.#mark) return null;
    const view = this.#container.getBoundingClientRect();
    const box = this.#mark.element.getBoundingClientRect();
    return { ...this.#mark.place, inView: box.bottom > view.top && box.top < view.bottom && box.right > view.left && box.left < view.right };
  }

  get reading(): Reading {
    const { top } = this.#container.getBoundingClientRect();
    const box = this.#slots[this.#pageAt(top + 1)]?.element.getBoundingClientRect();
    const offset = box && box.height > 0 ? (top - box.top) / box.height : 0;
    return { page: this.#pageAt(top + 1) + 1, offset, left: this.#container.scrollLeft, scale: this.#scale, fitWidth: this.#fitWidth };
  }

  /** Subscribe to changes of the scale, the current page and its problem. Returns an unsubscribe function. */
  onChange(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  zoomBy(factor: number) {
    this.setScale(this.#scale * factor);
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
    if (!slot) return;
    this.#container.scrollTop = this.#topOf(slot.element) - PAGE_GAP_PX;
    this.#look();
  }

  /** Mark a place, and scroll to it unless it is in view. Returns whether there is such a page. */
  reveal(place: PdfPlace): boolean {
    const slot = this.#slots[place.page - 1];
    if (!slot) return false;
    const { viewport } = slot;
    const [left, , , top] = viewport.viewBox as [number, number, number, number];
    const corners = [
      viewport.convertToViewportPoint(left + place.x, top - place.y),
      viewport.convertToViewportPoint(left + place.x + place.width, top - place.y - place.height),
    ] as [number, number][];
    const [x0, x1] = corners.map(([x]) => (100 * x) / viewport.width).sort((a, b) => a - b) as [number, number];
    const [y0, y1] = corners.map(([, y]) => (100 * y) / viewport.height).sort((a, b) => a - b) as [number, number];
    this.#mark?.element.remove();
    const element = document.createElement("div");
    element.className = "pdf-mark";
    // In shares of the page, so it stays where it is when zooming.
    Object.assign(element.style, { left: `${x0}%`, top: `${y0}%`, width: `${x1 - x0}%`, height: `${y1 - y0}%` });
    slot.element.append(element);
    this.#mark = { place, element };

    const container = this.#container;
    const view = container.getBoundingClientRect();
    const box = element.getBoundingClientRect();
    if (box.top < view.top || box.bottom > view.bottom) {
      container.scrollTop = this.#topOf(element) - container.clientHeight / 3;
    }
    if (box.left < view.left || box.left > view.right - PAGE_GAP_PX) {
      container.scrollLeft += box.left - view.left - 2 * PAGE_GAP_PX;
    }
    this.#look();
    return true;
  }

  /** What is at a position in the window. `null` when that is on no page. */
  pointAt(clientX: number, clientY: number): PdfPoint | null {
    const slot = this.#slots[this.#pageAt(clientY)];
    if (!slot) return null;
    const box = slot.element.getBoundingClientRect();
    if (clientX < box.left || clientX > box.right || clientY < box.top || clientY > box.bottom) return null;
    const { viewport } = slot;
    const x = ((clientX - box.left) / box.width) * viewport.width;
    const y = ((clientY - box.top) / box.height) * viewport.height;
    const [pdfX, pdfY] = viewport.convertToPdfPoint(x, y) as [number, number];
    const [left, , , top] = viewport.viewBox as [number, number, number, number];
    return { page: slot.index + 1, x: pdfX - left, y: top - pdfY };
  }

  /** What is in the middle of the preview. */
  get middle(): PdfPoint | null {
    const view = this.#container.getBoundingClientRect();
    const box = this.#pagesEl.getBoundingClientRect();
    const x = (Math.max(view.left, box.left) + Math.min(view.right, box.right)) / 2;
    const y = (view.top + view.bottom) / 2;
    // Between two pages there is the end of the one above.
    return this.pointAt(x, y) ?? this.pointAt(x, y - 2 * PAGE_GAP_PX) ?? this.pointAt(x, y + 2 * PAGE_GAP_PX);
  }

  /** The text of a page, for automated checks. */
  async textOf(pageNumber: number): Promise<string> {
    const content = await this.#slots[pageNumber - 1]?.page.getTextContent();
    return (content?.items ?? []).map((item) => ("str" in item ? item.str + (item.hasEOL ? "\n" : "") : "")).join("");
  }

  /** The share of a page's pixels, as drawn, that aren't white, for automated checks. */
  inkOf(pageNumber: number): number {
    const from = this.#slots[pageNumber - 1]?.canvas;
    if (!from) return 0;
    const copy = document.createElement("canvas");
    copy.width = 300;
    copy.height = Math.max(1, Math.round((300 * from.height) / from.width));
    const context = copy.getContext("2d");
    if (!context) return 0;
    context.fillStyle = "#fff";
    context.fillRect(0, 0, copy.width, copy.height);
    context.drawImage(from, 0, 0, copy.width, copy.height);
    const { data } = context.getImageData(0, 0, copy.width, copy.height);
    let dark = 0;
    for (let i = 0; i < data.length; i += 4) if (Math.min(data[i]!, data[i + 1]!, data[i + 2]!) < 250) dark++;
    return dark / (data.length / 4);
  }

  /** Resolves once the pages in view are drawn, or can't be. */
  async drawn(): Promise<void> {
    this.#look();
    while (this.#pumping) await this.#pumping;
  }

  /**
   * Render one page at the current scale now. Resolves how long that took, also if it was on its way
   * already, or 0 if it was drawn. Used by measurement runs.
   */
  renderPage(pageNumber: number): Promise<number> {
    const slot = this.#slots[pageNumber - 1];
    if (!slot) return Promise.reject(new RangeError(`no page ${pageNumber}`));
    const { draws } = slot;
    return this.#shared.inTurn(async () => {
      await this.#draw(slot);
      return slot.draws === draws ? 0 : slot.drawMs;
    });
  }

  /** Drop every cached bitmap so the next renders start cold. Used by measurement runs. */
  clearCache() {
    for (const slot of this.#slots) this.#evict(slot);
  }

  destroy() {
    this.#destroyed = true;
    this.#container.removeEventListener("scroll", this.#look);
    this.#resize?.disconnect();
    clearTimeout(this.#resizeTimer);
    for (const slot of this.#slots) {
      slot.task?.cancel();
      this.#evict(slot);
    }
    this.#near.clear();
    this.#inView = [];
    this.#shared.viewers.delete(this);
    this.#listeners.clear();
    this.#mark = null;
    this.#pagesEl.remove();
  }

  /** Get ready to take the place of `previous`. Returns the next page to draw for that, if there is one. */
  #stage(previous: PdfViewer | null): PageSlot | undefined {
    const reading = previous?.reading;
    this.#fitWidth = reading?.fitWidth ?? true;
    this.#scale = clampScale(reading && !reading.fitWidth ? reading.scale : this.#fitWidthScale());
    const { inView, close } = this.#pagesAt(reading ?? { page: 1, offset: 0 });
    // The pages close to the view count too, so that each is drawn as it will stay.
    this.#near = new Set([...inView, ...close]);
    this.#inView = previous ? inView : inView.slice(0, 1);
    return this.#nextInView();
  }

  /** The pages that will be in view at `reading`, or close to it, at the current scale. As `#applyScale` lays them out. */
  #pagesAt({ page, offset }: Pick<Reading, "page" | "offset">) {
    const heights = this.#slots.map(({ viewport }) => Math.floor(viewport.height * this.#scale));
    const tops: number[] = [];
    let y = PAGE_GAP_PX;
    for (const height of heights) {
      tops.push(y);
      y += height + PAGE_GAP_PX;
    }
    const view = this.#container.clientHeight;
    const wanted = page <= heights.length ? tops[page - 1]! + offset * heights[page - 1]! : y;
    const top = Math.max(0, Math.min(wanted, y - view));
    const within = (margin: number) =>
      heights.flatMap((height, i) => (tops[i]! + height > top - margin && tops[i]! < top + view + margin ? [i] : []));
    const inView = within(0);
    return { inView, close: within(view / 2).filter((i) => !inView.includes(i)) };
  }

  /** Take the place of `previous`, which shows nothing from now on. */
  #show(previous: PdfViewer | null): this {
    const reading = previous?.reading;
    this.#wanted = () => true;
    if (previous) previous.#wanted = () => false;
    this.#container.replaceChildren(this.#pagesEl);
    this.#applyScale(reading && !reading.fitWidth ? reading.scale : this.#fitWidthScale(), reading);
    this.#container.addEventListener("scroll", this.#look, { passive: true });
    this.#resize = new ResizeObserver(() => {
      this.#look();
      clearTimeout(this.#resizeTimer);
      this.#resizeTimer = setTimeout(() => this.#fitWidth && this.#applyScale(this.#fitWidthScale()), RESIZE_SETTLES_MS);
    });
    this.#resize.observe(this.#container);
    return this;
  }

  /** How far down in the preview something starts, wherever the preview itself is in the window. */
  #topOf(element: HTMLElement): number {
    return element.getBoundingClientRect().top - this.#container.getBoundingClientRect().top + this.#container.scrollTop;
  }

  /** The index of the first page whose bottom edge is below `y` in the window, or else of the last one. */
  #pageAt(y: number): number {
    let [from, to] = [0, this.#slots.length - 1];
    while (from < to) {
      const middle = (from + to) >> 1;
      if (this.#slots[middle]!.element.getBoundingClientRect().bottom > y) to = middle;
      else from = middle + 1;
    }
    return from;
  }

  /** Scroll to `reading`, or to the end if the document has become shorter than that. */
  #goTo({ page, offset, left }: Reading) {
    const slot = this.#slots[page - 1];
    this.#container.scrollTop = slot
      ? this.#topOf(slot.element) + offset * slot.element.getBoundingClientRect().height
      : this.#container.scrollHeight;
    this.#container.scrollLeft = left;
  }

  #fitWidthScale(): number {
    const widest = Math.max(...this.#slots.map((s) => s.viewport.width), 1);
    const available = this.#container.clientWidth - 2 * PAGE_GAP_PX;
    return available > 0 ? available / widest : 1;
  }

  /** Zoom to `requested`, as far as that goes, and stay at `reading`: what is at the top, in the middle of the preview's width. */
  #applyScale(requested: number, reading = this.reading) {
    const scale = clampScale(requested);
    const changed = Math.abs(scale - this.#scale) > 1e-3;
    const half = this.#container.clientWidth / 2;
    const left = (reading.left + half - PAGE_GAP_PX) * (scale / reading.scale) + PAGE_GAP_PX - half;
    this.#scale = scale;
    for (const slot of this.#slots) {
      slot.element.style.width = `${Math.floor(slot.viewport.width * scale)}px`;
      slot.element.style.height = `${Math.floor(slot.viewport.height * scale)}px`;
      if (changed && slot.task) slot.task.cancel();
    }
    this.#goTo({ ...reading, left });
    this.#look();
    this.#tell();
  }

  #tell() {
    this.#listeners.forEach((listener) => listener());
  }

  /** See which pages are near the view now, and draw what is missing of them. */
  readonly #look = () => {
    if (this.#destroyed) return;
    const view = this.#container.getBoundingClientRect();
    const margin = view.height / 2;
    const inView: number[] = [];
    const close: number[] = [];
    for (let i = this.#pageAt(view.top - margin); i < this.#slots.length; i++) {
      const { top, bottom } = this.#slots[i]!.element.getBoundingClientRect();
      if (top >= view.bottom + margin) break;
      (bottom > view.top && top < view.bottom ? inView : close).push(i);
    }
    this.#near = new Set([...inView, ...close]);
    const before = this.problem;
    this.#inView = inView;
    const page = this.#pageAt(view.top + 1) + 1;
    if (page !== this.#page || this.problem?.page !== before?.page) {
      this.#page = page;
      this.#tell();
    }
    if (!this.#pumping && this.#next()) {
      this.#pumping = this.#pump().finally(() => (this.#pumping = null));
    }
  };

  /** The next page near the view to draw, if one isn't as it should be. Failed pages wait for a new scale. */
  #next(): PageSlot | undefined {
    if (this.#destroyed || !this.#wanted()) return undefined;
    // Those out of view have to do with the room there is.
    return this.#nextInView() ?? this.#stale(this.#near).find((slot) => this.#hasRoom(slot));
  }

  /** The next page in view to draw. If there isn't room for one, first those that take more than they should. */
  #nextInView(): PageSlot | undefined {
    const stale = this.#stale(this.#inView);
    return stale.find((slot) => this.#room(slot) >= this.#bytesFor(slot, this.#limit)) ?? stale[0];
  }

  #stale(pages: Iterable<number>): PageSlot[] {
    const canTry = (slot: PageSlot) => slot.failed?.scale !== this.#scale || (!slot.failed.tried && this.#hasRoom(slot));
    return [...pages].map((i) => this.#slots[i]!).filter((slot) => canTry(slot) && !this.#isDrawn(slot));
  }

  /** What a page's bitmap takes at most, for how many pages are near the view. In steps, so that it seldom changes. */
  get #limit(): number {
    return NEAR_BYTES / 2 ** Math.ceil(Math.log2(Math.max(2, this.#near.size)));
  }

  /** The size of a page's bitmap at the current scale: as sharp as the display shows, in `most` bytes. */
  #sizeFor({ viewport }: PageSlot, most: number) {
    const pixels = Math.floor(most / BYTES_PER_PIXEL);
    const [width, height] = [viewport.width * this.#scale, viewport.height * this.#scale];
    const ratio = Math.min(window.devicePixelRatio || 1, Math.sqrt(pixels / (width * height)));
    const columns = Math.min(pixels, Math.max(1, Math.floor(width * ratio)));
    const rows = Math.min(Math.floor(pixels / columns), Math.max(1, Math.floor(height * ratio)));
    return { columns, rows, ratio };
  }

  #bytesFor(slot: PageSlot, most: number): number {
    if (most < BYTES_PER_PIXEL) return 0;
    const { columns, rows } = this.#sizeFor(slot, most);
    return columns * rows * BYTES_PER_PIXEL;
  }

  /** Whether a bitmap has to stay for drawing another page: one near the view, or in view if the other is too. */
  #keeps(index: number, forInView: boolean): boolean {
    return this.#wanted() && (forInView ? this.#inView.includes(index) : this.#near.has(index));
  }

  /** What there is for a page's bitmap once those of any version that needn't stay are gone, and its own. */
  #room(slot: PageSlot): number {
    let room = KEPT_BYTES;
    for (const viewer of this.#shared.viewers) {
      for (const index of viewer.#near) {
        const other = viewer.#slots[index]!;
        if (other !== slot && viewer.#keeps(index, this.#inView.includes(slot.index))) room -= viewer.#cache.bytesOf(index) ?? 0;
      }
    }
    return room;
  }

  #hasRoom(slot: PageSlot): boolean {
    return this.#room(slot) >= USELESS * this.#bytesFor(slot, this.#limit);
  }

  /** Whether a page is drawn at the current scale, not larger than it may be, and as sharp as there is room for. */
  #isDrawn(slot: PageSlot): boolean {
    if (!slot.canvas || slot.renderedScale !== this.#scale) return false;
    const bytes = bytesOf(slot.canvas);
    return bytes <= this.#limit && bytes >= TOO_BLURRY * this.#bytesFor(slot, Math.min(this.#limit, this.#room(slot)));
  }

  /** Render pages near the view that are stale, one at a time. */
  async #pump() {
    while (this.#next()) {
      await this.#shared.inTurn(async () => {
        const next = this.#next();
        if (next) await this.#draw(next).catch(() => {});
      });
    }
  }

  /** Render a page at the current scale, unless it is drawn already. Only one at a time: see `Shared`. */
  async #draw(slot: PageSlot): Promise<number> {
    if (this.#destroyed) return 0;
    if (slot.canvas && this.#isDrawn(slot)) {
      this.#cache.touch(slot.index, bytesOf(slot.canvas));
      return 0;
    }
    const started = performance.now();
    const scale = this.#scale;
    let canvas: HTMLCanvasElement | null = null;
    try {
      if (!this.#hasRoom(slot)) throw new Error("There is too little memory for it.");
      const { columns, rows, ratio } = this.#sizeFor(slot, Math.min(this.#limit, this.#room(slot)));
      this.#makeRoom(columns * rows * BYTES_PER_PIXEL, slot);
      canvas = document.createElement("canvas");
      canvas.width = columns;
      canvas.height = rows;
      const task = slot.page.render({
        canvas,
        viewport: slot.page.getViewport({ scale }),
        transform: ratio === 1 ? undefined : [ratio, 0, 0, ratio, 0, 0],
      });
      slot.task = task;
      this.#renders++;
      if (task.isWorkerRendering) this.#workerRenders++;
      await task.promise;
    } catch (error) {
      if (canvas) releaseCanvas(canvas);
      // A render cancelled by a scale change is expected; the pump renders at the new scale.
      if (!isCancellation(error) && !this.#destroyed) this.#setFailed(slot, { scale, message: messageOf(error), tried: canvas !== null });
      throw error;
    } finally {
      slot.task = null;
    }
    if (this.#destroyed) {
      releaseCanvas(canvas);
      return 0;
    }
    if (slot.failed) this.#setFailed(slot, null);
    // Swap in the sharp render; until now the old bitmap (if any) was shown stretched.
    if (slot.canvas) releaseCanvas(slot.canvas);
    slot.element.prepend(canvas);
    slot.canvas = canvas;
    slot.renderedScale = scale;
    this.#cache.touch(slot.index, bytesOf(canvas));
    slot.draws++;
    slot.drawMs = performance.now() - started;
    return slot.drawMs;
  }

  #setFailed(slot: PageSlot, failed: PageSlot["failed"]) {
    slot.failed = failed;
    const label = pageLabel(slot.index, this.pageCount);
    slot.element.setAttribute("aria-label", failed ? `${label} (could not be drawn)` : label);
    if (failed) slot.element.dataset.problem = "This page could not be drawn.";
    else delete slot.element.dataset.problem;
    if (this.#inView.includes(slot.index)) this.#tell();
  }

  /**
   * Make room for a bitmap of `bytes` in place of that of `slot`, which stays until then. First go the least
   * recently used pages of any version that aren't near the view, then, for a page in view, those out of it.
   */
  #makeRoom(bytes: number, slot: PageSlot) {
    const viewers = [...this.#shared.viewers];
    for (const forInView of this.#inView.includes(slot.index) ? [false, true] : [false]) {
      for (const viewer of viewers) {
        const kept = viewers.reduce((sum, each) => sum + each.#cache.bytes, 0) - (this.#cache.bytesOf(slot.index) ?? 0);
        const stays = (index: number) => viewer.#keeps(index, forInView) || viewer.#slots[index] === slot;
        for (const index of viewer.#cache.overflow(viewer.#cache.bytes - (kept + bytes - KEPT_BYTES), stays)) viewer.#evict(viewer.#slots[index]!);
      }
    }
  }

  #evict(slot: PageSlot) {
    if (slot.canvas) releaseCanvas(slot.canvas);
    slot.canvas = null;
    slot.renderedScale = null;
    this.#cache.delete(slot.index);
    slot.page.cleanup(); // its images and drawing commands
  }
}

function clampScale(scale: number) {
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale));
}

function pageLabel(index: number, count: number) {
  return `Page ${index + 1} of ${count}`;
}

function messageOf(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function isCancellation(error: unknown) {
  return error instanceof Error && error.name === "RenderingCancelledException";
}

/** What a canvas's bitmap takes. */
function bytesOf(canvas: HTMLCanvasElement) {
  return canvas.width * canvas.height * BYTES_PER_PIXEL;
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
