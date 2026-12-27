// Files that change outside this window, and a project that another window has open, through the whole
// workspace.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PlatformError, type ProjectChanges } from "../platform";
import { sampleWorkspace } from "../test/fakePlatform";
import { type FakeProject, fakeProject } from "../test/fakeProject";
import { editor, editorView, expandPath, item, openWorkspace, typeInEditor } from "../test/workspace";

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

const FILES = { "main.tex": "one\ntwo\nthree\n", "chapters/intro.tex": "Intro\n" };
const QUICK = { saveMs: 40, keepMs: 10 };

const text = async (path: string) => (await editorView(path)).state.doc.toString();
const shows = (path: string, expected: string) => waitFor(async () => expect(await text(path)).toBe(expected));
const alert = () => screen.queryByRole("alert", { name: "Files changed outside Pendulum" });
const button = (name: string | RegExp, within_: HTMLElement = document.body) => within(within_).getByRole("button", { name });
const names = () => screen.getAllByRole("treeitem").map((row) => row.querySelector(".tree-name")!.textContent);
/** Long enough for anything that is going to happen to have happened. */
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 60)));

/** Something else writes (or, with `null`, removes) files, and the core notices. */
function elsewhere(p: FakeProject, files: Record<string, string | null>, changes: Partial<ProjectChanges> = {}) {
  for (const [path, contents] of Object.entries(files)) {
    if (contents === null) p.entries.delete(path);
    else p.entries.set(path, contents);
  }
  act(() => p.platform.filesChanged({ paths: Object.keys(files), ...changes }));
}

async function openFile(path: string) {
  if (path.includes("/")) await expandPath(path.split("/").slice(0, -1).join("/"));
  await userEvent.click(await item(path.split("/").at(-1)!));
  await editor(path);
}

/** Opened, and done with the look everywhere that starting to watch brings. */
async function open(p: FakeProject, timings?: typeof QUICK) {
  await openWorkspace(p, timings);
  await settle();
  return p;
}

describe("a file without unsaved changes", () => {
  it("shows what something else wrote, with the cursor where it was in the text", async () => {
    const p = await open(fakeProject(FILES));
    const view = await editorView("main.tex");
    act(() => view.dispatch({ selection: { anchor: 9, head: 12 } })); // "hre"
    const setState = vi.spyOn(view, "setState");
    elsewhere(p, { "main.tex": "zero\none\ntwo\nthree\nfour\n" });
    await shows("main.tex", "zero\none\ntwo\nthree\nfour\n");
    const { from, to } = view.state.selection.main;
    expect(view.state.sliceDoc(from, to)).toBe("hre");
    expect(setState, "the view keeps its place").not.toHaveBeenCalled();
    expect(alert()).toBeNull();
    expect(screen.getByRole("tab", { name: "main.tex" })).toBeTruthy();
    fireEvent.keyDown(view.contentDOM, { key: "z", ctrlKey: true });
    expect(view.state.doc.toString()).toBe(FILES["main.tex"]);
  });

  it("is taken in too when it isn't the one on screen, or only its folder is named", async () => {
    const p = await open(fakeProject(FILES));
    await openFile("chapters/intro.tex");
    elsewhere(p, { "main.tex": "new main\n" });
    elsewhere(p, { "chapters/intro.tex": "new intro\n" }, { paths: ["chapters"] });
    await shows("chapters/intro.tex", "new intro\n");
    await userEvent.click(screen.getByRole("tab", { name: "main.tex" }));
    await shows("main.tex", "new main\n");
  });

  it("stays open when it is deleted, says so, and goes on when it is back", async () => {
    const p = await open(fakeProject(FILES));
    await openFile("chapters/intro.tex");
    elsewhere(p, { "chapters/intro.tex": null });
    await waitFor(() => expect(alert()?.textContent).toContain("chapters/intro.tex was deleted or moved outside Pendulum. The editor still has"));
    expect(await text("chapters/intro.tex")).toBe("Intro\n");
    elsewhere(p, { "chapters/intro.tex": "Back\n" });
    await shows("chapters/intro.tex", "Back\n");
    expect(alert()).toBeNull();
  });

  it("follows a change of letter case in its name", async () => {
    const p = fakeProject(FILES);
    const { readText } = p.platform;
    await open(p);
    p.platform.readText = (path) => readText(path === "main.tex" ? "Main.tex" : path); // as such disks do
    elsewhere(p, { "main.tex": null, "Main.tex": "renamed\n" });
    expect(await text("Main.tex")).toBe("renamed\n");
    expect(screen.getAllByRole("tab")).toHaveLength(1);
  });
});

