// jsdom lays nothing out. This gives the PDF preview the sizes and positions a web view would, from the
// sizes the viewer sets and how far it is scrolled.
import { vi } from "vitest";

const GAP = 12;
/** The preview's place in the window: below a header, right of the other panes. */
export const PREVIEW = { left: 500, top: 80 };

const px = (value: string) => Number.parseFloat(value) || 0;

/** Lay out every `.pdf-scroll` as `size`, which a test can change. Undone by `vi.restoreAllMocks()`. */
export function layOutPreviews(size: { width: number; height: number }) {
  const rect = (left: number, top: number, width: number, height: number) =>
    ({ left, top, width, height, right: left + width, bottom: top + height }) as DOMRect;

  const boxOf = (element: HTMLElement): DOMRect => {
    if (element.classList.contains("pdf-scroll")) return rect(PREVIEW.left, PREVIEW.top, size.width, size.height);
    const parent = element.parentElement;
    if (element.classList.contains("pdf-mark") && parent) {
      const page = boxOf(parent);
      const share = (value: string, of: number) => (px(value) / 100) * of;
      const { left, top, width, height } = element.style;
      return rect(page.left + share(left, page.width), page.top + share(top, page.height), share(width, page.width), share(height, page.height));
    }
    const container = element.closest<HTMLElement>(".pdf-scroll");
    const list = element.closest<HTMLElement>(".pdf-pages");
    if (!container || !list) return rect(0, 0, 0, 0);
    const pages = [...list.children] as HTMLElement[];
    const widest = Math.max(size.width, ...pages.map((page) => px(page.style.width) + 2 * GAP));
    const [x, y] = [PREVIEW.left - container.scrollLeft, PREVIEW.top - container.scrollTop];
    if (element === list) return rect(x, y, widest, pages.reduce((sum, page) => sum + px(page.style.height) + GAP, GAP));
    const before = pages.slice(0, pages.indexOf(element));
    const [width, height] = [px(element.style.width), px(element.style.height)];
    return rect(x + (widest - width) / 2, y + before.reduce((sum, page) => sum + px(page.style.height) + GAP, GAP), width, height);
  };

  vi.spyOn(Element.prototype as HTMLElement, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return boxOf(this);
  });
  const preview = (element: HTMLElement) => element.classList.contains("pdf-scroll");
  vi.spyOn(Element.prototype as HTMLElement, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
    return preview(this) ? size.width : 0;
  });
  vi.spyOn(Element.prototype as HTMLElement, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
    return preview(this) ? size.height : 0;
  });
  // A web view stops at the end of what there is to scroll.
  for (const [property, side] of [["scrollTop", "height"], ["scrollLeft", "width"]] as const) {
    const values = new WeakMap<HTMLElement, number>();
    vi.spyOn(Element.prototype as HTMLElement, property, "get").mockImplementation(function (this: HTMLElement) {
      return values.get(this) ?? 0;
    });
    vi.spyOn(Element.prototype as HTMLElement, property, "set").mockImplementation(function (this: HTMLElement, value: number) {
      const list = this.querySelector<HTMLElement>(".pdf-pages");
      const most = list ? boxOf(list)[side] - size[side] : 0;
      values.set(this, Math.max(0, Math.min(most, value)));
    });
  }
  vi.spyOn(Element.prototype as HTMLElement, "scrollHeight", "get").mockImplementation(function (this: HTMLElement) {
    const list = this.querySelector<HTMLElement>(".pdf-pages");
    return list ? boxOf(list).height : 0;
  });
}
