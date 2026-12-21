// What typing renders. The editor shows the text itself, so nothing around it needs to.
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { type ComponentType, createElement, memo, Profiler } from "react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { PlatformProvider } from "../platform/context";
import { fakeProject } from "../test/fakeProject";
import { editorView, item, mod, modUp } from "../test/workspace";
import { Documents } from "./documents";
import { Workspace } from "./Workspace";

const renders = vi.hoisted(() => ({ tree: 0, pdf: 0 }));

/** `Component`, counting its renders. A memoized one stays memoized, and only then. */
function counted(Component: unknown, name: keyof typeof renders) {
  const isMemo = typeof Component === "object" && Component !== null && "type" in Component;
  const inner = (isMemo ? Component.type : Component) as (props: object) => unknown;
  const Counting = (props: object) => {
    renders[name]++;
    return inner(props);
  };
  return isMemo ? memo(Counting as ComponentType) : Counting;
}
vi.mock("./tree/FileTree", async (original) => {
  const module = await original<typeof import("./tree/FileTree")>();
  return { ...module, FileTree: counted(module.FileTree, "tree") };
});
vi.mock("./PdfPane", async (original) => {
  const module = await original<typeof import("./PdfPane")>();
  return { ...module, PdfPane: counted(module.PdfPane, "pdf") };
});
vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 1 }), destroy: vi.fn(async () => {}) })),
  PdfViewer: {
    create: vi.fn(async () => ({
      pageCount: 1,
      scale: 1,
      fitWidth: true,
      firstRender: Promise.resolve(5),
      zoomBy: vi.fn(),
      fitToWidth: vi.fn(),
      onChange: vi.fn(() => () => {}),
      destroy: vi.fn(),
    })),
  },
}));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("renders nothing around the editor while typing, and only what shows it when a file becomes unsaved", async () => {
  const update = vi.spyOn(Documents.prototype, "update");
  const onRender = vi.fn();
  const p = fakeProject({ "main.tex": "Hello\n", "other.tex": "Other\n" });
  render(
    <PlatformProvider platform={p.platform}>
      {createElement(Profiler, { id: "workspace", onRender }, <Workspace />)}
    </PlatformProvider>,
  );
  await item("main.tex");
  await screen.findByRole("region", { name: "PDF preview, 1 pages" });
  await screen.findByRole("button", { name: "TeX Live 2026" });
  const view = await editorView("main.tex");
  const type = (text: string) =>
    act(() => {
      const at = view.state.selection.main.head;
      view.dispatch({ changes: { from: at, insert: text }, selection: { anchor: at + text.length }, userEvent: "input.type" });
    });
  const counts = () => ({ ...renders, commits: onRender.mock.calls.length, updates: update.mock.calls.length });

  // The first keystroke marks the file unsaved in the tree and tabs. The PDF has nothing to show.
  let before = counts();
  type("a");
  expect(counts()).toEqual({ tree: before.tree + 1, pdf: before.pdf, commits: before.commits + 1, updates: before.updates + 1 });

  // The rest change nothing outside the editor: every one reaches the document, and React renders nothing.
  before = counts();
  for (let i = 0; i < 100; i++) type("b");
  expect(counts()).toEqual({ ...before, updates: before.updates + 100 });
  expect(view.state.doc.toString()).toBe(`a${"b".repeat(100)}Hello\n`);

  // Switching tabs keeps the text, selection, unsaved mark and undo history, and the PDF alone.
  view.dispatch({ selection: { anchor: 3, head: 7 } });
  await userEvent.click(await item("other.tex"));
  await editorView("other.tex");
  await userEvent.click(screen.getByRole("tab", { name: "main.tex, unsaved changes" }));
  await editorView("main.tex");
  expect(view.state.selection.main).toMatchObject({ anchor: 3, head: 7 });
  view.focus();
  await userEvent.keyboard(`${mod}z${modUp}`);
  await waitFor(() => expect(view.state.doc.toString()).toBe("Hello\n"));
  expect(screen.getByRole("tab", { name: "main.tex" })).toBeTruthy(); // back to what is on disk
  expect(renders.pdf).toBe(before.pdf);
});
