// Autosave, conflicts with the disk and recovery after a crash, through the whole workspace.
import { act, cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type Platform, PlatformError } from "../platform";
import { versionOf } from "../test/fakePlatform";
import { type FakeProject, fakeProject } from "../test/fakeProject";
import { contextMenu, editor, editorView, expandPath, item, openWorkspace, typeInEditor } from "../test/workspace";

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

afterEach(cleanup);

const FILES = { "main.tex": "Main\n", "chapters/intro.tex": "Intro\n", "chapters/method.tex": "Method\n" };
/** Autosave that is quick enough to wait for. */
const QUICK = { saveMs: 40, keepMs: 10 };
/** Long enough for a test to act before the save that is due. */
const SLOW = { saveMs: 1500, keepMs: 10 };
/** Text is kept, but never saved: the state a crash finds. */
const NEVER_SAVED = { saveMs: 2 ** 30, keepMs: 10 };

const button = (name: string | RegExp, within_: HTMLElement = document.body) => within(within_).getByRole("button", { name });
const dialog = (name: string | RegExp) => screen.findByRole("dialog", { name });
const noDialog = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
const text = async (path: string) => (await editorView(path)).state.doc.toString();
const tabs = () => screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"));
const keptTexts = (p: FakeProject) => Object.fromEntries([...p.journal.values()].map((e) => [e.path, e.text]));

async function openFile(path: string) {
  await expandPath(path.split("/").slice(0, -1).join("/"));
  await userEvent.click(await item(path.split("/").at(-1)!));
  await editor(path);
}

/** The app dies, and starts again with the project as `files` has it. */
async function restart(p: FakeProject, changes: Record<string, string | null> = {}, overrides: Partial<Platform> = {}) {
  cleanup();
  const files: Record<string, string> = {};
  for (const [path, contents] of p.entries) if (contents !== null) files[path] = contents;
  for (const [path, contents] of Object.entries(changes)) {
    if (contents === null) delete files[path];
    else files[path] = contents;
  }
  return openWorkspace(fakeProject(files, overrides, p), NEVER_SAVED);
}

/** A session that died with unsaved edits in main.tex and intro.tex. */
async function crashed() {
  const p = await openWorkspace(fakeProject(FILES), NEVER_SAVED);
  await typeInEditor("main.tex", "% main\n");
  await openFile("chapters/intro.tex");
  await typeInEditor("chapters/intro.tex", "% intro\n");
  await waitFor(() => expect(keptTexts(p)).toEqual({ "main.tex": "% main\nMain\n", "chapters/intro.tex": "% intro\nIntro\n" }));
  return p;
}

