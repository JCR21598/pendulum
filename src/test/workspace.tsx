// Helpers for driving the whole workspace against an in-memory project. Test files that use them
// still mock "./pdf/viewer" themselves, since jsdom has no canvas.
import { EditorView } from "@codemirror/view";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { PlatformProvider } from "../platform/context";
import type { AutosaveTimings } from "../workspace/autosave";
import { Workspace } from "../workspace/Workspace";
import type { FakeProject } from "./fakeProject";

/** Timers that never fire during a test, for tests that aren't about autosave. */
const NO_AUTOSAVE: AutosaveTimings = { saveMs: 2 ** 30, keepMs: 2 ** 30 };

export async function openWorkspace<P extends FakeProject>(p: P, timings = NO_AUTOSAVE): Promise<P> {
  render(
    <PlatformProvider platform={p.platform}>
      <Workspace timings={timings} />
    </PlatformProvider>,
  );
  await screen.findByRole("treeitem", { name: /main\.tex/ });
  return p;
}

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** The tree row for a file or folder, by name (or a pattern for its accessible name). */
export const item = (name: string | RegExp) =>
  screen.findByRole("treeitem", { name: typeof name === "string" ? new RegExp(`^${escape(name)}`) : name });

/** The tabs of the open files. */
export const fileTabs = () => within(screen.getByRole("tablist", { name: "Open files" })).getAllByRole("tab");

/** The source editor showing `path`. */
export const editor = (path: string) => screen.findByRole("textbox", { name: `Source: ${path}` });

/** The editor view showing `path`. */
export async function editorView(path: string): Promise<EditorView> {
  return EditorView.findFromDOM(await editor(path))!;
}

/** Type into the open editor through CodeMirror, as a keystroke would. */
export async function typeInEditor(path: string, text: string, at = 0) {
  const view = await editorView(path);
  act(() => view.dispatch({ changes: { from: at, insert: text }, selection: { anchor: at + text.length } }));
}

export async function expandPath(path: string) {
  for (const name of path.split("/")) {
    const folder = await item(name);
    if (folder.getAttribute("aria-expanded") === "false") await userEvent.click(folder);
  }
}

export async function contextMenu(name: string, command: RegExp) {
  await userEvent.pointer({ keys: "[MouseRight]", target: await item(name) });
  await userEvent.click(await screen.findByRole("menuitem", { name: command }));
}

/** user-event key names for the platform's command modifier (jsdom isn't a Mac, so Control). */
const isMac = /Mac/.test(navigator.userAgent);
export const mod = isMac ? "{Meta>}" : "{Control>}";
export const modUp = isMac ? "{/Meta}" : "{/Control}";