describe("a file with unsaved changes", () => {
  it("keeps them, and offers both versions as they are by then", async () => {
    const p = await open(fakeProject(FILES));
    await typeInEditor("main.tex", "mine ");
    elsewhere(p, { "main.tex": "theirs\n" });
    await waitFor(() => expect(alert()?.textContent).toContain("main.tex was changed outside Pendulum. Your edits are in the editor"));
    expect(await text("main.tex")).toBe("mine one\ntwo\nthree\n");

    await userEvent.click(button("Resolve main.tex…", alert()!));
    const box = await screen.findByRole("dialog", { name: "Which version of main.tex?" });
    await within(box).findByText("theirs");
    expect(within(box).getByText("mine", { exact: false })).toBeTruthy();
    elsewhere(p, { "main.tex": "theirs, later\n" });
    await within(box).findByText("theirs, later");
    await userEvent.click(button("Keep Both", box));
    await shows("main.tex", "theirs, later\n");
    expect(p.entries.get("main-recovered.tex")).toBe("mine one\ntwo\nthree\n");
    expect(p.entries.get("main.tex")).toBe("theirs, later\n");
    expect(alert()).toBeNull();
  });

  it("is saved again by itself once the other change is taken back", async () => {
    const p = await open(fakeProject(FILES), { saveMs: 150, keepMs: 10 });
    await typeInEditor("main.tex", "mine ");
    elsewhere(p, { "main.tex": "theirs\n" });
    await waitFor(() => expect(alert()).not.toBeNull());
    await act(() => new Promise((resolve) => setTimeout(resolve, 250)));
    expect(p.entries.get("main.tex")).toBe("theirs\n");
    elsewhere(p, { "main.tex": FILES["main.tex"] });
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("mine one\ntwo\nthree\n"));
    expect(alert()).toBeNull();
  });
});

