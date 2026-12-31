// The problems of the last build through the whole workspace: what is listed, which build it is of, and the
// way to the source, all with the keyboard.
import { act, cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BuildReport, Diagnostic } from "../platform";
import { sampleBuild } from "../test/fakePlatform";
import { type FakeProject, fakeProject } from "../test/fakeProject";
import { editor, editorView, item, mod, modUp, openWorkspace, typeInEditor } from "../test/workspace";
import { Builds } from "./builds";
import { loadPdf } from "./pdf/viewer";
import { tabAfter } from "./PreviewPane";

vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 1 }), destroy: vi.fn(async () => {}) })),
  PdfViewer: {
    create: vi.fn(async () => ({
      pageCount: 1,
      scale: 1,
      fitWidth: true,
      firstRender: Promise.resolve(5),
      onChange: vi.fn(() => () => {}),
      destroy: vi.fn(),
    })),
  },
}));

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const lines = (n: number) => Array.from({ length: n }, (_, i) => `line ${i + 1}`).join("\n");
const FILES = { "main.tex": lines(9), "chapters/deep/one.tex": lines(40), "bib/refs.bib": lines(5) };

const d = (severity: Diagnostic["severity"], message: string, file: string | null = null, line: number | null = null): Diagnostic => ({
  severity,
  message,
  file,
  line,
});
/** As the core reports the broken test projects: `fixtures/test-projects/`. */
const FOUND = {
  package: d("error", "LaTeX Error: File `doesnotexist.sty' not found.", "main.tex", 2),
  syntax: d("error", "Undefined control sequence.", "chapters/deep/one.tex", 12),
  bibliography: d("error", "I was expecting a `,' or a `}'", "bib/refs.bib", 3),
  warnings: [
    d("warning", "Citation `nope' on page 1 undefined on input line 6.", "main.tex", 6),
    d("warning", "Citation `nope' on page 3 undefined on input line 30.", "chapters/deep/one.tex", 30),
    d("warning", "nope.bib was not found, so there is no bibliography."),
  ],
};
const failed = (...diagnostics: Diagnostic[]) => sampleBuild({ outcome: "failed", built: null, diagnostics });

async function compiled(report: BuildReport): Promise<FakeProject> {
  const p = await openWorkspace(fakeProject(FILES, { build: async () => report }));
  await compile();
  await waitFor(() => expect(screen.queryByText("Compiling…")).toBeNull());
  return p;
}
const compile = () => userEvent.click(screen.getByRole("button", { name: "Compile" }));
const press = (key: string) => userEvent.keyboard(`${mod}${key}${modUp}`);
const pane = () => screen.findByRole("tabpanel", { name: /^Problems/ });
const pdf = () => screen.findByRole("region", { name: "PDF preview, 1 pages" });
/** The tab shown next to the source. */
const shown = () => within(screen.getByRole("tablist", { name: "Preview" })).getByRole("tab", { selected: true }).textContent;
const listed = async () => within(await pane()).getAllByRole("listitem").map((item) => item.textContent);
const headline = async () => (await pane()).querySelector(".problems-build")!.textContent;
/** The line the cursor is on, once the editor shows `path` and has the focus. */
async function lineIn(path: string) {
  await waitFor(async () => expect(document.activeElement).toBe(await editor(path)));
  const { state } = await editorView(path);
  return state.doc.lineAt(state.selection.main.head).number;
}

