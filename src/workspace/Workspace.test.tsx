import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PlatformProvider } from "../platform/context";
import { type Platform, PlatformError } from "../platform/platform";
import { fakePlatform, sampleToolchain } from "../test/fakePlatform";
import { Workspace } from "./Workspace";

// jsdom has no canvas, so the pdf.js viewer is replaced with a stand-in that records zoom calls.
const viewer = vi.hoisted(() => ({
  pageCount: 31,
  scale: 1,
  fitWidth: true,
  firstRender: Promise.resolve(12),
  zoomBy: vi.fn(),
  fitToWidth: vi.fn(),
  onChange: vi.fn(() => () => {}),
  destroy: vi.fn(),
}));
vi.mock("./pdf/viewer", () => ({
  loadPdf: vi.fn(() => ({ promise: Promise.resolve({ numPages: 31 }), destroy: vi.fn(async () => {}) })),
  openPdf: vi.fn(async () => ({ numPages: 31 })),
  closePdf: vi.fn(async () => {}),
  PdfViewer: { create: vi.fn(async () => viewer) },
}));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function renderWorkspace(platform: Platform = fakePlatform()) {
  return render(
    <PlatformProvider platform={platform}>
      <Workspace />
    </PlatformProvider>,
  );
}

const isMac = /Mac/.test(navigator.userAgent);
const mod = isMac ? "{Meta>}" : "{Control>}";
const modUp = isMac ? "{/Meta}" : "{/Control}";

describe("Workspace", () => {
  it("shows the main source file in the editor", async () => {
    renderWorkspace();
    expect(await screen.findByRole("heading", { name: "Sample paper" })).toBeTruthy();
    const editor = await screen.findByRole("textbox", { name: /source: main\.tex/i });
    expect(editor.textContent).toContain("\\documentclass[11pt]{article}");
  });

  it("shows the PDF with its page count and zoom controls", async () => {
    renderWorkspace();
    expect(await screen.findByRole("region", { name: /pdf preview, 31 pages/i })).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: /zoom in/i }));
    expect(viewer.zoomBy).toHaveBeenCalledWith(1.2);
    await userEvent.click(screen.getByRole("button", { name: /fit width/i }));
    expect(viewer.fitToWidth).toHaveBeenCalled();
  });

  it("has a keyboard-operable divider between editor and preview", async () => {
    renderWorkspace();
    const divider = await screen.findByRole("separator", { name: /resize editor and preview/i });
    expect(divider.tabIndex).toBe(0);
    divider.focus();
    expect(document.activeElement).toBe(divider);
  });

  it("moves focus between the panes with Mod+1 and Mod+2", async () => {
    renderWorkspace();
    const editor = await screen.findByRole("textbox", { name: /source: main\.tex/i });
    const preview = await screen.findByRole("region", { name: /pdf preview/i });

    await userEvent.keyboard(`${mod}2${modUp}`);
    expect(document.activeElement).toBe(preview);
    await userEvent.keyboard(`${mod}1${modUp}`);
    expect(document.activeElement).toBe(editor);
  });

  it("starts the F6 pane cycle at the editor, then moves on to the preview and the files", async () => {
    renderWorkspace();
    const editor = await screen.findByRole("textbox", { name: /source: main\.tex/i });
    const preview = await screen.findByRole("region", { name: /pdf preview/i });

    await userEvent.keyboard("{F6}");
    expect(document.activeElement).toBe(editor);
    await userEvent.keyboard("{F6}");
    expect(document.activeElement).toBe(preview);
    await userEvent.keyboard("{F6}");
    expect(document.activeElement?.getAttribute("role")).toBe("treeitem");
  });

  it("zooms the PDF from the keyboard when the preview has focus", async () => {
    renderWorkspace();
    const preview = await screen.findByRole("region", { name: /pdf preview/i });
    act(() => preview.focus());
    await userEvent.keyboard(`${mod}=${modUp}`);
    expect(viewer.zoomBy).toHaveBeenCalledWith(1.2);
    await userEvent.keyboard(`${mod}-${modUp}`);
    expect(viewer.zoomBy).toHaveBeenCalledWith(1 / 1.2);
  });

  it("reports the TeX installation it found", async () => {
    renderWorkspace();
    expect(await screen.findByRole("button", { name: "TeX Live 2026" })).toBeTruthy();
  });

  it("says when the TeX installation has problems", async () => {
    const issues = [{ severity: "error" as const, setting: null, program: "latexmk" as const, message: "latexmk isn't installed." }];
    renderWorkspace(fakePlatform({ detectToolchain: async () => sampleToolchain(["latexmk"], { issues }) }));
    expect(await screen.findByRole("button", { name: "LaTeX: 1 problem" })).toBeTruthy();
  });

  it("shows an error when the workspace can't be loaded", async () => {
    const platform = fakePlatform({
      openWorkspace: () => Promise.reject(new PlatformError("notFound", "scope root does not exist")),
    });
    renderWorkspace(platform);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toMatch(/could not be opened: scope root does not exist/);
  });

  it("still opens the project when its main file can't be read, and says why", async () => {
    const platform = fakePlatform({
      readText: () => Promise.reject(new PlatformError("pathRejected", "main.tex resolves outside the allowed folder")),
    });
    renderWorkspace(platform);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toMatch(/main\.tex could not be opened: main\.tex resolves outside the allowed folder/);
    expect(await screen.findByRole("tree", { name: /files in sample paper/i })).toBeTruthy();
  });

  it("doesn't report diagnostics in a normal session", async () => {
    const reportDiagnostics = vi.fn(async () => {});
    renderWorkspace(fakePlatform({ reportDiagnostics }));
    await screen.findByRole("region", { name: /pdf preview, 31 pages/i });
    await waitFor(() => expect(reportDiagnostics).not.toHaveBeenCalled());
  });

  it("reports window visibility, including the starting state, in diagnostics runs", async () => {
    // WebKit pauses animation frames, and so pdf.js rendering, while the window is hidden; a
    // measurement run must be able to tell a hidden window from a hang.
    const reportDiagnostics = vi.fn(async () => {});
    renderWorkspace(fakePlatform({ diagnostics: "measure", reportDiagnostics }));
    await screen.findByRole("heading", { name: "Sample paper" });
    expect(reportDiagnostics).toHaveBeenCalledWith("visibility", { hidden: 0 });
    reportDiagnostics.mockClear();
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(reportDiagnostics).toHaveBeenCalledWith("visibility", { hidden: 1 });
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(reportDiagnostics).toHaveBeenCalledWith("visibility", { hidden: 0 });
  });

  it("reports readiness and exits in a smoke run", async () => {
    const reportDiagnostics = vi.fn(async () => {});
    renderWorkspace(fakePlatform({ diagnostics: "smoke", reportDiagnostics }));
    await waitFor(() => expect(reportDiagnostics).toHaveBeenCalledWith("done", expect.any(Object)));
    const ready = reportDiagnostics.mock.calls.find((call) => (call as unknown[])[0] === "ready") as unknown[];
    expect(ready[1]).toMatchObject({ "pdf.pages": 31, "source.chars": expect.any(Number) });
  });
});
