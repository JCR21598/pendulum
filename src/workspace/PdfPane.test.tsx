// The pane around the viewer: which document is on screen, what it says about it, and its controls.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FakeViewer } from "../test/fakeViewer";
import { hasMod } from "./keys";
import { PdfPane } from "./PdfPane";

interface Task {
  resolve(): void;
  reject(message: string): void;
  destroy: ReturnType<typeof vi.fn>;
}

const mocks = vi.hoisted(() => ({
  /** Every document that was loaded, oldest first. */
  tasks: [] as Task[],
  /** The viewers of those that were opened. */
  viewers: [] as FakeViewer[],
  /** What the next viewers are like. */
  next: {} as Partial<FakeViewer>,
  create: vi.fn(),
}));

vi.mock("./pdf/viewer", async () => {
  const { fakeViewer } = await import("../test/fakeViewer");
  mocks.create.mockImplementation(async () => {
    const viewer = fakeViewer({ pageCount: 12, ...mocks.next });
    mocks.viewers.push(viewer);
    return viewer;
  });
  return {
    loadPdf: vi.fn(() => {
      let settle!: Omit<Task, "destroy">;
      const promise = new Promise((resolve, reject) => {
        settle = { resolve: () => resolve({ numPages: 12 }), reject: (message) => reject(new Error(message)) };
      });
      const destroy = vi.fn(async () => {});
      mocks.tasks.push({ ...settle, destroy });
      return { promise, destroy };
    }),
    PdfViewer: { create: mocks.create },
  };
});

afterEach(() => {
  cleanup();
  mocks.tasks.length = 0;
  mocks.viewers.length = 0;
  mocks.next = {};
  vi.clearAllMocks();
});

/** What a build made, or something new. */
const pdf = (build = 0) => new Uint8Array([37, 80, 68, 70, 45, build]);
const buildsOf = (callback: ReturnType<typeof vi.fn>) => callback.mock.calls.map(([data]) => (data as Uint8Array)[5]);
const loaded = (task: number) => act(async () => mocks.tasks[task]!.resolve());
const destroyed = () => mocks.tasks.map(({ destroy }) => destroy.mock.calls.length);
const region = () => screen.getByRole("region", { name: /PDF preview/ });

// React Strict Mode mounts effects twice in development, so a pane often goes away while it loads.
describe("PdfPane document lifecycle", () => {
  it("destroys a document that is still loading when the pane unmounts", async () => {
    const { unmount } = render(<PdfPane document="main" name="main.pdf" build={1} data={pdf()} />);
    expect(mocks.tasks).toHaveLength(1);
    unmount();
    expect(destroyed()).toEqual([1]);
    // A load that finishes afterwards must not build a viewer.
    await loaded(0);
    expect(mocks.create).not.toHaveBeenCalled();
  });

  it("destroys a loaded document when the pane unmounts", async () => {
    const { unmount } = render(<PdfPane document="main" name="main.pdf" build={1} data={pdf()} />);
    await loaded(0);
    expect(mocks.create).toHaveBeenCalledTimes(1);
    unmount();
    expect(destroyed()).toEqual([1]);
    expect(mocks.viewers[0]!.destroy).toHaveBeenCalledTimes(1);
  });

  it("keeps the document on screen until a newer one can take its place, whatever the order they load in", async () => {
    const onReady = vi.fn();
    const pane = (build: number) => <PdfPane document="main" name="main.pdf" build={build} data={pdf(build)} onReady={onReady} />;
    const { rerender, unmount } = render(pane(1));
    await loaded(0);
    expect(buildsOf(onReady)).toEqual([1]);
    rerender(pane(2));
    rerender(pane(3));
    expect(destroyed()).toEqual([0, 1, 0]);
    expect(region().getAttribute("aria-busy")).toBe("true");
    await loaded(2);
    await loaded(1); // too late
    expect(mocks.create).toHaveBeenCalledTimes(2);
    expect(destroyed()).toEqual([1, 1, 0]);
    expect(buildsOf(onReady)).toEqual([1, 3]);
    expect(region().getAttribute("aria-busy")).toBe("false");
    unmount();
    expect(destroyed()).toEqual([1, 1, 1]);
  });

  it("releases every version but the one on screen, over many reloads", async () => {
    const { rerender } = render(<PdfPane document="main" name="main.pdf" build={0} data={pdf()} />);
    await loaded(0);
    for (let build = 1; build <= 30; build++) {
      rerender(<PdfPane document="main" name="main.pdf" build={build} data={pdf()} />);
      if (build % 3) await loaded(build); // and some are replaced before they are open
    }
    await loaded(30);
    expect(destroyed()).toEqual([...Array<number>(30).fill(1), 0]);
    expect(mocks.viewers.map(({ destroy }) => destroy.mock.calls.length)).toEqual([...Array<number>(mocks.viewers.length - 1).fill(1), 0]);
  });
});

