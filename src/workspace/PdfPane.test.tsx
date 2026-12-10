// The pane must release every pdf.js document it starts loading, including one still loading
// when the pane goes away (React Strict Mode mounts effects twice, so this happens in dev).
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PdfPane } from "./PdfPane";

const mocks = vi.hoisted(() => {
  const viewer = {
    pageCount: 2,
    scale: 1,
    fitWidth: true,
    firstRender: Promise.resolve(5),
    onChange: () => () => {},
    destroy: () => {},
  };
  return {
    viewer,
    tasks: [] as Array<{ resolve: (doc: unknown) => void; destroy: ReturnType<typeof vi.fn> }>,
    create: vi.fn(async () => viewer),
  };
});

vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => {
    let resolve!: (doc: unknown) => void;
    const promise = new Promise((r) => (resolve = r));
    const destroy = vi.fn(async () => {});
    mocks.tasks.push({ resolve, destroy });
    return { promise, destroy };
  }),
  PdfViewer: { create: mocks.create },
}));

afterEach(() => {
  cleanup();
  mocks.tasks.length = 0;
  vi.clearAllMocks();
});

const data = new Uint8Array([37, 80, 68, 70, 45]);

describe("PdfPane document lifecycle", () => {
  it("destroys a document that is still loading when the pane unmounts", async () => {
    const { unmount } = render(<PdfPane name="main.pdf" data={data} />);
    expect(mocks.tasks).toHaveLength(1);
    unmount();
    expect(mocks.tasks[0]!.destroy).toHaveBeenCalledTimes(1);
    // A load that finishes afterwards must not build a viewer.
    await act(async () => mocks.tasks[0]!.resolve({ numPages: 2 }));
    expect(mocks.create).not.toHaveBeenCalled();
  });

  it("destroys a loaded document when the pane unmounts", async () => {
    const { unmount } = render(<PdfPane name="main.pdf" data={data} />);
    await act(async () => mocks.tasks[0]!.resolve({ numPages: 2 }));
    expect(mocks.create).toHaveBeenCalledTimes(1);
    unmount();
    expect(mocks.tasks[0]!.destroy).toHaveBeenCalledTimes(1);
  });
});