it("lists what each kind of failure is about, and goes there with the keyboard alone", async () => {
  await compiled(failed(...FOUND.warnings, FOUND.package, FOUND.syntax, FOUND.bibliography));
  await press("3");
  expect(await listed()).toEqual([
    "✕Error: LaTeX Error: File `doesnotexist.sty' not found. main.tex, line 2",
    "✕Error: Undefined control sequence. chapters/deep/one.tex, line 12",
    "✕Error: I was expecting a `,' or a `}' bib/refs.bib, line 3",
    "!Warning: Citation `nope' undefined. main.tex, line 6Also inWarning: Citation `nope' undefined. Also in chapters/deep/one.tex, line 30",
    "!Warning: nope.bib was not found, so there is no bibliography. Show Log",
  ]);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: /^Error: LaTeX Error/ }));
  await userEvent.keyboard("{Enter}");
  expect(await lineIn("main.tex")).toBe(2);

  await press("3");
  await userEvent.keyboard("{ArrowDown}{Enter}");
  expect(await lineIn("chapters/deep/one.tex")).toBe(12);

  // Back where it was, and on to the other places of a message.
  await press("3");
  expect(document.activeElement).toBe(screen.getByRole("button", { name: /^Error: Undefined control/ }));
  await userEvent.keyboard("{ArrowDown}{Enter}");
  expect(await lineIn("bib/refs.bib")).toBe(3);
  await press("3");
  await userEvent.keyboard("{ArrowDown}{ArrowDown}");
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Warning: Citation `nope' undefined. Also in chapters/deep/one.tex, line 30" }));
  await userEvent.keyboard("{Enter}");
  expect(await lineIn("chapters/deep/one.tex")).toBe(30);

  // One without a place leads to the log, which has all there is.
  await press("3");
  await userEvent.keyboard("{End}{Enter}");
  await screen.findByRole("dialog", { name: "Build Log" });
});

it("is one stop for Tab, and part of the round that F6 makes", async () => {
  await compiled(failed(FOUND.syntax, FOUND.bibliography));
  await press("3");
  const buttons = within(within(await pane()).getByRole("list")).getAllByRole("button");
  expect(buttons.map((button) => button.tabIndex)).toEqual([0, -1]);
  await userEvent.keyboard("{ArrowDown}");
  expect(buttons.map((button) => button.tabIndex)).toEqual([-1, 0]);
  await userEvent.keyboard("{F6}");
  expect(document.activeElement).toBe(await item("main.tex"));
  await userEvent.keyboard("{Shift>}{F6}{/Shift}");
  expect(document.activeElement).toBe(buttons[1]);

  // It takes the PDF's place in that round, and hands it back.
  await press("2");
  expect(document.activeElement).toBe(await pdf());
  expect(screen.queryByRole("tabpanel", { name: /^Problems/ })).toBeNull();
  await userEvent.keyboard("{F6}");
  expect(document.activeElement).toBe(await item("main.tex"));
  await userEvent.keyboard("{Shift>}{F6}{/Shift}");
  expect(document.activeElement).toBe(await pdf());
});

it("shares a pane with the PDF, as tabs", async () => {
  await compiled(sampleBuild({ diagnostics: FOUND.warnings }));
  expect(shown()).toBe("PDF"); // there is a PDF to look at
  await waitFor(() => expect(loadPdf).toHaveBeenCalledTimes(2)); // the project's own, and the one built
  // Not a real click: in jsdom (no layout), the resizable panel library takes the focus on those.
  act(() => screen.getByRole("tab", { name: "Problems, 3 warnings" }).focus());
  await userEvent.keyboard("{Enter}");
  expect(await listed()).toHaveLength(2);
  expect(screen.queryByRole("region", { name: /^PDF preview/ })).toBeNull();
  await userEvent.keyboard("{ArrowRight}");
  expect(document.activeElement).toBe(screen.getByRole("tab", { name: "PDF", selected: true }));
  await pdf();
  await userEvent.keyboard("{End}");
  expect(document.activeElement).toBe(screen.getByRole("tab", { name: /^Problems/, selected: true }));
  // Only hidden meanwhile, so it keeps its place.
  expect(loadPdf).toHaveBeenCalledTimes(2);
});

it("takes the PDF's place when a build fails, until the project compiles again", async () => {
  const p = await openWorkspace(fakeProject(FILES, { build: async () => failed(FOUND.syntax, FOUND.bibliography) }));
  await press("1");
  await press("{Enter}");
  await waitFor(() => expect(shown()).toBe("Problems2, 2 errors"));
  expect(document.activeElement).toBe(await editor("main.tex")); // typing goes on
  await press("3");
  p.platform.build = async () => sampleBuild();
  await press("{Enter}");
  await waitFor(() => expect(shown()).toBe("PDF"));
  // The focus was in the list, which is hidden now.
  expect(document.activeElement).toBe(await pdf());
});

it("brings the focus along from the tabs", async () => {
  const p = await compiled(sampleBuild());
  act(() => screen.getByRole("tab", { name: "PDF" }).focus());
  p.platform.build = async () => failed(FOUND.syntax);
  await press("{Enter}");
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("tab", { name: "Problems, 1 error", selected: true })));
  p.platform.build = async () => sampleBuild();
  await press("{Enter}");
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("tab", { name: "PDF", selected: true })));
});

it("takes the PDF's place once that turns out to be unreadable, after an automatic build failed", async () => {
  let reject!: (error: Error) => void;
  vi.mocked(loadPdf).mockReturnValueOnce({
    promise: new Promise((_, no) => (reject = no)),
    destroy: async () => {},
  } as unknown as ReturnType<typeof loadPdf>);
  const project = fakeProject(FILES, { build: async () => failed(FOUND.syntax) });
  const open = project.platform.openWorkspace;
  project.platform.openWorkspace = async () => ({ ...(await open()), buildTrusted: true });
  await openWorkspace(project);
  await screen.findByRole("button", { name: "Compile failed: 1 error" });
  expect(shown()).toBe("PDF");
  await act(async () => reject(new Error("Invalid PDF structure.")));
  expect(await listed()).toHaveLength(1);
});

it("has the focus after the log closes, when what opened it is gone", async () => {
  const p = await compiled(failed(FOUND.warnings[2]!));
  let finish!: (report: BuildReport) => void;
  p.platform.build = () => new Promise((resolve) => (finish = resolve));
  await press("3");
  await press("{Enter}");
  await waitFor(async () => expect(await headline()).toMatch(/^Compiling main\.tex/));
  await userEvent.keyboard("{Enter}");
  const log = await screen.findByRole("dialog", { name: "Build Log" });
  await act(async () => finish(sampleBuild()));
  await waitFor(() => expect(shown()).toBe("PDF"));
  expect(log.contains(document.activeElement)).toBe(true);
  await userEvent.keyboard("{Escape}");
  await waitFor(async () => expect(document.activeElement).toBe(await pdf()));
});

it.each([
  { build: "failed", trigger: "manual", hasPdf: true, before: null, tab: "problems" },
  { build: "timedOut", trigger: "manual", hasPdf: true, before: "succeeded", tab: "problems" },
  { build: "failed", trigger: "automatic", hasPdf: true, before: "succeeded", tab: null },
  { build: "failed", trigger: "automatic", hasPdf: false, before: null, tab: "problems" },
  { build: "succeeded", trigger: "automatic", hasPdf: true, before: "failed", tab: "pdf" },
  { build: "succeeded", trigger: "manual", hasPdf: true, before: "succeeded", tab: null }, // its warnings may be on screen
] as const)("after a build that $build ($trigger, PDF: $hasPdf, before: $before) shows: $tab", ({ build, trigger, hasPdf, before, tab }) => {
  const state = { ...new Builds().state(), trigger, report: before && sampleBuild({ outcome: before }) };
  expect(tabAfter(sampleBuild({ outcome: build }), state, hasPdf)).toBe(tab);
});

it("says which build the problems are of, and replaces them when a newer one finishes", async () => {
  const p = await compiled(failed(FOUND.syntax));
  await userEvent.click(screen.getByRole("button", { name: "Compile failed: 1 error" }));
  expect(await headline()).toMatch(/^main\.tex · Compile failed: 1 error · [\d:]+( [AP]M)?$/);
  // The status bar needn't say it too.
  expect(screen.queryByRole("button", { name: "Show Problems" })).toBeNull();

  await typeInEditor("main.tex", "x");
  await waitFor(async () => expect(await headline()).toMatch(/The project has changed since/));

  let finish!: (report: BuildReport) => void;
  p.platform.build = () => new Promise((resolve) => (finish = resolve));
  await compile();
  await waitFor(async () => expect(await headline()).toMatch(/^Compiling main\.tex… Showing the build of main\.tex from /));
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(async () => expect(await headline()).toMatch(/^Compile cancelled\. Showing the build of main\.tex from /));
  expect(await listed()).toHaveLength(1);

  await compile();
  await waitFor(async () => expect(await headline()).toMatch(/^Compiling/));
  await press("3");
  await act(async () => finish(sampleBuild()));
  await press("3");
  await within(await pane()).findByText("No problems found.");
  expect(await headline()).toMatch(/^main\.tex · Compiled in 1\.2 s · /);
  // Without anything to choose the pane has the focus itself, and hands it to what comes next.
  expect((await pane()).contains(document.activeElement)).toBe(true);
  p.platform.build = async () => failed(FOUND.syntax, FOUND.bibliography);
  await press("{Enter}");
  await waitFor(async () => expect(await listed()).toHaveLength(2));
  await userEvent.keyboard("{ArrowDown}{Enter}");
  expect(await lineIn("bib/refs.bib")).toBe(3);
});

it("can be waited in with the keyboard for the first problems to come", async () => {
  await openWorkspace(fakeProject(FILES, { build: async () => failed(FOUND.syntax) }));
  await press("3");
  await press("{Enter}");
  await waitFor(async () => expect(await listed()).toHaveLength(1));
  await userEvent.keyboard("{Enter}");
  expect(await lineIn("chapters/deep/one.tex")).toBe(12);
});

it("doesn't come back to a file chosen before another tab was", async () => {
  const p = await compiled(failed(FOUND.syntax, FOUND.bibliography));
  await press("3");
  await userEvent.click(screen.getByRole("button", { name: /^Error: I was expecting/ }));
  await editor("bib/refs.bib");
  const read = p.platform.readText;
  let arrive!: () => void;
  p.platform.readText = async (path) => {
    await new Promise<void>((resolve) => (arrive = resolve));
    return read(path);
  };
  await userEvent.click(screen.getByRole("button", { name: /^Error: Undefined control/ }));
  await userEvent.click(screen.getByRole("tab", { name: /main\.tex/ }));
  await act(async () => arrive());
  await act(() => new Promise((resolve) => setTimeout(resolve, 60)));
  await editor("main.tex");
  expect(screen.queryByRole("tab", { name: /one\.tex/ })).toBeNull();
});

it("shows the log of the build it lists, also after a later one was cancelled", async () => {
  const p = await compiled({ ...failed(FOUND.warnings[2]!), log: 7 });
  p.platform.readBuildLog = async (log) => ({ log: log ?? 8, text: `log ${log ?? "of the cancelled build"}`, next: null });
  p.platform.build = () => new Promise(() => {});
  const startBuild = vi.spyOn(p.platform, "startBuild");
  await compile();
  await userEvent.click(await screen.findByRole("button", { name: "Cancel" }));
  expect(startBuild).toHaveBeenCalledWith(expect.any(Number), "manual", 7); // so the core keeps it
  await press("3");
  await userEvent.keyboard("{Enter}");
  await within(await screen.findByRole("dialog", { name: "Build Log" })).findByText("log 7");
});

it("says why a build was stopped, and what to do before the first one", async () => {
  await compiled(sampleBuild({ outcome: "timedOut", built: null, message: "The build was stopped because it took too long." }));
  expect(shown()).toBe("Problems1, 1 error");
  expect(await listed()).toEqual(["✕Error: The build was stopped because it took too long. Show Log"]);
  cleanup();
  await openWorkspace(fakeProject(FILES));
  await press("3");
  await within(await pane()).findByText(/Compile the project to see/);
  expect(within(await pane()).queryByRole("button", { name: "Show Log" })).toBeNull();
});

it("goes to the end of a file that is shorter by now, and says when it is gone", async () => {
  const p = await compiled(failed(d("error", "Bad.", "chapters/deep/one.tex", 12), d("error", "Gone.", "bib/refs.bib", 3)));
  p.entries.set("chapters/deep/one.tex", "short\nnow");
  p.entries.delete("bib/refs.bib");
  await press("3");
  await userEvent.click(screen.getByRole("button", { name: /Bad\./ }));
  expect(await lineIn("chapters/deep/one.tex")).toBe(2);
  await userEvent.click(screen.getByRole("button", { name: /Gone\./ }));
  await screen.findByText(/refs\.bib can't be opened in the editor/);
});