describe("PdfPane messages", () => {
  it("keeps the last usable document when a newer one can't be opened, and says so until one can", async () => {
    const [onReady, onError] = [vi.fn(), vi.fn()];
    const pane = (build: number) => <PdfPane document="main" name="main.pdf" build={build} data={pdf(build)} onReady={onReady} onError={onError} />;
    const { rerender } = render(pane(1));
    await loaded(0);
    rerender(pane(2));
    await act(async () => mocks.tasks[1]!.reject("Invalid PDF structure."));
    expect(screen.getByRole("alert").textContent).toBe(
      "The new PDF could not be displayed, so this is still the one before it: Invalid PDF structure.",
    );
    expect(buildsOf(onError)).toEqual([2]);
    expect(onError).toHaveBeenCalledWith(expect.anything(), "Invalid PDF structure.");
    expect(destroyed()).toEqual([0, 1]);
    expect(region().getAttribute("aria-label")).toBe("PDF preview, 12 pages");
    rerender(pane(3));
    await loaded(2);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(buildsOf(onReady)).toEqual([1, 3]);
  });

  it("says why the only document can't be opened", async () => {
    render(<PdfPane document="main" name="main.pdf" build={1} data={pdf()} />);
    await act(async () => mocks.tasks[0]!.reject("Invalid PDF structure."));
    expect(screen.getByRole("alert").textContent).toBe("The PDF could not be displayed: Invalid PDF structure.");
  });

  it("says when the page in view can't be drawn, and doesn't call that ready", async () => {
    mocks.next = { problem: { page: 4, message: "Out of memory" }, currentPage: 3 };
    const [onReady, onError] = [vi.fn(), vi.fn()];
    render(<PdfPane document="main" name="main.pdf" build={1} data={pdf()} onReady={onReady} onError={onError} />);
    await loaded(0);
    expect(screen.getByRole("alert").textContent).toBe("Page 4 could not be drawn: Out of memory");
    expect(onError).toHaveBeenCalledWith(expect.anything(), "Page 4: Out of memory");
    expect(onReady).not.toHaveBeenCalled();
  });
});

describe("PdfPane controls", () => {
  async function open(next: Partial<FakeViewer> = {}, onPick?: () => void) {
    mocks.next = { currentPage: 3, ...next };
    render(<PdfPane document="main" name="main.pdf" build={1} data={pdf()} onPick={onPick} />);
    await loaded(0);
    return mocks.viewers[0]!;
  }

  it("turns pages with its buttons, a page number and the arrow keys", async () => {
    const viewer = await open();
    await userEvent.click(screen.getByRole("button", { name: "Next page" }));
    expect(viewer.scrollToPage).toHaveBeenLastCalledWith(4);
    await userEvent.click(screen.getByRole("button", { name: "Previous page" }));
    expect(viewer.scrollToPage).toHaveBeenLastCalledWith(2);

    const input = screen.getByRole<HTMLInputElement>("textbox", { name: "Page, of 12" });
    expect(input.value).toBe("3");
    await userEvent.click(input);
    await userEvent.clear(input);
    await userEvent.type(input, "9x{Enter}");
    expect(viewer.scrollToPage).toHaveBeenLastCalledWith(9);
    await userEvent.clear(input);
    await userEvent.type(input, "400{Enter}");
    expect(viewer.scrollToPage).toHaveBeenLastCalledWith(12);
    const calls = viewer.scrollToPage.mock.calls.length;
    await userEvent.type(input, "7{Escape}");
    expect(input.value).toBe("3");
    expect(viewer.scrollToPage).toHaveBeenCalledTimes(calls);

    fireEvent.keyDown(region(), { key: "ArrowRight" });
    expect(viewer.scrollToPage).toHaveBeenLastCalledWith(4);
    fireEvent.keyDown(region(), { key: "ArrowLeft" });
    expect(viewer.scrollToPage).toHaveBeenLastCalledWith(2);
  });

  it("follows the viewer to another page, and stops at the ends", async () => {
    const viewer = await open({ currentPage: 1 });
    const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
    expect([button("Previous page").disabled, button("Next page").disabled]).toEqual([true, false]);
    viewer.currentPage = 12;
    act(() => viewer.onChange.mock.lastCall![0]());
    expect(screen.getByRole<HTMLInputElement>("textbox", { name: "Page, of 12" }).value).toBe("12");
    expect([button("Previous page").disabled, button("Next page").disabled]).toEqual([false, true]);
  });

  it("asks for the source of what is double-clicked, or clicked with Mod", async () => {
    const onPick = vi.fn();
    const point = { page: 3, x: 10, y: 20 };
    const viewer = await open({}, onPick);
    fireEvent.doubleClick(region(), { clientX: 1, clientY: 2 }); // between the pages
    expect(onPick).not.toHaveBeenCalled();
    viewer.pointAt.mockReturnValue(point);
    fireEvent.click(region(), { clientX: 1, clientY: 2 });
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.doubleClick(region(), { clientX: 1, clientY: 2 });
    fireEvent.click(region(), { clientX: 1, clientY: 2, ...(hasMod({ metaKey: true, ctrlKey: false }) ? { metaKey: true } : { ctrlKey: true }) });
    expect(onPick.mock.calls).toEqual([[point], [point]]);
    expect(viewer.pointAt).toHaveBeenLastCalledWith(1, 2);
  });
});
