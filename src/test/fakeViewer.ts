// Stands in for "./pdf/viewer" in tests of the workspace, since jsdom has no canvas:
//   vi.mock("./pdf/viewer", async () => (await import("../test/fakeViewer")).fakeViewerModule());
import { vi } from "vitest";
import type { PdfPlace } from "../platform";
import type { PageProblem, PdfPoint, PdfViewer } from "../workspace/pdf/viewer";

const drawnViewer = () => ({
  pageCount: 1,
  currentPage: 1,
  scale: 1,
  fitWidth: true,
  firstPageMs: 5,
  problem: null as PageProblem | null,
  mark: null as PdfViewer["mark"],
  middle: null as PdfPoint | null,
  zoomBy: vi.fn(),
  setScale: vi.fn(),
  fitToWidth: vi.fn(),
  scrollToPage: vi.fn(),
  reveal: vi.fn<(place: PdfPlace) => boolean>(() => true),
  pointAt: vi.fn((): PdfPoint | null => null),
  inkOf: vi.fn(() => 0),
  textOf: vi.fn(async () => ""),
  drawn: vi.fn(async () => {}),
  onChange: vi.fn<(listener: () => void) => () => void>(() => () => {}),
  destroy: vi.fn(),
});
export type FakeViewer = ReturnType<typeof drawnViewer>;

/** A viewer with every page drawn, at the first one. */
export const fakeViewer = (overrides: Partial<FakeViewer> = {}): FakeViewer => ({ ...drawnViewer(), ...overrides });

/** The module, whose every document is shown by `viewer`, or by a new one each time. */
export function fakeViewerModule(viewer?: FakeViewer) {
  return {
    loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 1 }), destroy: vi.fn(async () => {}) })),
    openPdf: vi.fn(async () => ({ numPages: 1 })),
    closePdf: vi.fn(async () => {}),
    PdfViewer: { create: vi.fn(async () => viewer ?? fakeViewer()) },
  };
}
