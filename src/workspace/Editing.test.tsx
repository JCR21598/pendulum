// The source editing workspace end to end: tabs, saving, closing and keyboard movement.
import { act, cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { versionOf } from "../test/fakePlatform";
import { type FakeProject, fakeProject } from "../test/fakeProject";
import { editor, editorView, expandPath, item, mod, modUp, openWorkspace, typeInEditor } from "../test/workspace";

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

const FILES = {
  "main.tex": "\\documentclass{book}\n\\begin{document}\n\\input{chapters/intro}\n\\end{document}\n",
  "chapters/intro.tex": "\\chapter{Intro}\nHello.\n",
  "chapters/method.tex": "\\chapter{Method}\n",
  "appendix/intro.tex": "\\chapter{Appendix}\n",
};

const project = (overrides = {}) => fakeProject(FILES, overrides);

const tablist = () => screen.findByRole("tablist", { name: "Open files" });
const tab = async (name: string | RegExp) => within(await tablist()).findByRole("tab", { name });
const tabNames = async () => within(await tablist()).getAllByRole("tab").map((t) => t.getAttribute("aria-label") ?? t.textContent);

async function openFiles(...paths: string[]) {
  for (const path of paths) {
    await expandPath(path.split("/").slice(0, -1).join("/") || "");
    await userEvent.click(await item(path.split("/").at(-1)!));
    await editor(path);
  }
}

/** A write that waits until the test lets it finish or fail. */
function deferredWrites(p: () => FakeProject) {
  const pending: Array<{ path: string; text: string; finish(): void; fail(error: Error): void }> = [];
  const writeText = (path: string, text: string) =>
    new Promise<string>((resolve, reject) =>
      pending.push({
        path,
        text,
        finish: () => {
          p().entries.set(path, text);
          resolve(versionOf(text));
        },
        fail: reject,
      }),
    );
  return { pending, writeText };
}

describe("editing workspace", () => {
  describe("tabs", () => {
    it("opens each file in a tab and keeps text, selection and unsaved changes when switching", async () => {
      await openWorkspace(project());
      await openFiles("chapters/intro.tex", "chapters/method.tex");
      expect(await tabNames()).toEqual(["main.tex", "intro.tex", "method.tex"]);
      expect((await tab("method.tex")).getAttribute("aria-selected")).toBe("true");

      await userEvent.click(await tab("intro.tex"));
      await typeInEditor("chapters/intro.tex", "% draft\n");
      const view = await editorView("chapters/intro.tex");
      view.dispatch({ selection: { anchor: 3, head: 7 } });
      await userEvent.click(await tab("main.tex"));
      await editor("main.tex");
      await userEvent.click(await tab(/^intro\.tex/));

      const back = await editorView("chapters/intro.tex");
      expect(back.state.doc.toString()).toBe("% draft\n\\chapter{Intro}\nHello.\n");
      expect(back.state.selection.main).toMatchObject({ anchor: 3, head: 7 });
      expect((await tab(/^intro\.tex/)).getAttribute("aria-label")).toBe("intro.tex, unsaved changes");
    });

    it("tells apart open files with the same name by their folder", async () => {
      await openWorkspace(project());
      await openFiles("chapters/intro.tex");
      const chapters = await item("chapters");
      await userEvent.click(chapters); // collapse it, so only one intro.tex is in the tree
      await waitFor(() => expect(chapters.getAttribute("aria-expanded")).toBe("false"));
      await openFiles("appendix/intro.tex");
      expect(await tabNames()).toEqual(["main.tex", "intro.tex — chapters", "intro.tex — appendix"]);
    });

    it("moves between tabs with the arrow keys, Home and End", async () => {
      await openWorkspace(project());
      await openFiles("chapters/intro.tex", "chapters/method.tex");
      await userEvent.click(await tab("main.tex"));
      // Focus it directly: in jsdom (no layout), the resizable panel library takes focus on a click
      // that doesn't focus anything itself.
      act(() => (screen.getByRole("tab", { name: "main.tex" }) as HTMLElement).focus());
      await userEvent.keyboard("{ArrowRight}");
      expect(document.activeElement).toBe(await tab("intro.tex"));
      expect(await editor("chapters/intro.tex")).toBeTruthy();
      await userEvent.keyboard("{End}");
      expect(document.activeElement).toBe(await tab("method.tex"));
      await userEvent.keyboard("{ArrowRight}"); // wraps
      expect(document.activeElement).toBe(await tab("main.tex"));
      await userEvent.keyboard("{ArrowLeft}");
      expect(document.activeElement).toBe(await tab("method.tex"));
    });

    it("cycles tabs with Ctrl+Tab and Ctrl+Shift+Tab from the editor", async () => {
      await openWorkspace(project());
      await openFiles("chapters/intro.tex");
      (await editor("chapters/intro.tex")).focus();
      await userEvent.keyboard("{Control>}{Tab}{/Control}");
      expect(await editor("main.tex")).toBeTruthy();
      await userEvent.keyboard("{Control>}{Shift>}{Tab}{/Shift}{/Control}");
      expect(await editor("chapters/intro.tex")).toBeTruthy();
    });

    it("closes a clean tab with its button and shows the next one", async () => {
      await openWorkspace(project());
      await openFiles("chapters/intro.tex", "chapters/method.tex");
      await userEvent.click(await tab("intro.tex"));
      await userEvent.click(screen.getByRole("button", { name: "Close intro.tex" }));
      expect(await tabNames()).toEqual(["main.tex", "method.tex"]);
      expect(await editor("chapters/method.tex")).toBeTruthy();
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    it("closes the current tab with Mod+W, and shows a hint once nothing is open", async () => {
      await openWorkspace(project());
      (await editor("main.tex")).focus();
      await userEvent.keyboard(`${mod}w${modUp}`);
      await waitFor(() => expect(screen.queryByRole("tablist", { name: "Open files" })).toBeNull());
      expect(screen.getByText(/choose a file in files to edit it/i)).toBeTruthy();
    });
  });

  describe("editor", () => {
    it("highlights LaTeX commands", async () => {
      await openWorkspace(project());
      const content = await editor("main.tex");
      const command = [...content.querySelectorAll(".cm-line span")].find((el) => el.textContent === "\\documentclass");
      expect(command?.className).toMatch(/\S/);
    });

    it("undoes and redoes with the standard shortcuts (Mod+Z; Mod+Shift+Z on a Mac, Ctrl+Y elsewhere)", async () => {
      await openWorkspace(project());
      const content = await editor("main.tex");
      await typeInEditor("main.tex", "% one\n");
      content.focus();
      await userEvent.keyboard(`${mod}z${modUp}`);
      expect((await editorView("main.tex")).state.doc.toString()).toBe(FILES["main.tex"]);
      await userEvent.keyboard(/Mac/.test(navigator.userAgent) ? `${mod}{Shift>}z{/Shift}${modUp}` : "{Control>}y{/Control}");
      expect((await editorView("main.tex")).state.doc.toString()).toBe(`% one\n${FILES["main.tex"]}`);
    });

    it("finds and replaces within the document", async () => {
      await openWorkspace(project());
      (await editor("main.tex")).focus();
      await userEvent.keyboard(`${mod}f${modUp}`);
      const find = await screen.findByRole("textbox", { name: "Find" });
      // Type without clicking the fields (see the arrow-key test).
      act(() => find.focus());
      await userEvent.keyboard("document");
      act(() => screen.getByRole("textbox", { name: "Replace" }).focus());
      await userEvent.keyboard("doc");
      await userEvent.click(screen.getByRole("button", { name: /replace all/i }));
      expect((await editorView("main.tex")).state.doc.toString()).toBe(
        "\\docclass{book}\n\\begin{doc}\n\\input{chapters/intro}\n\\end{doc}\n",
      );
    });
  });

  describe("saving", () => {
    it("saves the current file with Mod+S, leaving other open files unsaved", async () => {
      const p = await openWorkspace(project());
      await openFiles("chapters/intro.tex");
      await typeInEditor("chapters/intro.tex", "% intro\n");
      await userEvent.click(await tab("main.tex"));
      await typeInEditor("main.tex", "% main\n");
      (await editor("main.tex")).focus();
      await userEvent.keyboard(`${mod}s${modUp}`);
      await waitFor(() => expect(p.entries.get("main.tex")).toBe(`% main\n${FILES["main.tex"]}`));
      expect(p.entries.get("chapters/intro.tex")).toBe(FILES["chapters/intro.tex"]);
      expect((await tab(/^main\.tex/)).getAttribute("aria-label")).toBe("main.tex");
      expect((await tab(/^intro\.tex/)).getAttribute("aria-label")).toBe("intro.tex, unsaved changes");
      expect(screen.getByText(/^saved main\.tex\.$/i)).toBeTruthy();
    });

    it("saves every changed file with Save All (Mod+Alt+S)", async () => {
      const p = await openWorkspace(project());
      await openFiles("chapters/intro.tex", "chapters/method.tex");
      await typeInEditor("chapters/method.tex", "% method\n");
      await userEvent.click(await tab("main.tex"));
      await typeInEditor("main.tex", "% main\n");
      (await editor("main.tex")).focus();
      await userEvent.keyboard(`${mod}{Alt>}s{/Alt}${modUp}`);
      await waitFor(() => expect(p.entries.get("chapters/method.tex")).toBe(`% method\n${FILES["chapters/method.tex"]}`));
      expect(p.entries.get("main.tex")).toBe(`% main\n${FILES["main.tex"]}`);
      expect(screen.getByText(/^saved 2 files\.$/i)).toBeTruthy();
      expect(await tabNames()).toEqual(["main.tex", "intro.tex", "method.tex"]);
      expect(screen.getByRole("button", { name: "Save All" }).hasAttribute("disabled")).toBe(true);
    });

    it("clears the unsaved mark only once the write succeeds, and keeps edits made meanwhile", async () => {
      const writes = deferredWrites(() => p);
      const p = await openWorkspace(project({ writeText: writes.writeText }));
      await typeInEditor("main.tex", "% one\n");
      await userEvent.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(writes.pending).toHaveLength(1));
      expect((await tab(/^main\.tex/)).getAttribute("aria-label")).toBe("main.tex, unsaved changes");
      await typeInEditor("main.tex", "% two\n");
      writes.pending[0]!.finish();
      // The message is honest about it too.
      await screen.findByText("Saved main.tex. Changes made to main.tex since then aren't saved yet.");
      expect(p.entries.get("main.tex")).toBe(`% one\n${FILES["main.tex"]}`);
      expect((await tab(/^main\.tex/)).getAttribute("aria-label")).toBe("main.tex, unsaved changes");
    });

    it("keeps the buffer and says why when a save fails", async () => {
      const p = await openWorkspace(project());
      await openFiles("chapters/intro.tex");
      p.readOnly.add("chapters");
      await typeInEditor("chapters/intro.tex", "% keep me\n");
      (await editor("chapters/intro.tex")).focus();
      await userEvent.keyboard(`${mod}s${modUp}`);
      const alert = await screen.findByRole("alert");
      expect(alert.textContent).toMatch(
        /intro\.tex wasn't saved: chapters\/intro\.tex could not be written: permission denied\. Your changes are still in the editor\./,
      );
      expect((await editorView("chapters/intro.tex")).state.doc.toString()).toBe(`% keep me\n${FILES["chapters/intro.tex"]}`);
      expect((await tab(/^intro\.tex/)).getAttribute("aria-label")).toBe("intro.tex, unsaved changes");
      expect(p.entries.get("chapters/intro.tex")).toBe(FILES["chapters/intro.tex"]);
    });

    it("lists the files Save All couldn't write and saves the rest", async () => {
      const p = await openWorkspace(project());
      await openFiles("chapters/intro.tex");
      p.readOnly.add("chapters");
      await typeInEditor("chapters/intro.tex", "% intro\n");
      await userEvent.click(await tab("main.tex"));
      await typeInEditor("main.tex", "% main\n");
      await userEvent.click(screen.getByRole("button", { name: "Save All" }));
      const alert = await screen.findByRole("alert");
      expect(alert.textContent).toMatch(/chapters\/intro\.tex wasn't saved/);
      expect(p.entries.get("main.tex")).toBe(`% main\n${FILES["main.tex"]}`);
      expect((await tab(/^main\.tex/)).getAttribute("aria-label")).toBe("main.tex");
      expect((await tab(/^intro\.tex/)).getAttribute("aria-label")).toBe("intro.tex, unsaved changes");
    });
  });

  describe("a file with more than one path", () => {
    async function openLinked(...links: Array<[string, string]>) {
      const p = project();
      for (const [link, target] of links) p.links.set(link, target);
      return openWorkspace(p);
    }

    it("opens in one tab whichever path is chosen, with its unsaved changes and undo history", async () => {
      const p = await openLinked(["alias.tex", "main.tex"]);
      await typeInEditor("main.tex", "% edit\n");
      await openFiles("chapters/intro.tex");
      await userEvent.click(await item("alias.tex"));
      const view = await editorView("main.tex");
      expect(await tabNames()).toEqual(["main.tex, unsaved changes", "intro.tex"]);
      expect(view.state.doc.toString()).toBe(`% edit\n${FILES["main.tex"]}`);

      (await editor("main.tex")).focus();
      await userEvent.keyboard(`${mod}s${modUp}`);
      await waitFor(() => expect(p.entries.get("main.tex")).toBe(`% edit\n${FILES["main.tex"]}`));
      expect(p.entries.has("alias.tex")).toBe(false); // written at its real path, not through the link
      expect(await tabNames()).toEqual(["main.tex", "intro.tex"]);
      await userEvent.keyboard(`${mod}z${modUp}`);
      expect((await editorView("main.tex")).state.doc.toString()).toBe(FILES["main.tex"]);
    });

    it("opens under its real path when a link is chosen first", async () => {
      await openLinked(["a.tex", "chapters/intro.tex"], ["b.tex", "chapters/intro.tex"]);
      await userEvent.click(await item("a.tex"));
      await editor("chapters/intro.tex");
      await typeInEditor("chapters/intro.tex", "% edit\n");
      await userEvent.click(await item("b.tex"));
      await userEvent.click(await item("a.tex"));
      await openFiles("chapters/intro.tex");
      expect(await tabNames()).toEqual(["main.tex", "intro.tex, unsaved changes"]);
    });

    it("trashing or renaming a link leaves the open file alone", async () => {
      const p = await openLinked(["alias.tex", "main.tex"]);
      p.entries.set("alias.tex", ""); // the fake project trashes entries, not links
      await userEvent.click(await item("alias.tex"));
      await typeInEditor("main.tex", "% edit\n");
      (await item("alias.tex")).focus();
      await userEvent.keyboard("{Delete}");
      const dialog = await screen.findByRole("dialog", { name: /move alias\.tex to the trash/i });
      expect(dialog.textContent).not.toMatch(/unsaved/i);
      await userEvent.click(within(dialog).getByRole("button", { name: "Move to Trash" }));
      await waitFor(() => expect(p.trashed).toEqual(["alias.tex"]));
      expect(await tabNames()).toEqual(["main.tex, unsaved changes"]);
    });

    it("treats a linked pendulum.json as the settings file, by either path", async () => {
      const p = project();
      p.entries.set("chapters/settings.json", "{}");
      p.links.set("pendulum.json", "chapters/settings.json");
      const openWorkspaceSpy = vi.spyOn(p.platform, "openWorkspace");
      await openWorkspace(p);
      await userEvent.click(await item("pendulum.json"));
      await editor("chapters/settings.json");
      await openFiles("chapters/settings.json");
      expect(await tabNames()).toEqual(["main.tex", "settings.json"]);
      await typeInEditor("chapters/settings.json", " ");
      const reads = openWorkspaceSpy.mock.calls.length;
      await userEvent.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(p.entries.get("chapters/settings.json")).toBe(" {}"));
      // Saving it puts its settings into effect.
      await waitFor(() => expect(openWorkspaceSpy.mock.calls.length).toBeGreaterThan(reads));
    });
  });

  describe("closing a file with unsaved changes", () => {
    async function closeDirtyIntro(p: FakeProject) {
      await openWorkspace(p);
      await openFiles("chapters/intro.tex");
      await typeInEditor("chapters/intro.tex", "% edit\n");
      await userEvent.click(screen.getByRole("button", { name: "Close intro.tex" }));
      return screen.findByRole("dialog", { name: "Save changes to intro.tex?" });
    }

    it("asks, with Cancel focused, and Cancel keeps the file open and unsaved", async () => {
      const dialog = await closeDirtyIntro(project());
      expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" }));
      expect(within(dialog).getByRole("button", { name: "Save" })).toBeTruthy();
      expect(within(dialog).getByRole("button", { name: "Don't Save" })).toBeTruthy();
      await userEvent.keyboard("{Escape}");
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect((await tab(/^intro\.tex/)).getAttribute("aria-label")).toBe("intro.tex, unsaved changes");
    });

    it("Don't Save closes the file and leaves the disk as it was", async () => {
      const p = project();
      const dialog = await closeDirtyIntro(p);
      await userEvent.click(within(dialog).getByRole("button", { name: "Don't Save" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(await tabNames()).toEqual(["main.tex"]);
      expect(p.entries.get("chapters/intro.tex")).toBe(FILES["chapters/intro.tex"]);
    });

    it("Save writes the file, then closes it", async () => {
      const p = project();
      const dialog = await closeDirtyIntro(p);
      await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(p.entries.get("chapters/intro.tex")).toBe(`% edit\n${FILES["chapters/intro.tex"]}`);
      expect(await tabNames()).toEqual(["main.tex"]);
    });

    it("keeps the file open when it changed again while being saved", async () => {
      const writes = deferredWrites(() => p);
      const p = project({ writeText: writes.writeText });
      const dialog = await closeDirtyIntro(p);
      await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
      await waitFor(() => expect(writes.pending).toHaveLength(1));
      await typeInEditor("chapters/intro.tex", "% later\n");
      await act(async () => writes.pending[0]!.finish());
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(await tabNames()).toEqual(["main.tex", "intro.tex, unsaved changes"]);
    });

    it("keeps the file open when cancelled while saving", async () => {
      const writes = deferredWrites(() => p);
      const p = project({ writeText: writes.writeText });
      const dialog = await closeDirtyIntro(p);
      await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
      await waitFor(() => expect(writes.pending).toHaveLength(1));
      await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
      await act(async () => writes.pending[0]!.finish());
      await screen.findByText("Saved intro.tex.");
      expect(await tabNames()).toEqual(["main.tex", "intro.tex"]);
    });

    it("doesn't call a file saved that was closed before its turn to be written", async () => {
      const writes = deferredWrites(() => p);
      const p = project({ writeText: writes.writeText });
      await openWorkspace(p);
      await openFiles("chapters/intro.tex");
      await typeInEditor("chapters/intro.tex", "% one\n");
      await userEvent.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(writes.pending).toHaveLength(1));
      await typeInEditor("chapters/intro.tex", "% two\n");
      await userEvent.click(screen.getByRole("button", { name: "Save" })); // waits for the first
      await userEvent.click(screen.getByRole("button", { name: "Close intro.tex" }));
      const dialog = await screen.findByRole("dialog", { name: "Save changes to intro.tex?" });
      await userEvent.click(within(dialog).getByRole("button", { name: "Don't Save" }));
      await act(async () => writes.pending[0]!.finish());
      await screen.findByText("intro.tex was closed before it was saved.");
      expect(writes.pending).toHaveLength(1);
    });

    it("keeps the file open with the error when Save fails", async () => {
      const p = project();
      p.readOnly.add("chapters");
      const dialog = await closeDirtyIntro(p);
      await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect((await screen.findByRole("alert")).textContent).toMatch(/permission denied/);
      expect(await tabNames()).toEqual(["main.tex", "intro.tex, unsaved changes"]);
    });
  });

  describe("keyboard focus", () => {
    it("cycles Files, tabs, editor and preview with F6, and back with Shift+F6", async () => {
      await openWorkspace(project());
      const files = await item("main.tex");
      const mainTab = await tab("main.tex");
      const source = await editor("main.tex");
      const preview = await screen.findByRole("region", { name: /pdf preview/i });

      files.focus();
      await userEvent.keyboard("{F6}");
      expect(document.activeElement).toBe(mainTab);
      await userEvent.keyboard("{F6}");
      expect(document.activeElement).toBe(source);
      await userEvent.keyboard("{F6}");
      expect(document.activeElement).toBe(preview);
      await userEvent.keyboard("{F6}");
      expect(document.activeElement).toBe(files);
      await userEvent.keyboard("{Shift>}{F6}{/Shift}");
      expect(document.activeElement).toBe(preview);
    });

    it("reaches the tabs with Tab from the file tree", async () => {
      await openWorkspace(project());
      (await item("main.tex")).focus();
      await userEvent.tab();
      // The tree's toolbar and rows come first in tab order; keep tabbing until the tabs.
      for (let i = 0; i < 10 && document.activeElement?.getAttribute("role") !== "tab"; i++) await userEvent.tab();
      expect(document.activeElement).toBe(await tab("main.tex"));
    });
  });
});
