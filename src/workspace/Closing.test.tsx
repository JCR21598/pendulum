// Quitting the app or closing its window while work isn't on disk yet.
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Platform } from "../platform";
import { versionOf } from "../test/fakePlatform";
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

afterEach(cleanup);

const FILES = { "main.tex": "Main\n", "chapters/intro.tex": "Intro\n" };

/** An open project whose app can be asked to close, as the desktop host does. */
async function openApp(overrides: Partial<Platform> = {}) {
  let handler: (() => void) | null = null;
  const confirmClose = vi.fn(async () => {});
  const project = fakeProject(FILES, {
    onCloseRequested: (h) => {
      handler = h;
      return () => void (handler = null);
    },
    confirmClose,
    ...overrides,
  });
  await openWorkspace(project);
  /** Quit, or close the window: the host reports both the same way. */
  const requestClose = () => act(async () => handler!());
  return { project, confirmClose, requestClose };
}

async function editBoth() {
  await typeInEditor("main.tex", "% main\n");
  await expandPath("chapters");
  await userEvent.click(await item("intro.tex"));
  await editor("chapters/intro.tex");
  await typeInEditor("chapters/intro.tex", "% intro\n");
}

/** Writes that wait until the test lets them finish or fail. */
function deferredWrites(project: () => FakeProject) {
  const pending: Array<{ finish(): Promise<void>; fail(error: Error): Promise<void> }> = [];
  const writeText = (path: string, text: string) =>
    new Promise<string>((resolve, reject) =>
      pending.push({
        finish: () =>
          act(async () => {
            project().entries.set(path, text);
            resolve(versionOf(text));
          }),
        fail: (error) => act(async () => reject(error)),
      }),
    );
  return { pending, writeText };
}

const dialog = (name: string | RegExp) => screen.findByRole("dialog", { name });
const button = (box: HTMLElement, name: string) => within(box).getByRole("button", { name });
const noDialog = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