describe("autosave", () => {
  it("saves edits by itself, quietly, and keeps nothing for recovery afterwards", async () => {
    const p = await openWorkspace(fakeProject(FILES), QUICK);
    await typeInEditor("main.tex", "% edit\n");
    expect(tabs()).toEqual(["main.tex, unsaved changes"]);
    await waitFor(() => expect(tabs()).toEqual(["main.tex"]));
    expect(p.entries.get("main.tex")).toBe("% edit\nMain\n");
    await waitFor(() => expect(p.journal.size).toBe(0));
    expect(screen.queryByText(/^Saved/)).toBeNull();
  });

  it("says why when it can't, and keeps the edits for recovery", async () => {
    const p = fakeProject(FILES);
    p.readOnly.add("");
    await openWorkspace(p, QUICK);
    await typeInEditor("main.tex", "% edit\n");
    expect((await screen.findByRole("alert")).textContent).toMatch(/main\.tex wasn't saved: .*permission denied.*still in the editor/);
    await waitFor(() => expect(keptTexts(p)).toEqual({ "main.tex": "% edit\nMain\n" }));
    expect(tabs()).toEqual(["main.tex, unsaved changes"]);
  });

  it("leaves the bundled sample alone until the user saves", async () => {
    const p = fakeProject(FILES);
    const info = await p.platform.openWorkspace();
    p.platform.openWorkspace = async () => ({ ...info, autosave: false });
    await openWorkspace(p, QUICK);
    await typeInEditor("main.tex", "% edit\n");
    await waitFor(() => expect(p.journal.size).toBe(1));
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(p.entries.get("main.tex")).toBe("Main\n");
    await userEvent.click(button("Save"));
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("% edit\nMain\n"));
  });

  it("touches nothing in measurement runs", async () => {
    const listRecovery = vi.fn();
    const p = fakeProject(FILES, { diagnostics: "measure", listRecovery });
    await openWorkspace(p, QUICK);
    await typeInEditor("main.tex", "% edit\n");
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(p.entries.get("main.tex")).toBe("Main\n");
    expect(p.journal.size).toBe(0);
    expect(listRecovery).not.toHaveBeenCalled();
  });

  it("waits while the user is asked about unsaved changes, and Don't Save keeps nothing", async () => {
    const p = await openWorkspace(fakeProject(FILES), SLOW);
    await typeInEditor("main.tex", "% edit\n");
    await userEvent.click(button("Close main.tex"));
    const box = await dialog("Save changes to main.tex?");
    await new Promise((resolve) => setTimeout(resolve, SLOW.saveMs + 100));
    expect(p.entries.get("main.tex")).toBe("Main\n");
    await userEvent.click(button("Don't Save", box));
    await noDialog();
    await waitFor(() => expect(p.journal.size).toBe(0));
    expect(p.entries.get("main.tex")).toBe("Main\n");
  });

  it("saves unsaved changes before a file goes to the Trash", async () => {
    const p = fakeProject(FILES);
    const trashEntry = p.platform.trashEntry;
    let trashed: string | null | undefined;
    p.platform.trashEntry = (path) => {
      trashed = p.entries.get("chapters/intro.tex");
      return trashEntry(path);
    };
    await openWorkspace(p, NEVER_SAVED);
    await openFile("chapters/intro.tex");
    await typeInEditor("chapters/intro.tex", "% edit\n");
    await contextMenu("chapters", /move to trash/i);
    await userEvent.click(button("Move to Trash", await dialog("Move chapters to the Trash?")));
    await screen.findByText(/^Moved chapters to the Trash\. You can restore it from there\.$/);
    expect(trashed).toBe("% edit\nIntro\n");
    await waitFor(() => expect(p.journal.size).toBe(0));
  });

  it("keeps changes for recovery that couldn't be saved before the file went to the Trash", async () => {
    const p = await openWorkspace(fakeProject(FILES), NEVER_SAVED);
    await openFile("chapters/intro.tex");
    await typeInEditor("chapters/intro.tex", "% mine\n");
    p.entries.set("chapters/intro.tex", "Theirs\n");
    await contextMenu("chapters", /move to trash/i);
    await userEvent.click(button("Move to Trash", await dialog("Move chapters to the Trash?")));
    await screen.findByText(/Changes to chapters\/intro\.tex that couldn't be saved are kept for recovery/);
    expect(keptTexts(p)).toEqual({ "chapters/intro.tex": "% mine\nIntro\n" });
    await userEvent.click(await screen.findByRole("button", { name: "Recover…" })); // without a restart
    await userEvent.click(button("Restore File: chapters/intro.tex", await dialog("Recover your work")));
    await waitFor(() => expect(p.entries.get("intro.tex")).toBe("% mine\nIntro\n"));
  });

  it("doesn't trash a file whose changes can be neither saved nor kept", async () => {
    const p = await openWorkspace(
      fakeProject(FILES, { writeRecovery: () => Promise.reject(new Error("the disk is full")) }),
      NEVER_SAVED,
    );
    await openFile("chapters/intro.tex");
    await typeInEditor("chapters/intro.tex", "% mine\n");
    p.entries.set("chapters/intro.tex", "Theirs\n");
    await contextMenu("chapters", /move to trash/i);
    await userEvent.click(button("Move to Trash", await dialog("Move chapters to the Trash?")));
    await screen.findByText(/chapters wasn't moved to the Trash, because changes to chapters\/intro\.tex can't be saved or kept/);
    expect(p.trashed).toEqual([]);
    expect(await text("chapters/intro.tex")).toBe("% mine\nIntro\n");
    expect(tabs()).toContain("intro.tex, unsaved changes");
  });

  it("doesn't trash a file when cancelled while its changes are being saved", async () => {
    const p = fakeProject(FILES);
    const writeText = p.platform.writeText;
    let finish = () => {};
    p.platform.writeText = async (...args) => {
      await new Promise<void>((resolve) => (finish = resolve));
      return writeText(...args);
    };
    await openWorkspace(p, NEVER_SAVED);
    await openFile("chapters/intro.tex");
    await typeInEditor("chapters/intro.tex", "% mine\n");
    await contextMenu("chapters", /move to trash/i);
    const box = await dialog("Move chapters to the Trash?");
    await userEvent.click(button("Move to Trash", box));
    await userEvent.click(button("Cancel", box));
    await act(async () => finish());
    await waitFor(() => expect(tabs()).toEqual(["main.tex", "intro.tex"]));
    expect(p.trashed).toEqual([]);
  });

  it("holds a save back while its file is being moved, then writes it to the new path", async () => {
    const writes: string[] = [];
    const p = fakeProject(FILES);
    const { moveEntry, writeText } = p.platform;
    let finish = () => {};
    p.platform.moveEntry = async (from, to) => {
      await new Promise<void>((resolve) => (finish = resolve));
      return moveEntry(from, to);
    };
    p.platform.writeText = (path, ...rest) => {
      writes.push(path);
      return writeText(path, ...rest);
    };
    await openWorkspace(p, SLOW);
    await openFile("chapters/intro.tex");
    await contextMenu("intro.tex", /rename or move/i);
    const box = await dialog(/Rename or Move/);
    const input = within(box).getByRole("textbox");
    await userEvent.clear(input);
    await userEvent.type(input, "chapters/one.tex");
    await typeInEditor("chapters/intro.tex", "% edit\n");
    await userEvent.click(button("Rename or Move", box));
    await new Promise((resolve) => setTimeout(resolve, SLOW.saveMs + 100));
    expect(writes).toEqual([]);
    await act(async () => finish());
    await waitFor(() => expect(p.entries.get("chapters/one.tex")).toBe("% edit\nIntro\n"));
    expect(writes).toEqual(["chapters/one.tex"]);
    expect(p.entries.has("chapters/intro.tex")).toBe(false);
  });

  it("finishes writing before another project opens", async () => {
    const p = fakeProject(FILES);
    let finish = () => {};
    let writing = false;
    p.platform.writeText = async (path, contents) => {
      writing = true;
      await new Promise<void>((resolve) => (finish = resolve));
      p.entries.set(path, contents);
      return versionOf(contents);
    };
    const chooseProject = vi.fn(async () => null);
    p.platform.chooseProject = chooseProject;
    await openWorkspace(p, QUICK);
    await typeInEditor("main.tex", "% edit\n");
    await waitFor(() => expect(writing).toBe(true));
    await userEvent.click(button("Open Folder…"));
    await screen.findByText(/Finishing saving/);
    expect(chooseProject).not.toHaveBeenCalled();
    await act(async () => finish());
    await waitFor(() => expect(chooseProject).toHaveBeenCalledTimes(1));
    expect(p.entries.get("main.tex")).toBe("% edit\nMain\n");
  });
});

describe("a file changed on disk under unsaved edits", () => {
  async function conflict(theirs: string | null = "Theirs\n") {
    const p = await openWorkspace(fakeProject(FILES), QUICK);
    // No watcher: only the save finds out.
    if (theirs === null) p.entries.delete("main.tex");
    else p.entries.set("main.tex", theirs);
    await typeInEditor("main.tex", "% mine\n");
    const alert = await screen.findByRole("alert", { name: "Files changed outside Pendulum" });
    await userEvent.click(button("Resolve main.tex…", alert));
    return { p, alert, box: await dialog("Which version of main.tex?") };
  }

  it("is never overwritten by itself, and the edits are kept for recovery", async () => {
    const { p, alert, box } = await conflict();
    expect(alert.textContent).toMatch(/main\.tex was changed outside Pendulum/);
    expect((await within(box).findByRole("region", { name: "Your version" })).textContent).toContain("% mine");
    expect(within(box).getByRole("region", { name: "On disk now" }).textContent).toContain("Theirs");
    await userEvent.keyboard("{Escape}");
    await noDialog();
    await typeInEditor("main.tex", "% more\n");
    await waitFor(() => expect(keptTexts(p)).toEqual({ "main.tex": "% more\n% mine\nMain\n" }));
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(p.entries.get("main.tex")).toBe("Theirs\n");
  });

  it("Keep Both writes the edits to a new file and shows the one on disk", async () => {
    const { p, box } = await conflict();
    await userEvent.click(await within(box).findByRole("button", { name: "Keep Both" }));
    await noDialog();
    expect(p.entries.get("main.tex")).toBe("Theirs\n");
    expect(p.entries.get("main-recovered.tex")).toBe("% mine\nMain\n");
    expect(await text("main.tex")).toBe("Theirs\n");
    expect(tabs()).toEqual(["main.tex"]);
    expect(screen.queryByRole("alert")).toBeNull();
    await waitFor(() => expect(p.journal.size).toBe(0));
  });

  it("Use My Version replaces the version that was shown", async () => {
    const { p, box } = await conflict();
    await userEvent.click(await within(box).findByRole("button", { name: "Use My Version" }));
    await noDialog();
    expect(p.entries.get("main.tex")).toBe("% mine\nMain\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("Use My Version asks again when the file changed once more", async () => {
    const { p, box } = await conflict();
    const use = await within(box).findByRole("button", { name: "Use My Version" });
    p.entries.set("main.tex", "Newer still\n");
    await userEvent.click(use);
    await noDialog();
    expect(p.entries.get("main.tex")).toBe("Newer still\n");
    expect(await screen.findByRole("alert", { name: "Files changed outside Pendulum" })).toBeTruthy();
    expect(await text("main.tex")).toBe("% mine\nMain\n");
  });

  it("Use Version on Disk takes it, and undo brings the edits back", async () => {
    const { p, box } = await conflict();
    await userEvent.click(await within(box).findByRole("button", { name: "Use Version on Disk" }));
    await noDialog();
    expect(await text("main.tex")).toBe("Theirs\n");
    expect(p.entries.get("main.tex")).toBe("Theirs\n");
  });

  it("can be kept as a copy when the version on disk can't be read as text", async () => {
    const p = fakeProject(FILES);
    const readText = p.platform.readText;
    let binary = false;
    p.platform.readText = async (path) => {
      if (binary && path === "main.tex") throw new PlatformError("notText", "main.tex is not UTF-8 text");
      return readText(path);
    };
    await openWorkspace(p, QUICK);
    binary = true;
    p.entries.set("main.tex", "\u0000");
    await typeInEditor("main.tex", "% mine\n");
    await userEvent.click(await screen.findByRole("button", { name: "Resolve main.tex…" }));
    const box = await dialog("Which version of main.tex?");
    await userEvent.click(await within(box).findByRole("button", { name: "Keep Both" }));
    await noDialog();
    expect(p.entries.get("main.tex")).toBe("\u0000");
    expect(p.entries.get("main-recovered.tex")).toBe("% mine\nMain\n");
    await waitFor(() => expect(tabs()).toEqual(["main-recovered.tex"]));
    expect(screen.queryByRole("alert", { name: "Files changed outside Pendulum" })).toBeNull();
  });

  it("is not brought back by a save when it was deleted, only by Restore File", async () => {
    const { p, alert, box } = await conflict(null);
    expect(alert.textContent).toMatch(/main\.tex was deleted or moved outside Pendulum/);
    expect(p.entries.has("main.tex")).toBe(false);
    await userEvent.click(await within(box).findByRole("button", { name: "Restore File" }));
    await noDialog();
    expect(p.entries.get("main.tex")).toBe("% mine\nMain\n");
    expect(tabs()).toEqual(["main.tex"]);
  });
});

describe("recovery after a crash", () => {
  it("offers each file's edits, and restoring one leaves the other for later", async () => {
    const p = await restart(await crashed());
    const box = await dialog("Recover your work");
    expect(within(box).getAllByRole("heading", { level: 3 }).map((h) => h.textContent).sort()).toEqual([
      "chapters/intro.tex",
      "main.tex",
    ]);
    expect(document.activeElement).toBe(button("Decide Later", box));
    expect(p.entries.get("main.tex")).toBe("Main\n"); // nothing happens by itself
    await userEvent.click(button("Restore: chapters/intro.tex", box));
    expect(await text("chapters/intro.tex")).toBe("% intro\nIntro\n");
    await waitFor(() => expect(screen.queryByRole("button", { name: "Restore: chapters/intro.tex" })).toBeNull());
    expect(tabs()).toEqual(["main.tex", "intro.tex, unsaved changes"]);
    // It is unsaved, so this session keeps it now, once; the other entry is as it was.
    expect(keptTexts(p)).toEqual({ "main.tex": "% main\nMain\n", "chapters/intro.tex": "% intro\nIntro\n" });
    expect(p.journal.size).toBe(2);

    await userEvent.click(button("Decide Later", box));
    await noDialog();
    await userEvent.click(button("Recover…"));
    const again = await dialog("Recover your work");
    expect(within(again).getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["main.tex"]);

    // And it survives a second crash.
    const third = await restart(p);
    await dialog("Recover your work");
    expect(third.journal.size).toBe(2);
  });

  it("saves restored edits like any others", async () => {
    const p = await crashed();
    cleanup();
    const files = { ...FILES };
    const next = await openWorkspace(fakeProject(files, {}, p), QUICK);
    const box = await dialog("Recover your work");
    await userEvent.click(button("Restore: main.tex", box));
    await waitFor(() => expect(next.entries.get("main.tex")).toBe("% main\nMain\n"));
    await waitFor(() => expect(keptTexts(next)).toEqual({ "chapters/intro.tex": "% intro\nIntro\n" }));
  });

  it("discards one entry only after asking, and nothing else", async () => {
    const p = await restart(await crashed());
    const box = await dialog("Recover your work");
    await userEvent.click(button("Discard: main.tex", box));
    expect(p.journal.size).toBe(2);
    await userEvent.click(button("Keep Them", box));
    await userEvent.click(button("Discard: main.tex", box));
    await userEvent.click(button("Delete Edits: main.tex", box));
    await waitFor(() => expect(keptTexts(p)).toEqual({ "chapters/intro.tex": "% intro\nIntro\n" }));
    expect(p.entries.get("main.tex")).toBe("Main\n");
    expect(await dialog("Recover your work")).toBeTruthy();
  });

  it("shows both versions when the disk has a newer one, and keeps both", async () => {
    const p = await restart(await crashed(), { "main.tex": "Newer\n" });
    const box = await dialog("Recover your work");
    expect(within(box).getByText(/changed by something else since.*Both versions are still here/)).toBeTruthy();
    await userEvent.click(button("Compare", box));
    expect((await within(box).findByRole("region", { name: "Unsaved edits" })).textContent).toContain("% main");
    expect(within(box).getByRole("region", { name: "On disk now" }).textContent).toContain("Newer");
    await userEvent.click(button("Keep Both: main.tex", box));
    await waitFor(() => expect(p.entries.get("main-recovered.tex")).toBe("% main\nMain\n"));
    expect(p.entries.get("main.tex")).toBe("Newer\n");
    await waitFor(() => expect(keptTexts(p)).toEqual({ "chapters/intro.tex": "% intro\nIntro\n" }));
  });

  it("can put the edits over the newer version, which undo brings back", async () => {
    const p = await restart(await crashed(), { "main.tex": "Newer\n" });
    const box = await dialog("Recover your work");
    await userEvent.click(button("Use Unsaved Edits: main.tex", box));
    await waitFor(async () => expect(await text("main.tex")).toBe("% main\nMain\n"));
    expect(p.entries.get("main.tex")).toBe("Newer\n");
    await userEvent.click(button("Decide Later", box));
    await userEvent.click(button("Save"));
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("% main\nMain\n"));
  });

  it.each(["chapters/intro.tex", "main.tex"])("never puts edits to %s over a version the user hasn't seen", async (path) => {
    // One of them is open in a tab already, the other isn't.
    const p = await crashed();
    cleanup();
    const next = await openWorkspace(fakeProject(FILES, {}, p), QUICK);
    const box = await dialog("Recover your work");
    next.entries.set(path, "Newer\n"); // after it was listed as unchanged
    await userEvent.click(button(`Restore: ${path}`, box));
    expect((await within(box).findByRole("alert")).textContent).toMatch(/was changed on disk just now/);
    await within(box).findByRole("button", { name: `Keep Both: ${path}` }); // listed as changed now
    next.entries.set(path, "Newest\n");
    await userEvent.click(button(`Use Unsaved Edits: ${path}`, box));
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(next.entries.get(path)).toBe("Newest\n");
    expect(next.journal.size).toBe(2);
    // Now it is what the list says, so choosing the edits is the user's call.
    await waitFor(() => expect(button(`Use Unsaved Edits: ${path}`, box)).toHaveProperty("disabled", false));
    await userEvent.click(button(`Use Unsaved Edits: ${path}`, box));
    await waitFor(() => expect(next.entries.get(path)).toMatch(/^% (intro|main)\n/));
  });

  it("looks at the files again when the list is brought back", async () => {
    const p = await restart(await crashed());
    await userEvent.click(button("Decide Later", await dialog("Recover your work")));
    p.entries.set("chapters/intro.tex", "Newer\n");
    await userEvent.click(button("Recover…"));
    await within(await dialog("Recover your work")).findByRole("button", { name: "Keep Both: chapters/intro.tex" });
  });

  it("restores a file that is gone", async () => {
    const p = await restart(await crashed(), { "chapters/intro.tex": null });
    const box = await dialog("Recover your work");
    await userEvent.click(button("Restore File: chapters/intro.tex", box));
    await waitFor(() => expect(p.entries.get("chapters/intro.tex")).toBe("% intro\nIntro\n"));
    await waitFor(() => expect(keptTexts(p)).toEqual({ "main.tex": "% main\nMain\n" }));
  });

  it("keeps the entry when recovering fails, and says why", async () => {
    const p = await crashed();
    p.readOnly.add("");
    const next = await restart(p, { "main.tex": "Newer\n" }, { writeCopy: () => Promise.reject(new Error("the disk is full")) });
    const box = await dialog("Recover your work");
    await userEvent.click(button("Keep Both: main.tex", box));
    expect((await within(box).findByRole("alert")).textContent).toMatch(/the disk is full/);
    expect(next.journal.size).toBe(2);
  });

  it("puts back a file that was on its way to the Trash", async () => {
    const stranded = [{ id: "stage/refs.bib", name: "refs.bib", path: "refs.bib", kind: "file" as const }];
    const p = await openWorkspace(fakeProject(FILES, {}, { stranded }));
    const box = await dialog("Recover your work");
    expect(box.textContent).toMatch(/closed while moving this file to the Trash/);
    await userEvent.click(button("Put Back: refs.bib", box));
    await noDialog();
    expect(p.entries.has("refs.bib")).toBe(true);
    expect(await item("refs.bib")).toBeTruthy();
  });
});
