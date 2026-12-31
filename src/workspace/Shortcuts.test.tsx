// Mod is Command on a Mac and Control elsewhere. The platform is read when the modules load, so each
// case loads the workspace afresh under that platform's user agent.
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkspaceInfo } from "../platform";
import { fakeProject } from "../test/fakeProject";

const viewer = await vi.hoisted(async () => (await import("../test/fakeViewer")).fakeViewer());
vi.mock("./pdf/viewer", async () => (await import("../test/fakeViewer")).fakeViewerModule(viewer));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.resetModules();
});

async function openOn(userAgent: string, info: Partial<WorkspaceInfo> = {}) {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(userAgent);
  vi.resetModules();
  const { editor, item, openWorkspace } = await import("../test/workspace");
  const project = fakeProject({ "main.tex": "Hello\n" });
  const { platform } = project;
  const open = platform.openWorkspace;
  platform.openWorkspace = async () => ({ ...(await open()), ...info });
  await openWorkspace(project);
  const preview = await screen.findByRole("region", { name: "PDF preview, 1 pages" });
  return { files: await item("main.tex"), tab: screen.getByRole("tab"), source: await editor("main.tex"), preview, platform };
}

describe.each([
  { platform: "macOS", userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", mod: "metaKey", other: "ctrlKey" },
  { platform: "Windows", userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)", mod: "ctrlKey", other: "metaKey" },
  { platform: "Linux", userAgent: "Mozilla/5.0 (X11; Linux x86_64)", mod: "ctrlKey", other: "metaKey" },
])("shortcuts on $platform", ({ userAgent, mod, other }) => {
  /** Press a key where focus is. Returns whether the app took it. */
  const press = (key: string, modifier: string) => !fireEvent.keyDown(document.activeElement!, { key, [modifier]: true });

  it("Mod+0 moves to Files from every pane, and does nothing else", async () => {
    const { files, tab, source, preview } = await openOn(userAgent);
    for (const from of [source, tab, preview, files]) {
      act(() => from.focus());
      expect(document.activeElement).toBe(from);
      expect(press("0", mod)).toBe(true);
      expect(document.activeElement).toBe(files);
    }
    expect(viewer.fitToWidth).not.toHaveBeenCalled();
    expect(source.textContent).toBe("Hello");
  });

  it("the other platform's modifier isn't Mod", async () => {
    const { source, preview } = await openOn(userAgent);
    act(() => source.focus());
    press("0", other);
    expect(document.activeElement).toBe(source);
    act(() => preview.focus());
    for (const key of ["0", "9", "="]) press(key, other);
    expect(document.activeElement).toBe(preview);
    expect(viewer.fitToWidth).not.toHaveBeenCalled();
    expect(viewer.zoomBy).not.toHaveBeenCalled();
  });

  it("Mod+J looks up the cursor's line in the PDF or, from the preview, the source of its middle", async () => {
    const { source, preview, platform } = await openOn(userAgent, { builtPdf: { build: 3 } });
    const place = { page: 1, x: 72, y: 144, width: 200, height: 10 };
    const findInPdf = vi.spyOn(platform, "findInPdf").mockResolvedValue(place);
    const findInSource = vi.spyOn(platform, "findInSource").mockResolvedValue({ path: "main.tex", line: 1 });
    act(() => source.focus());
    press("j", other);
    expect(findInPdf).not.toHaveBeenCalled();
    expect(press("j", mod)).toBe(true);
    await waitFor(() => expect(viewer.reveal).toHaveBeenCalledWith(place));
    expect(findInPdf).toHaveBeenCalledWith(3, "main.tex", 1);

    viewer.middle = { page: 1, x: 300, y: 400 };
    act(() => preview.focus());
    expect(press("j", mod)).toBe(true);
    await waitFor(() => expect(document.activeElement).toBe(source));
    expect(findInSource).toHaveBeenCalledWith(3, 1, 300, 400);
    viewer.middle = null;
  });

  it("Mod+1 and Mod+2 move to the editor and preview, where Mod+9 fits the width", async () => {
    const { source, preview } = await openOn(userAgent);
    press("2", mod);
    expect(document.activeElement).toBe(preview);
    press("9", mod);
    expect(viewer.fitToWidth).toHaveBeenCalledTimes(1);
    press("1", mod);
    expect(document.activeElement).toBe(source);
    press("9", mod);
    expect(viewer.fitToWidth).toHaveBeenCalledTimes(1);
  });
});
