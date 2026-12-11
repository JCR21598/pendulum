// The project tree and its file operations, end to end against an in-memory project.
import { EditorView } from "@codemirror/view";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PlatformProvider } from "../platform/context";
import type { WorkspaceInfo } from "../platform";
import { type Platform, PlatformError } from "../platform/platform";
import { type FakeProject, fakeProject } from "../test/fakeProject";
import { Workspace } from "./Workspace";

vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 1 }), destroy: vi.fn(async () => {}) })),
  openPdf: vi.fn(async () => ({ numPages: 1 })),
  closePdf: vi.fn(async () => {}),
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
  vi.clearAllMocks();
});

/** Nested deeper than four levels, with spaces and Unicode on the way. */
const DEEP = "Thèse finale/第 1 章/part a/section b/sub c";

function project(overrides: Partial<Platform> = {}): FakeProject {
  return fakeProject(
    {
      "main.tex": "\\documentclass{book}\n\\input{chapters/intro}\n",
      "chapters/intro.tex": "Intro\n",
      "chapters/figures/plot.png": "png",
      [`${DEEP}/notes é.tex`]: "Deep notes\n",
      "refs.bib": "@book{x}\n",
    },
    overrides,
  );
}

async function open(p: FakeProject = project()) {
  render(
    <PlatformProvider platform={p.platform}>
      <Workspace />
    </PlatformProvider>,
  );
  await screen.findByRole("treeitem", { name: /main\.tex/ });
  return p;
}

const item = (name: string | RegExp) => screen.findByRole("treeitem", { name: typeof name === "string" ? new RegExp(`^${escape(name)}`) : name });
const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const editor = (path: string) => screen.findByRole("textbox", { name: `Source: ${path}` });

/** Type into the open editor through CodeMirror, as a keystroke would. */
async function typeInEditor(path: string, text: string) {
  const view = EditorView.findFromDOM(await editor(path));
  act(() => view!.dispatch({ changes: { from: 0, insert: text } }));
}

async function expandPath(path: string) {
  for (const name of path.split("/")) {
    const folder = await item(name);
    if (folder.getAttribute("aria-expanded") === "false") await userEvent.click(folder);
  }
}

async function contextMenu(name: string, command: RegExp) {
  await userEvent.pointer({ keys: "[MouseRight]", target: await item(name) });
  await userEvent.click(await screen.findByRole("menuitem", { name: command }));
}

