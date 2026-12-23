// Autosave, conflicts with the disk and recovery after a crash, through the whole workspace.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PlatformError } from "../platform";
import { type FakePlatform, versionOf } from "../test/fakePlatform";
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
async function restart(p: FakeProject, changes: Record<string, string | null> = {}, overrides: Partial<FakePlatform> = {}) {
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
    await userEvent.click(button("Restore", await dialog("Your unsaved work is safe")));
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
    const versions = await within(box).findByRole("region", { name: "Your edits" });
    expect(versions.textContent).toContain("Your edits: % mine");
    expect(versions.textContent).toContain("On disk: Theirs");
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
    expect((await within(box).findByRole("alert")).textContent).toContain("changed on disk by something else");
    await within(box).findByText("Newer still");
    expect(p.entries.get("main.tex")).toBe("Newer still\n");
    expect(await text("main.tex")).toBe("% mine\nMain\n");
    await userEvent.click(use);
    await noDialog();
    expect(p.entries.get("main.tex")).toBe("% mine\nMain\n");
    expect(screen.queryByRole("alert")).toBeNull();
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
  const recovery = () => dialog("Your unsaved work is safe");
  const rows = (box: HTMLElement) => within(box).getAllByRole("option").map((row) => row.getAttribute("title"));
  /** Choose what happens to a file: select its row, if there is a list, then the outcome. */
  async function choose(box: HTMLElement, path: string, outcome: string) {
    if (within(box).queryByRole("listbox")) {
      await userEvent.click(within(box).getAllByRole("option").find((row) => row.getAttribute("title") === path)!);
    }
    const choices = within(box).getByRole("radiogroup", { name: `What to do with ${path}` });
    await userEvent.click(within(choices).getByRole("radio", { name: outcome }));
  }

  it("restores everything with one press, and shows the file that was looked at", async () => {
    const p = await restart(await crashed());
    const box = await recovery();
    expect(rows(box).sort()).toEqual(["chapters/intro.tex", "main.tex"]);
    expect(document.activeElement).toBe(button("Restore All", box));
    expect(p.entries.get("main.tex")).toBe("Main\n"); // nothing happens by itself
    expect(p.journal.size).toBe(2);
    await userEvent.click(within(box).getByRole("option", { name: /intro\.tex/ }));
    expect((await within(box).findByRole("region", { name: "Your edits" })).textContent).toContain("% intro");
    await userEvent.click(button("Restore All", box));
    await noDialog();
    expect(tabs()).toEqual(["main.tex, unsaved changes", "intro.tex, unsaved changes"]);
    expect(await text("chapters/intro.tex")).toBe("% intro\nIntro\n");
    // Ready to write on, right after the recovered edit.
    expect((await editorView("chapters/intro.tex")).hasFocus).toBe(true);
    expect((await editorView("chapters/intro.tex")).state.selection.main.head).toBe("% intro\n".length);
    expect(screen.getByText("Restored your unsaved edits to 2 files.")).toBeTruthy();
    // They are unsaved, so this session keeps them now, once each.
    expect(keptTexts(p)).toEqual({ "main.tex": "% main\nMain\n", "chapters/intro.tex": "% intro\nIntro\n" });
    expect(p.journal.size).toBe(2);
  });

  it("leaves what the user puts off for later, also after another crash", async () => {
    const p = await restart(await crashed());
    const box = await recovery();
    await choose(box, "main.tex", "Later");
    await userEvent.click(button("Restore 1 of 2", box));
    await noDialog();
    expect(tabs()).toEqual(["main.tex", "intro.tex, unsaved changes"]);
    await userEvent.click(button("Recover…"));
    const again = await recovery();
    expect(within(again).getByRole("heading", { level: 3 }).textContent).toBe("main.tex");
    expect(button("Restore", again)).toHaveProperty("disabled", false); // the choice doesn't stick
    await userEvent.click(button("Decide Later", again));
    await noDialog();
    expect(p.journal.size).toBe(2);

    const third = await restart(p);
    await recovery();
    expect(third.journal.size).toBe(2);
  });

  it("saves restored edits like any others", async () => {
    const p = await crashed();
    cleanup();
    const next = await openWorkspace(fakeProject(FILES, {}, p), QUICK);
    const box = await recovery();
    await choose(box, "chapters/intro.tex", "Later");
    await userEvent.click(button("Restore 1 of 2", box));
    await waitFor(() => expect(next.entries.get("main.tex")).toBe("% main\nMain\n"));
    await waitFor(() => expect(keptTexts(next)).toEqual({ "chapters/intro.tex": "% intro\nIntro\n" }));
  });

  it("deletes edits only when told to twice, and says whose", async () => {
    const p = await restart(await crashed());
    const box = await recovery();
    await choose(box, "main.tex", "Discard");
    expect(within(box).getByText("main.tex", { selector: ".recovery-warned" })).toBeTruthy();
    await choose(box, "main.tex", "Restore"); // nothing left to reset
    expect(button("Discard All Edits", box)).toBeTruthy();
    await choose(box, "main.tex", "Discard");
    await userEvent.click(button("Reset Choices", box));
    expect(button("Restore All", box)).toBeTruthy();
    await choose(box, "main.tex", "Discard");
    expect(p.journal.size).toBe(2);
    await userEvent.click(button("Restore 1, Discard 1", box));
    await noDialog();
    expect(keptTexts(p)).toEqual({ "chapters/intro.tex": "% intro\nIntro\n" });
    expect(p.entries.get("main.tex")).toBe("Main\n");
    expect(await text("chapters/intro.tex")).toBe("% intro\nIntro\n");
  });

  it("can discard all edits, or those of the only file", async () => {
    const p = await restart(await crashed());
    let box = await recovery();
    await userEvent.click(button("Discard All Edits", box));
    expect(p.journal.size).toBe(2);
    await choose(box, "main.tex", "Later");
    await userEvent.click(button("Discard Edits", box));
    await noDialog();
    expect(keptTexts(p)).toEqual({ "main.tex": "% main\nMain\n" });

    await userEvent.click(button("Recover…"));
    box = await recovery();
    await userEvent.click(button("Discard Edits", box));
    expect(p.journal.size).toBe(1);
    await userEvent.click(button("Keep Edits", box));
    expect(button("Restore", box)).toBeTruthy();
    await userEvent.click(button("Discard Edits", box)); // asks
    await userEvent.click(within(box).getAllByRole("button", { name: "Discard Edits" }).at(-1)!);
    await noDialog();
    expect(p.journal.size).toBe(0);
    expect(p.entries.get("main.tex")).toBe("Main\n");
  });

  it("shows both versions when the disk has a newer one, and keeps both", async () => {
    const p = await restart(await crashed(), { "main.tex": "Newer\n" });
    const box = await recovery();
    expect(within(box).getByRole("heading", { level: 3 }).textContent).toBe("main.tex"); // it comes first
    expect(within(box).getByText(/This file changed on disk too/)).toBeTruthy();
    const versions = await within(box).findByRole("region", { name: "Your edits" });
    expect(versions.textContent).toContain("Your edits: % main");
    expect(versions.textContent).toContain("On disk: Newer");
    await userEvent.click(button("Restore All", box));
    await noDialog();
    expect(p.entries.get("main-recovered.tex")).toBe("% main\nMain\n");
    const copy = await editorView("main-recovered.tex"); // it was on screen
    expect(copy.hasFocus).toBe(true);
    expect(copy.state.selection.main.head).toBe("% main\nMain".length);
    expect(p.entries.get("main.tex")).toBe("Newer\n");
    expect(screen.getByText(/Your unsaved edits to main\.tex are in main-recovered\.tex/)).toBeTruthy();
    expect(keptTexts(p)).toEqual({ "chapters/intro.tex": "% intro\nIntro\n" });
  });

  it("can put the edits over the newer version, which undo brings back", async () => {
    const p = await restart(await crashed(), { "main.tex": "Newer\n" });
    const box = await recovery();
    await choose(box, "chapters/intro.tex", "Later");
    await choose(box, "main.tex", "Use My Edits");
    await userEvent.click(button("Restore 1 of 2", box));
    await noDialog();
    expect(await text("main.tex")).toBe("% main\nMain\n");
    expect(p.entries.get("main.tex")).toBe("Newer\n");
    await userEvent.click(button("Save"));
    await waitFor(() => expect(p.entries.get("main.tex")).toBe("% main\nMain\n"));
  });

  it.each(["chapters/intro.tex", "main.tex"])("never puts edits to %s over a version the user hasn't seen", async (path) => {
    // One of them is open in a tab already, the other isn't.
    const p = await crashed();
    cleanup();
    const next = await openWorkspace(fakeProject(FILES, {}, p), QUICK);
    const box = await recovery();
    await choose(box, path, "Restore");
    next.entries.set(path, "Newer\n"); // after it was listed as unchanged
    await userEvent.click(button("Restore All", box));
    expect((await within(box).findByRole("alert")).textContent).toMatch(/was changed on disk just now/);
    // It is the only one left, and listed as changed now: what was chosen for the old version is void.
    expect(within(box).getByRole("radio", { name: "Keep Both" })).toHaveProperty("checked", true);
    await choose(box, path, "Use My Edits");
    next.entries.set(path, "Newest\n");
    await userEvent.click(button("Use My Edits", box));
    await waitFor(() => expect(within(box).getByRole("radio", { name: "Keep Both" })).toHaveProperty("checked", true));
    expect(button("Keep Both", box)).toBeTruthy(); // not "Try Again": it does something else now
    expect(next.entries.get(path)).toBe("Newest\n");
    expect(Object.keys(keptTexts(next))).toContain(path);
    // Now it is what the dialog shows, so choosing the edits is the user's call.
    await choose(box, path, "Use My Edits");
    await userEvent.click(button("Use My Edits", box));
    await waitFor(() => expect(next.entries.get(path)).toMatch(/^% (intro|main)\n/));
  });

  it("doesn't take a version that turns up while others are being restored as seen", async () => {
    const p = await crashed();
    cleanup();
    const next = await openWorkspace(fakeProject(FILES, {}, p), QUICK);
    const box = await recovery();
    const [first, second] = rows(box) as [string, string];
    await choose(box, second, "Restore"); // the one on screen comes last
    const discard = next.platform.discardRecovery;
    next.platform.discardRecovery = async (id) => {
      if (next.journal.get(id)?.path === first) next.entries.set(second, "Newer\n");
      return discard(id);
    };
    await userEvent.click(button("Restore All", box));
    expect((await within(box).findByRole("alert")).textContent).toMatch(/was changed on disk just now/);
    expect(next.entries.get(second)).toBe("Newer\n");
  });

  it("looks at the files again when the list is brought back", async () => {
    const p = await restart(await crashed());
    await userEvent.click(button("Decide Later", await recovery()));
    p.entries.set("chapters/intro.tex", "Newer\n");
    await userEvent.click(button("Recover…"));
    await within(await recovery()).findByRole("option", { name: "chapters/intro.tex, Changed on disk too, Keep Both" });
  });

  it("restores a file that is gone", async () => {
    const p = await restart(await crashed(), { "chapters/intro.tex": null });
    const box = await recovery();
    await choose(box, "main.tex", "Later");
    await userEvent.click(button("Restore 1 of 2", box));
    await noDialog();
    expect(p.entries.get("chapters/intro.tex")).toBe("% intro\nIntro\n");
    expect(keptTexts(p)).toEqual({ "main.tex": "% main\nMain\n" });
  });

  it("keeps what couldn't be recovered, says why, and restores the rest", async () => {
    const p = await crashed();
    const next = await restart(p, { "main.tex": "Newer\n" }, { writeCopy: () => Promise.reject(new Error("the disk is full")) });
    const box = await recovery();
    await userEvent.click(button("Restore All", box));
    expect((await within(box).findByRole("alert")).textContent).toMatch(/the disk is full/);
    expect(within(box).getByRole("heading", { level: 3 }).textContent).toBe("main.tex");
    expect(button("Try Again", box)).toBeTruthy();
    expect(tabs()).toEqual(["main.tex", "intro.tex, unsaved changes"]);
    expect(keptTexts(next)["main.tex"]).toBe("% main\nMain\n");
    expect(within(box).getByText("1 done. 1 didn't work, and is still kept.")).toBeTruthy();
    // Something else isn't trying again.
    await choose(box, "main.tex", "Use My Edits");
    expect(within(box).queryByRole("alert")).toBeNull();
    expect(within(box).getByText("1 file has edits that weren't saved. Nothing is deleted unless you choose to.")).toBeTruthy();
    await userEvent.click(button("Use My Edits", box));
    await noDialog();
    expect(await text("main.tex")).toBe("% main\nMain\n");
  });

  it("only closes when everything is left for later", async () => {
    const p = await restart(await crashed());
    const box = await recovery();
    await choose(box, "main.tex", "Later");
    await choose(box, "chapters/intro.tex", "Later");
    expect(within(box).queryByRole("button", { name: "Decide Later" })).toBeNull();
    await userEvent.click(button("Done", box));
    await noDialog();
    expect(p.journal.size).toBe(2);
    expect(button("Recover…")).toBeTruthy();
  });

  it("warns when no edits would be left, even if it puts something back", async () => {
    const p = await crashed();
    p.stranded.push({ id: "stage/refs.bib", name: "refs.bib", path: "refs.bib", kind: "file" });
    await restart(p);
    const box = await recovery();
    await userEvent.click(button("Discard All Edits", box));
    expect(button("Discard 2, Put Back 1", box).className).toBe("danger");
    await userEvent.click(button("Discard 2, Put Back 1", box));
    await noDialog();
    expect(p.journal.size).toBe(0);
    expect(p.stranded).toEqual([]);
  });

  it("can be used with the keyboard alone", async () => {
    await restart(await crashed());
    const box = await recovery();
    const options = within(box).getAllByRole("option");
    await userEvent.tab(); // from the last control round to the first
    expect(document.activeElement).toBe(options[0]);
    await userEvent.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(options[1]);
    expect(options[1]!.getAttribute("aria-selected")).toBe("true");
    await userEvent.keyboard("{Escape}");
    await noDialog();
  });

  it("keeps the focus in the dialog, whatever is chosen", async () => {
    const p = await crashed();
    for (const [id, entry] of p.journal) if (entry.path !== "main.tex") p.journal.delete(id);
    await restart(p, { "main.tex": "Newer\n" });
    const box = await recovery();
    await choose(box, "main.tex", "Discard");
    expect(document.activeElement).toBe(within(box).getByRole("radio", { name: "Discard" }));
    await userEvent.tab({ shift: true });
    expect(document.activeElement).toBe(button("Discard Edits", box));
    await userEvent.tab();
    expect(document.activeElement).toBe(within(box).getByRole("radio", { name: "Discard" }));
  });

  it("tells edits to one file from different sessions apart, and keeps them all", async () => {
    const p = await crashed();
    p.journal.clear();
    const kept = (id: string, text: string) => p.journal.set(id, { id, path: "main.tex", text, version: versionOf("Main\n") });
    kept("old", "Older\n");
    kept("new", "Newest\n");
    const next = fakeProject(FILES, {}, p);
    const list = next.platform.listRecovery;
    const hour = 3_600_000;
    next.platform.listRecovery = async () => {
      const { edits, stranded } = await list();
      return { edits: edits.map((e) => ({ ...e, savedAt: Date.now() - (e.id === "old" ? 3 : 1) * hour })), stranded };
    };
    cleanup();
    await openWorkspace(next, NEVER_SAVED);
    const box = await recovery();
    expect(within(box).getByRole("option", { name: "main.tex, Older edits, 3 hours ago, Keep Both" })).toBeTruthy();
    expect(within(box).getByRole("option", { name: "main.tex, Newest edits, 1 hour ago, Restore" })).toBeTruthy();
    expect(within(box).getByText(/^1 file has edits/)).toBeTruthy();
    await userEvent.click(button("Restore All", box));
    await noDialog();
    expect(await text("main.tex")).toBe("Newest\n");
    expect(next.entries.get("main-recovered.tex")).toBe("Older\n");
  });

  it("goes on with older edits to a file once the newest are back, when only the older ones failed", async () => {
    const p = await crashed();
    for (const [id, entry] of p.journal) if (entry.path === "main.tex") p.journal.delete(id);
    for (const id of ["old", "new"]) p.journal.set(id, { id, path: "main.tex", text: `${id}\n`, version: versionOf("Main\n") });
    const next = fakeProject(FILES, { writeCopy: () => Promise.reject(new Error("the disk is full")) }, p);
    const list = next.platform.listRecovery;
    next.platform.listRecovery = async () => {
      const { edits, stranded } = await list();
      return { edits: edits.map((e) => ({ ...e, savedAt: Date.now() - (e.id === "old" ? 3 : 1) * 3_600_000 })), stranded };
    };
    cleanup();
    await openWorkspace(next, NEVER_SAVED);
    const box = await recovery();
    await choose(box, "chapters/intro.tex", "Later");
    await userEvent.click(within(box).getByRole("option", { name: /Older edits/ }));
    await userEvent.click(within(box).getByRole("radio", { name: "Later" }));
    await userEvent.click(within(box).getByRole("radio", { name: "Keep Both" })); // chosen, not just the usual one
    await userEvent.click(button("Restore 2 of 3", box));
    expect((await within(box).findByRole("alert")).textContent).toMatch(/the disk is full/);
    expect(within(box).getByRole("option", { name: "main.tex, Didn't work, Restore" })).toBeTruthy();
    expect(within(box).getByRole("option", { name: /intro\.tex, .*Later$/ })).toBeTruthy();
    expect(next.journal.has("old")).toBe(true);
    expect(await text("main.tex")).toBe("new\n");
  });

  it("still closes with Escape after a click beside the controls", async () => {
    await restart(await crashed());
    const box = await recovery();
    await userEvent.click(within(box).getByRole("heading", { level: 2 }));
    expect(box.contains(document.activeElement)).toBe(true);
    await userEvent.click(box.parentElement!);
    expect(box.contains(document.activeElement)).toBe(true);
    await userEvent.keyboard("{Escape}");
    await noDialog();
  });

  describe("while it is under way", () => {
    /** A crash with a newer main.tex on disk, whose copy waits to be written until `finish`. */
    async function midway(overrides: Partial<FakePlatform> = {}) {
      const p = await crashed();
      cleanup();
      const next = fakeProject({ ...FILES, "main.tex": "Newer\n" }, overrides, p);
      const writeCopy = next.platform.writeCopy;
      const copies: string[] = [];
      let finish: (error?: Error) => void = () => {};
      next.platform.writeCopy = async (path, contents) => {
        copies.push(path);
        await new Promise<void>((resolve, reject) => (finish = (error) => (error ? reject(error) : resolve())));
        return writeCopy(path, contents);
      };
      await openWorkspace(next, NEVER_SAVED);
      const box = await recovery();
      await choose(box, "chapters/intro.tex", "Discard");
      return { p: next, box, copies, finish: (error?: Error) => act(async () => finish(error)) };
    }

    it("runs once, however often the button is pressed", async () => {
      const { p, box, copies, finish } = await midway();
      const press = button("Restore 1, Discard 1", box);
      act(() => {
        fireEvent.click(press);
        fireEvent.click(press);
      });
      await waitFor(() => expect(copies).toEqual(["main.tex"]));
      fireEvent.click(press);
      await finish();
      await noDialog();
      expect(copies).toEqual(["main.tex"]);
      expect(p.journal.size).toBe(0);
    });

    it("finishes before the app quits, and still says what failed", async () => {
      let quit = () => {};
      const confirmClose = vi.fn(async () => {});
      const { box, copies, finish } = await midway({
        onCloseRequested: (handler) => {
          quit = handler;
          return () => {};
        },
        confirmClose,
        discardRecovery: () => Promise.reject(new Error("it is locked")),
      });
      await userEvent.click(button("Restore 1, Discard 1", box));
      await waitFor(() => expect(copies).toHaveLength(1));
      await act(async () => quit());
      expect(confirmClose).not.toHaveBeenCalled();
      await userEvent.click(button("Cancel"));
      await finish(new Error("the disk is full"));
      expect((await within(box).findByRole("alert")).textContent).toMatch(/the disk is full/);
      expect(within(box).getByText("2 didn't work, and are still kept.")).toBeTruthy();
      expect(confirmClose).not.toHaveBeenCalled();
    });

    it("touches nothing more once the workspace is gone", async () => {
      const { p, box, copies, finish } = await midway();
      await userEvent.click(button("Restore 1, Discard 1", box));
      await waitFor(() => expect(copies).toHaveLength(1));
      cleanup();
      await finish();
      expect(p.journal.size).toBe(2);
    });

    it("keeps nothing more once the workspace is gone", async () => {
      const p = await crashed();
      cleanup();
      const next = fakeProject(FILES, {}, p);
      let finish = () => {};
      const writeRecovery = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
      next.platform.writeRecovery = writeRecovery;
      await openWorkspace(next, { saveMs: 2 ** 30, keepMs: 2 ** 30 });
      await userEvent.click(button("Restore All", await recovery()));
      await waitFor(() => expect(writeRecovery).toHaveBeenCalledOnce());
      cleanup();
      await act(async () => finish());
      expect(writeRecovery).toHaveBeenCalledOnce();
      expect(next.journal.size).toBe(2);
    });

    it("starts over when the project is loaded again", async () => {
      const { p, box, copies, finish } = await midway({ qa: true });
      await userEvent.click(button("Restore 1, Discard 1", box));
      await waitFor(() => expect(copies).toHaveLength(1));
      await waitFor(() => expect(window.__PENDULUM_QA_DRAIN__).toBeTruthy());
      act(() => {
        window.__PENDULUM_QA_QUEUE__ = [[1, { command: "reload" }]];
        window.__PENDULUM_QA_DRAIN__!();
      });
      await waitFor(() => expect(box.isConnected).toBe(false));
      const again = await recovery();
      // The choices of the run that was left are gone, and the button starts a new one.
      await userEvent.click(button("Restore All", again));
      await waitFor(() => expect(copies).toEqual(["main.tex", "main.tex"]));
      await finish(); // only the new one: the old one never ends
      await noDialog();
      expect(p.journal.size).toBe(1); // the restored intro.tex, kept again by this session
      expect(keptTexts(p)).toEqual({ "chapters/intro.tex": "% intro\nIntro\n" });
    });

    it("saves nothing by itself behind the dialog, also after loading again", async () => {
      const p = await crashed();
      const qaReply = vi.fn(async () => {});
      cleanup();
      const next = await openWorkspace(fakeProject(FILES, { qa: true, qaReply }, p), QUICK);
      const box = await recovery();
      await waitFor(() => expect(window.__PENDULUM_QA_DRAIN__).toBeTruthy());
      act(() => {
        window.__PENDULUM_QA_QUEUE__ = [[1, { command: "reload" }]];
        window.__PENDULUM_QA_DRAIN__!();
      });
      await waitFor(() => expect(qaReply).toHaveBeenCalled()); // it is loaded
      expect(box.isConnected).toBe(false);
      await recovery();
      await typeInEditor("main.tex", "% more\n");
      await new Promise((resolve) => setTimeout(resolve, 150));
      expect(next.entries.get("main.tex")).toBe("Main\n");
    });

    it("saves nothing by itself behind the dialog", async () => {
      const p = await crashed();
      cleanup();
      const next = await openWorkspace(fakeProject(FILES, {}, p), QUICK);
      const box = await recovery();
      await typeInEditor("main.tex", "% more\n");
      await new Promise((resolve) => setTimeout(resolve, 150));
      expect(next.entries.get("main.tex")).toBe("Main\n");
      await userEvent.click(button("Decide Later", box));
      await waitFor(() => expect(next.entries.get("main.tex")).toBe("% more\nMain\n"));
    });
  });

  it("shows the recovered text of a file that is gone, but still open", async () => {
    const p = await restart(await crashed());
    await userEvent.click(button("Decide Later", await recovery())); // main.tex is open, without the edits
    p.entries.delete("main.tex");
    await userEvent.click(button("Recover…"));
    const box = await recovery();
    await within(box).findByRole("option", { name: "main.tex, Gone from the project, Restore" });
    await userEvent.click(button("Restore All", box));
    await noDialog();
    expect(p.entries.get("main.tex")).toBe("% main\nMain\n");
    await userEvent.click(screen.getByRole("tab", { name: /^main\.tex/ }));
    expect(await text("main.tex")).toBe("% main\nMain\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows a long text a part at a time", async () => {
    const p = await crashed();
    const main = [...p.journal.values()].find((entry) => entry.path === "main.tex")!;
    main.text = Array.from({ length: 1000 }, (_, i) => `line ${i}`).join("\n");
    await restart(p);
    const box = await recovery();
    await choose(box, "main.tex", "Restore");
    await userEvent.click(await within(box).findByRole("button", { name: "Show 400 More Lines" }));
    await userEvent.click(button(/^Show \d+ More Lines$/, box));
    expect(within(box).queryByRole("button", { name: /More/ })).toBeNull();
    expect(document.activeElement?.textContent).toContain("line 798");
    expect(within(box).getByRole("region", { name: "Your edits" }).textContent).toContain("line 999");
  });

  it("puts back a file that was on its way to the Trash", async () => {
    const stranded = [{ id: "stage/refs.bib", name: "refs.bib", path: "refs.bib", kind: "file" as const }];
    const p = await openWorkspace(fakeProject(FILES, {}, { stranded }));
    const box = await dialog("Your files are safe");
    expect(box.textContent).toMatch(/closed while moving this file to the Trash/);
    await userEvent.click(button("Put Back", box));
    await noDialog();
    expect(p.entries.has("refs.bib")).toBe(true);
    expect(await item("refs.bib")).toBeTruthy();
  });

  it("says what is hidden when a Trash item is left for later", async () => {
    const stranded = [{ id: "stage/old", name: "old", path: "old", kind: "folder" as const }];
    await openWorkspace(fakeProject(FILES, {}, { stranded }));
    await userEvent.click(button("Decide Later", await dialog("Your files are safe")));
    expect(await screen.findByText("1 folder didn't reach the Trash, and is hidden.")).toBeTruthy();
  });

  it("puts back several files at once", async () => {
    const stranded = ["a.bib", "b.bib"].map((name) => ({ id: `stage/${name}`, name, path: name, kind: "file" as const }));
    const p = await openWorkspace(fakeProject(FILES, {}, { stranded }));
    const box = await dialog("Your files are safe");
    expect(within(box).getByText("2 files didn't reach the Trash.")).toBeTruthy();
    expect(within(box).queryByRole("button", { name: /Discard/ })).toBeNull();
    await userEvent.click(button("Put Back All", box));
    await noDialog();
    expect([p.entries.has("a.bib"), p.entries.has("b.bib")]).toEqual([true, true]);
  });
});