describe("closing the app", () => {
  it("closes right away when everything is saved", async () => {
    const { confirmClose, requestClose } = await openApp();
    await requestClose();
    expect(confirmClose).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("asks about unsaved changes, with Cancel focused, and Cancel keeps the session as it was", async () => {
    const { project, confirmClose, requestClose } = await openApp();
    await editBoth();
    await requestClose();
    const box = await dialog("Save changes to 2 files before closing?");
    expect(within(box).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["main.tex", "chapters/intro.tex"]);
    expect(document.activeElement).toBe(button(box, "Cancel"));
    await requestClose(); // quitting again while asked doesn't ask twice
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    await userEvent.keyboard("{Escape}");
    await noDialog();
    expect(confirmClose).not.toHaveBeenCalled();
    expect((await editorView("chapters/intro.tex")).state.doc.toString()).toBe("% intro\nIntro\n");
    expect(screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"))).toEqual([
      "main.tex, unsaved changes",
      "intro.tex, unsaved changes",
    ]);
    expect(project.entries.get("main.tex")).toBe("Main\n");
    await requestClose(); // and it asks again the next time
    await dialog("Save changes to 2 files before closing?");
  });

  it("keeps the workspace's shortcuts from acting behind the question", async () => {
    const { project, requestClose } = await openApp();
    await expandPath("chapters");
    await userEvent.click(await item("intro.tex"));
    await editor("chapters/intro.tex");
    await userEvent.click(screen.getByRole("tab", { name: /main\.tex/ }));
    await typeInEditor("main.tex", "% edit\n");
    const shown = () => screen.getByRole("tab", { selected: true }).getAttribute("aria-label");
    const keys = [
      ...["0", "1", "2", "s", "w"].map((key) => ({ key, ctrlKey: true })),
      { key: "s", ctrlKey: true, altKey: true },
      { key: "Tab", ctrlKey: true },
      { key: "Tab", ctrlKey: true, shiftKey: true },
      { key: "F6" },
      { key: "F6", shiftKey: true },
    ];

    await requestClose();
    const cancel = button(await dialog("Save changes to main.tex before closing?"), "Cancel");
    for (const key of keys) {
      // The app takes the key, so the webview doesn't act on it either.
      expect(fireEvent.keyDown(document.activeElement!, key), JSON.stringify(key)).toBe(false);
      expect(document.activeElement, JSON.stringify(key)).toBe(cancel);
      expect(shown(), JSON.stringify(key)).toBe("main.tex, unsaved changes");
    }
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(project.entries.get("main.tex")).toBe("Main\n");

    await userEvent.click(cancel);
    await noDialog();
    fireEvent.keyDown(document.activeElement!, { key: "Tab", ctrlKey: true });
    await waitFor(() => expect(shown()).toBe("intro.tex"));
  });

  it("Don't Save closes and leaves the disk as it was", async () => {
    const { project, confirmClose, requestClose } = await openApp();
    await typeInEditor("main.tex", "% edit\n");
    await requestClose();
    await userEvent.click(button(await dialog("Save changes to main.tex before closing?"), "Don't Save"));
    expect(confirmClose).toHaveBeenCalledTimes(1);
    expect(project.entries.get("main.tex")).toBe("Main\n");
  });

  it("Save All closes only once every file is written", async () => {
    const writes = deferredWrites(() => app.project);
    const app = await openApp({ writeText: writes.writeText });
    await editBoth();
    await app.requestClose();
    await userEvent.click(button(await dialog(/2 files/), "Save All"));
    await waitFor(() => expect(writes.pending).toHaveLength(2));
    await writes.pending[0]!.finish();
    expect(app.confirmClose).not.toHaveBeenCalled();
    await writes.pending[1]!.finish();
    await waitFor(() => expect(app.confirmClose).toHaveBeenCalledTimes(1));
    expect(app.project.entries.get("main.tex")).toBe("% main\nMain\n");
    expect(app.project.entries.get("chapters/intro.tex")).toBe("% intro\nIntro\n");
  });

  it("stays open with the reason when a file can't be saved", async () => {
    const { project, confirmClose, requestClose } = await openApp();
    await editBoth();
    project.readOnly.add("chapters");
    await requestClose();
    await userEvent.click(button(await dialog(/2 files/), "Save All"));
    await noDialog();
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /chapters\/intro\.tex wasn't saved: .*permission denied\. Your changes are still in the editor\./,
    );
    expect(confirmClose).not.toHaveBeenCalled();
    expect((await editorView("chapters/intro.tex")).state.doc.toString()).toBe("% intro\nIntro\n");
  });

  it("waits for a save already under way, then closes", async () => {
    const writes = deferredWrites(() => app.project);
    const app = await openApp({ writeText: writes.writeText });
    await typeInEditor("main.tex", "% edit\n");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(writes.pending).toHaveLength(1));
    await app.requestClose();
    await dialog("Finishing saving…");
    expect(app.confirmClose).not.toHaveBeenCalled();
    await writes.pending[0]!.finish();
    await waitFor(() => expect(app.confirmClose).toHaveBeenCalledTimes(1));
  });

  it("asks when a save already under way fails, or left newer changes behind", async () => {
    const writes = deferredWrites(() => app.project);
    const app = await openApp({ writeText: writes.writeText });
    await typeInEditor("main.tex", "% one\n");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(writes.pending).toHaveLength(1));
    await app.requestClose();
    await writes.pending[0]!.fail(new Error("the disk is full"));
    const box = await dialog("Save changes to main.tex before closing?");
    expect(app.confirmClose).not.toHaveBeenCalled();

    await userEvent.click(button(box, "Save"));
    await waitFor(() => expect(writes.pending).toHaveLength(2));
    await typeInEditor("main.tex", "% two\n"); // after the text to write was taken
    await writes.pending[1]!.finish();
    await waitFor(() => expect(button(screen.getByRole("dialog"), "Save").hasAttribute("disabled")).toBe(false));
    expect(app.confirmClose).not.toHaveBeenCalled();
  });

  it("doesn't close after a cancel, whether waiting or saving", async () => {
    const writes = deferredWrites(() => app.project);
    const app = await openApp({ writeText: writes.writeText });
    await typeInEditor("main.tex", "% edit\n");
    await app.requestClose();
    let box = await dialog(/main\.tex/);
    await userEvent.click(button(box, "Save"));
    await waitFor(() => expect(writes.pending).toHaveLength(1));
    await userEvent.click(button(box, "Cancel"));
    await noDialog();
    await app.requestClose();
    box = await dialog("Finishing saving…");
    await userEvent.click(button(box, "Cancel"));
    await writes.pending[0]!.finish();
    await screen.findByText("Saved main.tex.");
    expect(app.confirmClose).not.toHaveBeenCalled();
  });

  it("can close without waiting for a write that never ends", async () => {
    const app = await openApp({ writeText: () => new Promise(() => {}) });
    await typeInEditor("main.tex", "% edit\n");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await app.requestClose();
    await userEvent.click(button(await dialog("Finishing saving…"), "Close Without Waiting"));
    expect(app.confirmClose).toHaveBeenCalledTimes(1);
  });

  it("says so when the app can't be closed, and can try again", async () => {
    const confirmClose = vi.fn(async () => {});
    confirmClose.mockRejectedValueOnce(new Error("The core could not be reached."));
    const { requestClose } = await openApp({ confirmClose });
    await requestClose();
    expect((await screen.findByRole("alert")).textContent).toMatch(/could not be closed: The core could not be reached/);
    await requestClose();
    expect(confirmClose).toHaveBeenCalledTimes(2);
  });
});