describe("project files", () => {
  it("shows the project as a nested tree, folders first, without flattening it", async () => {
    await open();
    const tree = screen.getByRole("tree", { name: /files in/i });
    const top = within(tree).getAllByRole("treeitem").map((el) => [el.getAttribute("aria-level"), el.textContent]);
    expect(top).toEqual([
      ["1", expect.stringMatching(/^.chapters/)],
      ["1", expect.stringMatching(/^.Thèse finale/)],
      ["1", expect.stringMatching(/^.main\.texmain/)],
      ["1", expect.stringMatching(/^.refs\.bib/)],
    ]);
    await expandPath("chapters");
    expect((await item("intro.tex")).getAttribute("aria-level")).toBe("2");
    expect((await item("figures")).getAttribute("aria-level")).toBe("2");
  });

  it("opens files more than four folders deep with spaces and Unicode in their names", async () => {
    await open();
    await expandPath(DEEP);
    const deep = await item("notes é.tex");
    expect(deep.getAttribute("aria-level")).toBe("6");
    await userEvent.click(deep);
    expect((await editor(`${DEEP}/notes é.tex`)).textContent).toContain("Deep notes");
    expect(deep.getAttribute("aria-current")).toBe("page");
  });

  it("is operable by keyboard", async () => {
    await open();
    await userEvent.click(await item("chapters")); // select and open
    await userEvent.keyboard("{ArrowLeft}");
    expect((await item("chapters")).getAttribute("aria-expanded")).toBe("false");
    await userEvent.keyboard("{ArrowRight}");
    expect((await item("chapters")).getAttribute("aria-expanded")).toBe("true");
    await userEvent.keyboard("{ArrowRight}{ArrowDown}");
    expect(document.activeElement).toBe(await item("intro.tex"));
    await userEvent.keyboard("{Enter}");
    expect((await editor("chapters/intro.tex")).textContent).toContain("Intro");
  });

  it("says when a file can't be opened in the editor", async () => {
    await open();
    await expandPath("chapters/figures");
    await userEvent.click(await item("plot.png"));
    expect((await screen.findByRole("alert")).textContent).toMatch(/plot\.png can't be opened in the editor: it isn't a text file/);
  });

  it("creates files inside the selected folder and opens them", async () => {
    const p = await open();
    await userEvent.click(await item("chapters"));
    await userEvent.click(screen.getByRole("button", { name: "New file" }));
    const dialog = await screen.findByRole("dialog", { name: "New File" });
    expect(dialog.textContent).toContain("In chapters.");
    const input = within(dialog).getByRole("textbox", { name: "File name" });
    await userEvent.clear(input);
    await userEvent.type(input, "conclusion final.tex{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(p.entries.get("chapters/conclusion final.tex")).toBe("");
    expect(await editor("chapters/conclusion final.tex")).toBeTruthy();
    expect(await item("conclusion final.tex")).toBeTruthy();
  });

  it("keeps the dialog open with the reason when a name is taken or not allowed", async () => {
    const p = await open();
    await userEvent.click(screen.getByRole("button", { name: "New folder" }));
    const input = within(await screen.findByRole("dialog")).getByRole("textbox", { name: "Folder name" });
    await userEvent.clear(input);
    await userEvent.type(input, "chapters{Enter}");
    expect((await screen.findByRole("alert")).textContent).toBe("chapters already exists");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    await userEvent.clear(input);
    await userEvent.type(input, "what?{Enter}");
    expect((await screen.findByRole("alert")).textContent).toMatch(/can't be used as a name/);
    await userEvent.clear(input);
    await userEvent.type(input, "appendix{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(p.entries.get("appendix")).toBeNull();
  });

  it("renames an open file, keeping its unsaved changes", async () => {
    const p = await open();
    await typeInEditor("main.tex", "% edited\n");
    await contextMenu("main.tex", /rename or move/i);
    const input = within(await screen.findByRole("dialog")).getByRole("textbox");
    await userEvent.clear(input);
    await userEvent.type(input, "thesis.tex{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const renamed = await editor("thesis.tex");
    expect(renamed.textContent).toContain("% edited");
    expect(screen.getByRole("heading", { name: /thesis\.tex, unsaved changes/ })).toBeTruthy();
    expect(p.entries.has("thesis.tex")).toBe(true);
    expect(await screen.findByText("Renamed main.tex to thesis.tex.")).toBeTruthy();
  });

  it("moves a folder with an open file in it, and the editor follows", async () => {
    const p = await open();
    await expandPath("chapters");
    await userEvent.click(await item("intro.tex"));
    await typeInEditor("chapters/intro.tex", "% draft\n");
    await contextMenu("chapters", /rename or move/i);
    const input = within(await screen.findByRole("dialog")).getByRole("textbox");
    await userEvent.clear(input);
    await userEvent.type(input, "Thèse finale/chapters{Enter}");
    expect((await editor("Thèse finale/chapters/intro.tex")).textContent).toContain("% draft");
    expect(p.entries.get("Thèse finale/chapters/intro.tex")).toBe("Intro\n");
    expect((await item("Thèse finale")).getAttribute("aria-expanded")).toBe("true");
  });

  it("reports permission failures and leaves files where they were", async () => {
    const p = project();
    p.readOnly.add("chapters");
    await open(p);
    await expandPath("chapters");
    await contextMenu("intro.tex", /rename or move/i);
    const input = within(await screen.findByRole("dialog")).getByRole("textbox");
    await userEvent.clear(input);
    await userEvent.type(input, "chapters/renamed.tex{Enter}");
    expect((await screen.findByRole("alert")).textContent).toMatch(/permission denied/);
    expect(p.entries.has("chapters/intro.tex")).toBe(true);
    expect(await item("intro.tex")).toBeTruthy();
  });

  it("asks before moving to the Trash, and warns about unsaved changes", async () => {
    const p = await open();
    await expandPath("chapters");
    await userEvent.click(await item("intro.tex"));
    await typeInEditor("chapters/intro.tex", "% unsaved\n");
    await contextMenu("chapters", /move to trash/i);
    const dialog = await screen.findByRole("dialog", { name: "Move chapters to the Trash?" });
    expect(dialog.textContent).toMatch(/everything in it/);
    expect(dialog.textContent).toMatch(/Unsaved changes in chapters\/intro\.tex will be lost/);
    expect(document.activeElement?.textContent).toBe("Cancel");
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(p.trashed).toEqual([]);

    await contextMenu("chapters", /move to trash/i);
    await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Move to Trash" }));
    await waitFor(() => expect(p.trashed).toEqual(["chapters"]));
    expect((await screen.findByText(/choose a file in files/i))).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole("treeitem", { name: /^.chapters/ })).toBeNull());
    expect(await screen.findByText(/Moved chapters to the Trash\. You can restore it from there/)).toBeTruthy();
  });

  it("deletes with the keyboard too, after the same confirmation", async () => {
    const p = await open();
    await userEvent.click(await item("refs.bib"));
    await userEvent.keyboard("{Delete}");
    await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Move to Trash" }));
    await waitFor(() => expect(p.trashed).toEqual(["refs.bib"]));
  });

  it("reports a failed move to the Trash and keeps the entry", async () => {
    const p = project();
    p.readOnly.add("");
    await open(p);
    await contextMenu("refs.bib", /move to trash/i);
    await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Move to Trash" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/refs\.bib could not be moved to the Trash/);
    expect(await item("refs.bib")).toBeTruthy();
  });

  it("sets the main file from the tree", async () => {
    await open();
    await expandPath("chapters");
    await contextMenu("intro.tex", /set as main file/i);
    await waitFor(async () => expect((await item("intro.tex")).textContent).toContain("main"));
    expect((await item("main.tex")).textContent).not.toMatch(/main$/);
  });
});

describe("opening projects", () => {
  it("lists recent projects and lets missing ones be removed", async () => {
    const recent = [
      { path: "/projects/sample", name: "Sample paper", available: true },
      { path: "/projects/gone", name: "Old thesis", available: false },
    ];
    const forgetRecentProject = vi.fn(async (path: string) => recent.filter((r) => r.path !== path));
    await open(project({ recentProjects: async () => recent, forgetRecentProject }));
    await userEvent.click(screen.getByRole("button", { name: /recent/i }));
    const menu = await screen.findByRole("menu", { name: "Recent projects" });
    const current = await within(menu).findByRole("menuitem", { name: /sample paper\s*\(open\)/i });
    expect(current.hasAttribute("disabled")).toBe(true);
    expect(menu.textContent).toMatch(/Old thesis \(folder not found\)/);
    await userEvent.click(within(menu).getByRole("menuitem", { name: "Remove Old thesis from the list" }));
    expect(forgetRecentProject).toHaveBeenCalledWith("/projects/gone");
    await waitFor(() => expect(menu.textContent).not.toMatch(/Old thesis/));
  });

  it("asks before opening another project over unsaved changes", async () => {
    const chooseProject = vi.fn(async () => null);
    await open(project({ chooseProject }));
    await typeInEditor("main.tex", "% unsaved\n");
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
    const dialog = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    expect(dialog.textContent).toMatch(/main\.tex/);
    await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(chooseProject).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
    await userEvent.click(await screen.findByRole("button", { name: "Discard and Open" }));
    expect(chooseProject).toHaveBeenCalledTimes(1);
  });

  it("reloads the workspace when a folder is chosen", async () => {
    const p = project();
    const openWorkspace = vi.spyOn(p.platform, "openWorkspace");
    p.platform.chooseProject = async () => p.platform.openWorkspace();
    await open(p);
    const before = openWorkspace.mock.calls.length;
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
    await waitFor(() => expect(openWorkspace.mock.calls.length).toBeGreaterThan(before + 1));
  });

  it("says why a folder could not be opened", async () => {
    await open(project({ chooseProject: () => Promise.reject(new PlatformError("notFound", "scope root does not exist")) }));
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/The folder could not be opened: scope root does not exist/);
  });
});

describe("project settings", () => {
  it("shows problems in pendulum.json", async () => {
    const p = project();
    const info = await p.platform.openWorkspace();
    p.platform.openWorkspace = async () => ({
      ...info,
      settings: { ...info.settings, issues: [{ field: "engine", message: 'engine "tectonic" isn\'t supported.' }] },
    });
    await open(p);
    const issues = screen.getByRole("region", { name: "Project settings problems" });
    expect(issues.textContent).toContain('engine "tectonic" isn\'t supported.');
  });
});

/** A promise to settle by hand, for replies that arrive late. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

describe("late replies", () => {
  it("never lets an old project's listing replace the new project's tree", async () => {
    const p = project();
    const oldListing = deferred<Awaited<ReturnType<Platform["listFolder"]>>>();
    const real = p.platform.listFolder;
    let rootCalls = 0;
    p.platform.listFolder = (path) => (path === "" && ++rootCalls === 1 ? oldListing.promise : real(path));
    p.platform.chooseProject = () => p.platform.openWorkspace();
    render(
      <PlatformProvider platform={p.platform}>
        <Workspace />
      </PlatformProvider>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Open Folder…" }));
    expect(await item("refs.bib")).toBeTruthy();
    await act(async () => oldListing.resolve({ path: "", entries: [{ name: "stale.tex", path: "stale.tex", kind: "file" }], truncated: false }));
    expect(screen.queryByRole("treeitem", { name: /^stale\.tex/ })).toBeNull();
    expect(await item("refs.bib")).toBeTruthy();
  });

  it("drops a file read that finishes after its folder was moved", async () => {
    const p = project();
    const read = deferred<{ path: string; text: string }>();
    const real = p.platform.readText;
    p.platform.readText = (path) => (path === "chapters/intro.tex" ? read.promise : real(path));
    await open(p);
    await expandPath("chapters");
    await userEvent.click(await item("intro.tex")); // the read is still on its way
    await contextMenu("chapters", /rename or move/i);
    const input = within(await screen.findByRole("dialog")).getByRole("textbox");
    await userEvent.clear(input);
    await userEvent.type(input, "parts{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await act(async () => read.resolve({ path: "chapters/intro.tex", text: "Intro\n" }));
    expect(screen.queryByRole("textbox", { name: "Source: chapters/intro.tex" })).toBeNull();
    expect(await editor("main.tex")).toBeTruthy();
  });

  it("takes no edits while another project opens, so none are dropped unasked", async () => {
    const p = project();
    const opened = deferred<WorkspaceInfo>();
    p.platform.chooseProject = () => opened.promise;
    await open(p);
    await editor("main.tex");
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" })); // nothing unsaved: no question
    await waitFor(() => expect(screen.getByRole("main").getAttribute("aria-busy")).toBe("true"));
    expect(screen.getByRole("button", { name: "Open Folder…" }).hasAttribute("disabled")).toBe(true);
    await typeInEditor("main.tex", "% typed while opening\n");
    expect((await editor("main.tex")).textContent).not.toContain("typed while opening");
    await act(async () => opened.resolve(await p.platform.openWorkspace()));
    await waitFor(() => expect(screen.getByRole("main").getAttribute("aria-busy")).toBe("false"));
  });

  it("drops a main-file reply about the previous project", async () => {
    const p = project();
    const reply = deferred<WorkspaceInfo>();
    const first = await p.platform.openWorkspace();
    let switched = false;
    p.platform.updateSettings = () => reply.promise;
    p.platform.openWorkspace = async () => (switched ? { ...first, name: "Other project", location: "/projects/other" } : first);
    p.platform.chooseProject = async () => {
      switched = true;
      return p.platform.openWorkspace();
    };
    await open(p);
    await expandPath("chapters");
    await contextMenu("intro.tex", /set as main file/i); // the reply is still on its way
    await userEvent.click(screen.getByRole("button", { name: "Open Folder…" }));
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Other project"));
    await act(async () => reply.resolve({ ...first, mainFile: "chapters/intro.tex" }));
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Other project");
    expect(screen.queryByRole("status", { name: /is now the main file/ })).toBeNull();
    expect(screen.queryByText(/is now the main file/)).toBeNull();
  });

  it("keeps a file that finished opening just before its folder's move in the editor", async () => {
    const p = project();
    const read = deferred<{ path: string; text: string }>();
    const moved = deferred<void>();
    const realRead = p.platform.readText;
    const realMove = p.platform.moveEntry;
    p.platform.readText = (path) => (path === "chapters/intro.tex" ? read.promise : realRead(path));
    p.platform.moveEntry = (from, to) => moved.promise.then(() => realMove(from, to));
    await open(p);
    await expandPath("chapters");
    await userEvent.click(await item("intro.tex")); // the read is still on its way
    await contextMenu("chapters", /rename or move/i);
    const input = within(await screen.findByRole("dialog")).getByRole("textbox");
    await userEvent.clear(input);
    await userEvent.type(input, "parts{Enter}"); // the move is on its way too
    await act(async () => read.resolve({ path: "chapters/intro.tex", text: "Intro\n" }));
    expect(await editor("chapters/intro.tex")).toBeTruthy();
    await act(async () => moved.resolve());
    expect(await editor("parts/intro.tex")).toBeTruthy();
  });

  it("shows the file chosen last, even when an earlier choice finishes reading later", async () => {
    const p = project();
    const read = deferred<{ path: string; text: string }>();
    const real = p.platform.readText;
    p.platform.readText = (path) => (path === "chapters/intro.tex" ? read.promise : real(path));
    await open(p);
    await expandPath("chapters");
    await userEvent.click(await item("intro.tex")); // slow
    await userEvent.click(await item("refs.bib"));
    expect(await editor("refs.bib")).toBeTruthy();
    await act(async () => read.resolve({ path: "chapters/intro.tex", text: "Intro\n" }));
    expect(await editor("refs.bib")).toBeTruthy();
    expect(screen.queryByRole("textbox", { name: "Source: chapters/intro.tex" })).toBeNull();
  });
});
