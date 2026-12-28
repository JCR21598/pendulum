// Mod is Command on a Mac and Control elsewhere. The platform is read when the modules load, so each
// case loads the workspace afresh under that platform's user agent.
import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { fakeProject } from "../test/fakeProject";

const viewer = vi.hoisted(() => ({
  pageCount: 1,
  scale: 1,
  fitWidth: true,
  firstRender: Promise.resolve(5),
  zoomBy: vi.fn(),
  fitToWidth: vi.fn(),
  onChange: vi.fn(() => () => {}),
  destroy: vi.fn(),
}));
vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 1 }), destroy: vi.fn(async () => {}) })),
  PdfViewer: { create: vi.fn(async () => viewer) },
}));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.resetModules();
});

async function openOn(userAgent: string) {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(userAgent);
  vi.resetModules();
  const { editor, fileTabs, item, openWorkspace } = await import("../test/workspace");
  await openWorkspace(fakeProject({ "main.tex": "Hello\n" }));
  const preview = await screen.findByRole("region", { name: "PDF preview, 1 pages" });
  return { files: await item("main.tex"), tab: fileTabs()[0]!, source: await editor("main.tex"), preview };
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