describe("the choice between two versions", () => {
  async function asked(path = "main.tex") {
    await waitFor(() => expect(alert()).not.toBeNull());
    await userEvent.click(button(`Resolve ${path}…`, alert()!));
    const box = await screen.findByRole("dialog", { name: `Which version of ${path}?` });
    await within(box).findByRole("button", { name: "Keep Both" });
    return box;
  }
  async function conflict() {
    const p = await open(fakeProject(FILES));
    await typeInEditor("main.tex", "mine ");
    elsewhere(p, { "main.tex": "theirs\n" });
    return { p, box: await asked() };
  }

  it("goes on about a file whose name changed case meanwhile", async () => {
    const { p } = await conflict();
    const { readText } = p.platform;
    p.platform.readText = (path) => readText(path === "main.tex" ? "Main.tex" : path); // as such disks do
    elsewhere(p, { "main.tex": null, "Main.tex": "theirs\n" });
    const box = await screen.findByRole("dialog", { name: "Which version of Main.tex?" });
    await userEvent.click(await within(box).findByRole("button", { name: "Use My Version" }));
    await waitFor(() => expect(p.entries.get("Main.tex")).toBe("mine one\ntwo\nthree\n"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("goes away with the file, and holds nothing up", async () => {
    const p = await open(fakeProject({ ...FILES, "pendulum.json": "{}" }), QUICK);
    await openFile("pendulum.json");
    await typeInEditor("pendulum.json", " ");
    elsewhere(p, { "pendulum.json": "{ }" });
    await asked("pendulum.json");
    elsewhere(p, { "pendulum.json": " {}" }); // the same as here, so it is saved,
    await settle();
    elsewhere(p, { "pendulum.json": null }); // and there is nothing to keep once it is gone
    await waitFor(() => expect(screen.queryByRole("tab", { name: /pendulum.json/ })).toBeNull());
    expect(screen.queryByRole("dialog")).toBeNull();
    await typeInEditor("main.tex", "saved ");
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("saved one\ntwo\nthree\n"));
  });

  it("shows what is on disk by then, not what it was when the dialog read it", async () => {
    const { p, box } = await conflict();
    const { readText } = p.platform;
    const late: Array<() => void> = [];
    let slow = true;
    p.platform.readText = async (path) => {
      const file = await readText(path);
      if (slow && late.length === 0) await new Promise<void>((resolve) => late.push(resolve)); // the dialog is first
      return file;
    };
    elsewhere(p, { "main.tex": "newer\n" });
    await settle();
    slow = false;
    expect(within(box).queryByText("newer")).toBeNull();
    await userEvent.click(button("Use Version on Disk", box));
    await shows("main.tex", "newer\n");
    expect(alert()).toBeNull();
  });

  it("shows what is on disk once mine has its own file", async () => {
    const { p, box } = await conflict();
    const { writeCopy } = p.platform;
    p.platform.writeCopy = async (...args) => {
      elsewhere(p, { "main.tex": "newer\n" });
      await new Promise((resolve) => setTimeout(resolve, 60)); // noticed, and looked at
      return writeCopy(...args);
    };
    await userEvent.click(button("Keep Both", box));
    await shows("main.tex", "newer\n");
    expect(p.entries.get("main-recovered.tex")).toBe("mine one\ntwo\nthree\n");
    expect(alert()).toBeNull();
  });

  it("is settled under the new name when that changed while mine got its own file", async () => {
    const { p, box } = await conflict();
    const { readText, writeCopy } = p.platform;
    let answer = () => {};
    const late = new Promise<void>((resolve) => (answer = resolve));
    p.platform.writeCopy = (_, mine) => late.then(() => writeCopy("Main.tex", mine)); // to such disks the old name is taken
    await userEvent.click(button("Keep Both", box));
    p.platform.readText = (path) => readText(path === "main.tex" ? "Main.tex" : path); // as disks that ignore case do
    elsewhere(p, { "main.tex": null, "Main.tex": "newer\n" });
    await screen.findByRole("dialog", { name: "Which version of Main.tex?" });
    answer();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await shows("Main.tex", "newer\n");
    expect(p.entries.get("Main-recovered.tex")).toBe("mine one\ntwo\nthree\n");
    expect(alert()).toBeNull();
    await typeInEditor("Main.tex", "more, ");
    fireEvent.keyDown((await editorView("Main.tex")).contentDOM, { key: "s", ctrlKey: true });
    await waitFor(() => expect(p.entries.get("Main.tex")).toBe("more, newer\n"));
  });

  it("leaves what is written after it was cancelled alone", async () => {
    const { p, box } = await conflict();
    const { writeCopy } = p.platform;
    let answer = () => {};
    const late = new Promise<void>((resolve) => (answer = resolve));
    p.platform.writeCopy = (...args) => late.then(() => writeCopy(...args));
    await userEvent.click(button("Keep Both", box));
    await userEvent.click(button("Cancel", box));
    await typeInEditor("main.tex", "more, ");
    answer();
    await waitFor(() => expect(p.entries.get("main-recovered.tex")).toBe("mine one\ntwo\nthree\n"));
    await settle();
    expect(await text("main.tex")).toContain("more, ");
    expect(alert()).not.toBeNull();
  });
});

describe("notices", () => {
  it("of the window's own saves, late or twice, change nothing and read no settings", async () => {
    const readInfo = vi.fn(async () => sampleWorkspace());
    const p = await open(fakeProject(FILES, { readInfo }), QUICK);
    readInfo.mockClear();
    const listFolder = vi.spyOn(p.platform, "listFolder");
    await typeInEditor("main.tex", "edit ");
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("edit one\ntwo\nthree\n"));
    elsewhere(p, {}, { paths: ["main.tex"] });
    await typeInEditor("main.tex", "more ");
    elsewhere(p, {}, { paths: ["main.tex"] });
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("more edit one\ntwo\nthree\n"));
    elsewhere(p, {}, { paths: ["main.tex"] });
    await settle();
    expect(await text("main.tex")).toBe("more edit one\ntwo\nthree\n");
    expect(alert()).toBeNull();
    expect(readInfo).not.toHaveBeenCalled();
    expect(listFolder).not.toHaveBeenCalled();
  });

  it("that come while the disk is being read lead to another look, so the last state shows", async () => {
    const p = fakeProject(FILES);
    const { readText } = p.platform;
    await open(p);
    const waiting: (() => void)[] = [];
    p.platform.readText = async (path) => {
      const file = await readText(path); // what it reads now, told only later
      await new Promise<void>((resolve) => waiting.push(resolve));
      return file;
    };
    elsewhere(p, { "main.tex": "second\n" });
    await waitFor(() => expect(waiting).toHaveLength(1));
    elsewhere(p, { "main.tex": "third\n" });
    elsewhere(p, { "main.tex": "fourth\n" });
    await settle();
    expect(waiting, "one look at a time").toHaveLength(1);
    act(() => waiting[0]!());
    await waitFor(() => expect(waiting).toHaveLength(2));
    act(() => waiting[1]!());
    await shows("main.tex", "fourth\n");
    await settle();
    expect(waiting).toHaveLength(2);
  });

  it("from before the project was loaded are made up for once it is", async () => {
    const p = fakeProject(FILES);
    const { readPdf } = p.platform;
    let release = () => {};
    p.platform.readPdf = async (path) => {
      await new Promise<void>((resolve) => (release = resolve));
      return readPdf(path);
    };
    const opened = openWorkspace(p);
    await settle();
    elsewhere(p, { "main.tex": "changed while opening\n" });
    act(() => release());
    await opened;
    await shows("main.tex", "changed while opening\n");
  });

  it("are not needed when the window is used again", async () => {
    const p = await open(fakeProject(FILES));
    p.entries.set("main.tex", "from a network drive\n");
    p.entries.set("new.tex", "");
    fireEvent.focus(window);
    await shows("main.tex", "from a network drive\n");
    await item("new.tex");
  });

  it("are asked for again after watching failed, and everything is looked at", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const p = fakeProject(FILES);
    const { watchFiles } = p.platform;
    const watch = vi.fn(watchFiles).mockRejectedValueOnce(new PlatformError("io", "no threads"));
    p.platform.watchFiles = watch;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"], shouldAdvanceTime: true });
    try {
      await openWorkspace(p);
      expect(watch).toHaveBeenCalledTimes(1);
      await act(() => vi.advanceTimersByTimeAsync(5_000));
      expect(watch).toHaveBeenCalledTimes(2);
      expect(watch.mock.calls[1]![0]).not.toBe(watch.mock.calls[0]![0]);
      elsewhere(p, { "main.tex": "noticed\n" });
      await shows("main.tex", "noticed\n");
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("the rest of the workspace", () => {
  it("shows files and folders that come and go", async () => {
    const p = await open(fakeProject(FILES));
    await expandPath("chapters");
    await item("intro.tex");
    elsewhere(p, { "chapters/method.tex": "Method\n" });
    await item("method.tex");
    elsewhere(p, { "chapters/method.tex": null, "chapters/results.tex": "Method\n" });
    await waitFor(() => expect(names()).toEqual(["chapters", "intro.tex", "results.tex", "main.tex"]));
    for (const path of ["chapters", "chapters/intro.tex", "chapters/results.tex"]) p.entries.delete(path);
    elsewhere(p, {}, { paths: ["chapters"] });
    await waitFor(() => expect(names()).toEqual(["main.tex"]));
  });

  it("follows the settings, and an open tab of their file", async () => {
    let info = sampleWorkspace();
    const p = await open(fakeProject({ ...FILES, "pendulum.json": "{}" }, { readInfo: async () => info }));
    await openFile("pendulum.json");
    info = sampleWorkspace({ mainFile: "chapters/intro.tex", settings: { ...info.settings, mainFile: "chapters/intro.tex" } });
    elsewhere(p, { "pendulum.json": '{ "mainFile": "chapters/intro.tex" }' });
    await shows("pendulum.json", '{ "mainFile": "chapters/intro.tex" }');
    await expandPath("chapters");
    expect((await item("intro.tex")).textContent).toContain("main");
  });

  it("marks unsaved settings whose file is gone", async () => {
    const p = await open(fakeProject({ ...FILES, "pendulum.json": "{}" }));
    await openFile("pendulum.json");
    await typeInEditor("pendulum.json", " ");
    elsewhere(p, { "pendulum.json": null });
    await waitFor(() => expect(alert()?.textContent).toContain("pendulum.json was deleted or moved"));
    expect(await text("pendulum.json")).toBe(" {}");
  });

  it("shows a PDF once there is one", async () => {
    const readPdf = vi.fn().mockRejectedValue(new PlatformError("notFound", "none"));
    const p = await open(fakeProject(FILES, { readPdf }));
    expect(screen.getByText(/No PDF yet/)).toBeTruthy();
    readPdf.mockResolvedValue(new Uint8Array([1]));
    elsewhere(p, { "main.pdf": "" });
    await waitFor(() => expect(screen.queryByText(/No PDF yet/)).toBeNull());
    readPdf.mockClear();
    elsewhere(p, {}, { paths: ["main.pdf"] });
    await settle();
    expect(readPdf, "one on screen keeps its place").not.toHaveBeenCalled();
  });

  it("shows projects opened in another window in the open Recent menu", async () => {
    const recentProjects = vi.fn(async () => [{ path: "/a", name: "Paper A", openedAt: 1, available: true }]);
    const p = await open(fakeProject(FILES, { recentProjects }));
    await userEvent.click(button(/^Recent/));
    const first = await screen.findByRole("menuitem", { name: /Paper A/ });
    await waitFor(() => expect(document.activeElement).toBe(first));
    recentProjects.mockResolvedValue([
      { path: "/b", name: "Paper B", openedAt: 2, available: true },
      { path: "/a", name: "Paper A", openedAt: 1, available: true },
    ]);
    act(() => p.platform.filesChanged({ shared: true }));
    await screen.findByRole("menuitem", { name: /Paper B/ });
    expect(document.activeElement?.textContent).toContain("Paper A");
  });
});

describe("a project another window has open", () => {
  /** Read-only until `free` is called. */
  async function readOnly(overrides = {}) {
    let owned = false;
    let taken = true;
    const p = fakeProject(FILES, overrides);
    const info = async () => sampleWorkspace({ readOnly: !owned });
    p.platform.openWorkspace = p.platform.readInfo = info;
    const listRecovery = vi.spyOn(p.platform, "listRecovery");
    p.platform.claimProject = async () => {
      if (taken) throw new PlatformError("readOnly", "taken");
      owned = true;
      return info();
    };
    await open(p, QUICK);
    return { p, listRecovery, free: () => (taken = false) };
  }
  const notice = () => screen.queryByRole("status", { name: "Read-only project" });

  it("can be read, and follows the other window, but not changed", async () => {
    const { p, listRecovery } = await readOnly();
    expect(notice()?.textContent).toContain("open in another Pendulum window");
    expect(listRecovery, "what the other window keeps is no leftover").not.toHaveBeenCalled();
    await typeInEditor("main.tex", "mine ");
    expect(await text("main.tex")).toBe(FILES["main.tex"]);
    expect((await editor("main.tex")).getAttribute("aria-readonly")).toBe("true");
    elsewhere(p, { "main.tex": "saved in the other window\n" });
    await shows("main.tex", "saved in the other window\n");

    for (const name of ["New file", "New folder"]) expect(button(name)).toHaveProperty("disabled", true);
    const row = await item("main.tex");
    row.focus();
    await userEvent.keyboard("{F2}{Delete}");
    expect(screen.queryByRole("dialog")).toBeNull();
    await userEvent.pointer({ keys: "[MouseRight]", target: row });
    expect(screen.getAllByRole("menuitem").map((entry) => entry.textContent)).toEqual(["Open"]);
    await userEvent.keyboard("{Escape}");

    await userEvent.click(button(/LaTeX|TeX Live/));
    const settings = await screen.findByRole("dialog", { name: "Compile Settings" });
    expect(within(settings).getByText(/open in another Pendulum window/)).toBeTruthy();
    expect(within(settings).getByRole("checkbox", { name: /Trust this project/ })).toHaveProperty("disabled", true);
  });

  it("can be edited here once the other window is gone, with what it left behind", async () => {
    const { p, free, listRecovery } = await readOnly();
    await userEvent.click(button("Edit Here"));
    await screen.findByText(/still open in another Pendulum window/);
    expect(notice()).not.toBeNull();

    free();
    p.entries.set("main.tex", "its last save\n");
    p.journal.set("1", { id: "1", path: "chapters/intro.tex", text: "unsaved", version: "x" });
    await userEvent.click(button("Edit Here"));
    await screen.findByRole("dialog", { name: "Your unsaved work is safe" });
    expect(listRecovery).toHaveBeenCalled();
    expect(notice()).toBeNull();
    await userEvent.click(button("Decide Later"));
    await shows("main.tex", "its last save\n");
    await typeInEditor("main.tex", "mine, and ");
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("mine, and its last save\n"));
  });

  it("can't be edited here before what the other window wrote last is shown", async () => {
    const { p, free } = await readOnly();
    free();
    p.entries.set("main.tex", "its last save\n");
    const { readText } = p.platform;
    let answer = () => {};
    const late = new Promise<void>((resolve) => (answer = resolve));
    p.platform.readText = (path) => late.then(() => readText(path));
    await userEvent.click(button("Edit Here"));
    await settle();
    await typeInEditor("main.tex", "too early ");
    expect(await text("main.tex")).toBe(FILES["main.tex"]);
    answer();
    await shows("main.tex", "its last save\n");
    await waitFor(() => expect(notice()).toBeNull());
    await typeInEditor("main.tex", "mine, and ");
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("mine, and its last save\n"));
    expect(alert()).toBeNull();
  });

  it("says so when what the other window left behind can't be listed", async () => {
    const { p, free } = await readOnly();
    free();
    p.platform.listRecovery = async () => {
      throw new PlatformError("io", "the disk is broken");
    };
    await userEvent.click(button("Edit Here"));
    await screen.findByText(/can edit this project here now, but .* can't be listed: the disk is broken/);
    expect(notice()).toBeNull();
  });
});
