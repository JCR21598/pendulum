// QA commands driving the real workspace, the way the QA host does: queue a command on `window`,
// drain, and read the `qa.reply` the UI sends back.
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PlatformProvider } from "../platform/context";
import type { BuildReport, QaReply, QaUiCommand } from "../platform/bindings";
import { PlatformError } from "../platform/platform";
import { type FakePlatform, fakePlatform, SAMPLE_SOURCE, sampleBuild, sampleWorkspace, versionOf } from "../test/fakePlatform";
import { Workspace } from "../workspace/Workspace";

const mark = { page: 5, x: 72, y: 144, width: 200, height: 10, inView: true };
const viewer = await vi.hoisted(async () => (await import("../test/fakeViewer")).fakeViewer({ pageCount: 31, currentPage: 4 }));
vi.mock("../workspace/pdf/viewer", async () => (await import("../test/fakeViewer")).fakeViewerModule(viewer));

beforeEach(() => {
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => setTimeout(() => callback(0), 0));
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  viewer.mark = null;
  viewer.problem = null;
  viewer.reveal.mockImplementation(() => true);
  vi.unstubAllGlobals();
  delete window.__PENDULUM_QA_QUEUE__;
  delete window.__PENDULUM_QA_DRAIN__;
});

/** For waits that include the first render, which takes over a second on a busy machine. */
const SLOW = { timeout: 4000 };
const SECTION = "\\section{Intro}\nFirst line.\n";

function qaPlatform(overrides: Partial<FakePlatform> = {}) {
  const replies: QaReply[] = [];
  const disk = new Map([
    ["main.tex", SAMPLE_SOURCE],
    ["sections/intro.tex", SECTION],
  ]);
  const writeText = vi.fn(async (path: string, text: string) => {
    disk.set(path, text);
    return versionOf(text);
  });
  const platform = fakePlatform({
    qa: true,
    readText: async (path) => {
      const text = disk.get(path);
      if (text === undefined) throw new PlatformError("notFound", `${path} does not exist`);
      return { path, text, version: versionOf(text) };
    },
    writeText,
    qaReply: async (reply) => void replies.push(reply),
    ...overrides,
  });
  render(
    <PlatformProvider platform={platform}>
      <Workspace />
    </PlatformProvider>,
  );
  let nextId = 1;
  /** Send a command as the host does and wait for its reply. */
  const send = async (command: QaUiCommand): Promise<QaReply> => {
    const id = nextId++;
    (window.__PENDULUM_QA_QUEUE__ ??= []).push([id, command]);
    window.__PENDULUM_QA_DRAIN__?.();
    let reply: QaReply | undefined;
    await waitFor(() => {
      reply = replies.find((r) => r.id === id);
      expect(reply).toBeDefined();
    }, SLOW);
    return reply!;
  };
  const readyState = async () => {
    let state: QaReply["state"] = null;
    await waitFor(async () => {
      state = (await send({ command: "state", args: { text: false } })).state;
      expect(state?.ready).toBe(true);
    }, SLOW);
    return state!;
  };
  return { send, readyState, writeText, disk };
}

describe("QA bridge", () => {
  it("reports the workspace state as JSON", async () => {
    const { readyState } = qaPlatform();
    await waitFor(async () => expect((await readyState()).toolchain.status).toBe("checked"), SLOW);
    const state = await readyState();
    expect(state).toEqual({
      ready: true,
      workspace: sampleWorkspace(),
      error: null,
      activeFile: "main.tex",
      activeLine: 1,
      openFiles: [{ path: "main.tex", lines: 5, dirty: false, conflict: false, text: null }],
      unsavedChanges: false,
      recovery: { edits: [], stranded: [] },
      toolchain: { status: "checked" },
      compile: { status: "notCompiled", message: null },
      diagnostics: [],
      pdf: { status: "ready", build: null, file: "main.pdf", pages: 31, currentPage: 4, zoom: 1, mark: null, shown: null, message: null },
      window: { visible: true, rendering: true },
    });
  });

  it("edits a line in the editor and shows the edit in the state", async () => {
    const { send, readyState } = qaPlatform();
    await readyState();
    const reply = await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Edited by QA" } });
    expect(reply.error).toBeNull();
    expect(reply.state?.unsavedChanges).toBe(true);
    expect(reply.state?.openFiles[0]).toMatchObject({ path: "main.tex", dirty: true, lines: 5 });

    const withText = await send({ command: "state", args: { text: true } });
    expect(withText.state?.openFiles[0]?.text).toBe(SAMPLE_SOURCE.replace("Hello", "Edited by QA"));
    // The editor shows it, and marks the file as unsaved.
    const editor = screen.getByRole("textbox", { name: /source: main\.tex/i });
    expect(editor.textContent).toContain("Edited by QA");
    expect(await screen.findByRole("heading", { name: /^main\.tex, unsaved changes$/i })).toBeTruthy();
  });

  it("appends a line one past the end and rejects lines out of range", async () => {
    const { send, readyState } = qaPlatform();
    await readyState();
    const appended = await send({ command: "edit", args: { path: "main.tex", line: 6, text: "% end" } });
    expect(appended.state?.openFiles[0]?.lines).toBe(6);
    const tooFar = await send({ command: "edit", args: { path: "main.tex", line: 9, text: "x" } });
    expect(tooFar.state).toBeNull();
    expect(tooFar.error).toEqual({ code: "invalidRequest", message: expect.stringMatching(/line 9 is out of range/) });
  });

  it("recovers what an interrupted session left, and shows what is left to recover", async () => {
    const id = "a".repeat(32);
    const diskVersion = versionOf(SAMPLE_SOURCE);
    let waiting = [{ id, path: "main.tex", savedAt: 1, disk: "unchanged" as const, diskVersion, diskSavedAt: 1 }];
    const { send, readyState } = qaPlatform({
      listRecovery: async () => ({ edits: waiting, stranded: [] }),
      readRecovery: async () => ({ path: "main.tex", text: "% recovered\n", version: versionOf(SAMPLE_SOURCE) }),
      writeRecovery: async () => {},
      discardRecovery: async (gone) => void (waiting = waiting.filter((edit) => edit.id !== gone)),
    });
    expect((await readyState()).recovery.edits).toEqual(waiting);
    const recovered = await send({ command: "recover", args: { id, action: "restore" } });
    expect(recovered.error).toBeNull();
    expect(recovered.state?.recovery.edits).toEqual([]);
    const { state } = await send({ command: "state", args: { text: true } });
    expect(state?.openFiles[0]).toMatchObject({ path: "main.tex", dirty: true, text: "% recovered\n" });
    expect((await send({ command: "recover", args: { id, action: "restore" } })).error?.code).toBe("notFound");
  });

  it("saves through the platform and clears the unsaved mark", async () => {
    const { send, readyState, writeText, disk } = qaPlatform();
    await readyState();
    await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Saved by QA" } });
    const reply = await send({ command: "save", args: { path: null } });
    expect(reply.error).toBeNull();
    expect(writeText).toHaveBeenCalledWith(
      "main.tex",
      SAMPLE_SOURCE.replace("Hello", "Saved by QA"),
      versionOf(SAMPLE_SOURCE),
    );
    expect(disk.get("main.tex")).toContain("Saved by QA");
    expect(reply.state?.unsavedChanges).toBe(false);
    await waitFor(() => expect(screen.getByRole("heading", { name: "main.tex" })).toBeTruthy());
  });

  it("opens and shows another file to edit it", async () => {
    const { send, readyState } = qaPlatform();
    await readyState();
    const reply = await send({ command: "edit", args: { path: "sections/intro.tex", line: 2, text: "Changed." } });
    expect(reply.state?.activeFile).toBe("sections/intro.tex");
    expect(reply.state?.openFiles.map((f) => [f.path, f.dirty])).toEqual([
      ["main.tex", false],
      ["sections/intro.tex", true],
    ]);
    expect(screen.getByRole("textbox", { name: /source: sections\/intro\.tex/i }).textContent).toContain("Changed.");
  });

  it("passes core errors through with their codes", async () => {
    const { send, readyState } = qaPlatform({
      writeText: async () => {
        throw new PlatformError("pathRejected", "main.tex could not be opened inside the allowed folder");
      },
    });
    await readyState();
    expect((await send({ command: "edit", args: { path: "missing.tex", line: 1, text: "x" } })).error?.code).toBe(
      "notFound",
    );
    await send({ command: "edit", args: { path: "main.tex", line: 1, text: "x" } });
    expect((await send({ command: "save", args: { path: "main.tex" } })).error?.code).toBe("pathRejected");
    expect((await send({ command: "save", args: { path: "other.tex" } })).error?.code).toBe("invalidRequest");
  });

  it("compiles and waits for that build's result and PDF", async () => {
    const error = { severity: "error" as const, message: "Undefined control sequence.", file: "main.tex", line: 3 };
    const reports: Partial<BuildReport>[] = [{}, { outcome: "failed", built: null, diagnostics: [error] }, { outcome: "timedOut", built: null, message: "Too long." }];
    const { send, readyState, writeText } = qaPlatform({ build: async () => sampleBuild(reports.shift()) });
    await readyState();
    await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Edited" } });
    const compile = async () => (await send({ command: "compile", args: { wait: true } })).state!;
    expect(await compile()).toMatchObject({
      compile: { status: "succeeded", message: null },
      diagnostics: [],
      unsavedChanges: false,
      workspace: { builtPdf: { build: 1 } },
      pdf: { status: "ready" },
    });
    expect(writeText).toHaveBeenCalledTimes(1);
    expect(await compile()).toMatchObject({
      compile: { status: "failed", message: "main.tex, line 3: Undefined control sequence." },
      diagnostics: [error],
      pdf: { status: "ready" }, // the one from before
    });
    expect(await compile()).toMatchObject({ compile: { status: "timedOut", message: "Too long." }, diagnostics: [] });
  });

  it("tells a build that was cancelled or replaced from one that failed", async () => {
    const ends: Array<(report: BuildReport) => void> = [];
    const { send, readyState } = qaPlatform({ build: () => new Promise((resolve) => ends.push(resolve)) });
    await readyState();
    const wait = { command: "compile", args: { wait: true } } as const;
    const first = send(wait);
    await waitFor(() => expect(ends).toHaveLength(1));
    await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Edited" } });
    const { state } = await send({ command: "compile", args: { wait: false } });
    expect(state!.compile.status).toBe("building");
    expect((await first).state!.compile).toEqual({ status: "superseded", message: null });

    const second = send(wait); // the same build: nothing changed since
    await waitFor(() => expect(ends).toHaveLength(2));
    await send({ command: "cancelCompile" });
    expect((await second).state!.compile).toEqual({ status: "cancelled", message: null });
  });

  it("answers a waiting compile only once the PDF of that build is drawn", async () => {
    let built = 0;
    const { send, readyState } = qaPlatform({ build: async () => sampleBuild({ built: { build: ++built } }) });
    await readyState();
    const draws: (() => void)[] = [];
    viewer.drawn.mockImplementation(() => new Promise<void>((resolve) => draws.push(resolve)));
    let answered = false;
    const reply = send({ command: "compile", args: { wait: true } }).finally(() => (answered = true));
    await waitFor(() => expect(draws).toHaveLength(1));
    const during = (await send({ command: "state", args: { text: false } })).state!;
    expect(during.pdf.status).toBe("loading");
    expect(answered).toBe(false);
    draws[0]!();
    const { state } = await reply;
    expect(state!.compile.status).toBe("succeeded");
    expect(state!.pdf).toMatchObject({ status: "ready", build: 1 });

    // A newer build's PDF takes its place before it is drawn.
    const second = send({ command: "compile", args: { wait: true } });
    await waitFor(() => expect(draws).toHaveLength(2));
    await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Newer" } });
    const third = send({ command: "compile", args: { wait: true } });
    await waitFor(() => expect(draws).toHaveLength(3));
    draws[1]!(); // too late
    expect((await second).state!.compile.status).toBe("superseded");
    draws[2]!();
    expect((await third).state!).toMatchObject({ compile: { status: "succeeded" }, pdf: { status: "ready", build: 3 } });
    viewer.drawn.mockImplementation(async () => {});
  });

  it("jumps from the source to the PDF and back", async () => {
    const findInPdf = vi.fn(async (_build: number, path: string) => (path === "main.tex" ? null : { page: 5, x: 72, y: 144, width: 200, height: 10 }));
    const findInSource = vi.fn(async (_build: number, page: number) => (page === 1 ? null : { path: "sections/intro.tex", line: 2 }));
    const { send, readyState } = qaPlatform({ findInPdf, findInSource });
    await readyState();
    const early = await send({ command: "showInPdf", args: { path: "main.tex", line: 1 } });
    expect(early.error).toMatchObject({ code: "notFound" }); // no build made this PDF
    expect(findInPdf).not.toHaveBeenCalled();

    await send({ command: "compile", args: { wait: true } });
    viewer.reveal.mockImplementation((place) => {
      if (place.page > viewer.pageCount) return false;
      viewer.mark = mark;
      return true;
    });
    const there = await send({ command: "showInPdf", args: { path: "sections/intro.tex", line: 2 } });
    expect(there.error).toBeNull();
    expect(there.state).toMatchObject({ activeFile: "sections/intro.tex", activeLine: 2, pdf: { build: 1, mark } });
    expect(findInPdf).toHaveBeenCalledWith(1, "sections/intro.tex", 2);

    await send({ command: "showInPdf", args: { path: "sections/intro.tex", line: 1 } });
    const back = await send({ command: "showInSource", args: { page: 5, x: 80, y: 150 } });
    expect(findInSource).toHaveBeenCalledWith(1, 5, 80, 150);
    expect(back.state).toMatchObject({ activeFile: "sections/intro.tex", activeLine: 2 });

    for (const command of [
      { command: "showInPdf", args: { path: "main.tex", line: 1 } },
      { command: "showInSource", args: { page: 1, x: 0, y: 0 } },
    ] as const) {
      expect((await send(command)).error).toMatchObject({ code: "notFound" });
    }
    for (const command of [
      { command: "showInPdf", args: { path: "main.tex", line: 99 } },
      { command: "showInSource", args: { page: 32, x: 0, y: 0 } },
    ] as const) {
      expect((await send(command)).error).toMatchObject({ code: "invalidRequest" });
    }
  });

  it("doesn't answer a jump that leads nowhere, or whose page isn't drawn, as if it had worked", async () => {
    const place = { page: 70, x: 72, y: 144, width: 200, height: 10 };
    const { send, readyState } = qaPlatform({ findInPdf: async () => place });
    await readyState();
    viewer.reveal.mockImplementation(({ page }) => {
      if (page <= viewer.pageCount) viewer.mark = mark;
      return page <= viewer.pageCount;
    });
    await send({ command: "compile", args: { wait: true } });
    const jump = { command: "showInPdf", args: { path: "main.tex", line: 1 } } as const;
    expect((await send(jump)).error).toMatchObject({ code: "notFound" }); // there is no page 70
    place.page = 5;
    expect((await send(jump)).error).toBeNull();
    viewer.mark = null;
    viewer.reveal.mockImplementation(() => true);
    expect((await send(jump)).error).toMatchObject({ code: "io", message: expect.stringContaining("come into view") });
    viewer.problem = { page: 5, message: "Out of memory" };
    expect((await send({ command: "preview", args: { page: 5, zoom: null } })).error).toMatchObject({
      code: "io",
      message: "Page 5 could not be drawn: Out of memory",
    });
  });

  it("never answers a compile with the PDF of a newer build", async () => {
    let built = 0;
    const { send, readyState } = qaPlatform({ build: async () => sampleBuild({ built: { build: ++built } }) });
    await readyState();
    // The first compile waits for a frame until the PDF of the second is on screen.
    const frames: FrameRequestCallback[] = [];
    const frame = window.requestAnimationFrame;
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
    const first = send({ command: "compile", args: { wait: true } });
    await waitFor(() => expect(frames.length).toBeGreaterThan(0));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    vi.stubGlobal("requestAnimationFrame", frame);
    await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Newer" } });
    const second = (await send({ command: "compile", args: { wait: true } })).state!;
    expect(second).toMatchObject({ compile: { status: "succeeded" }, pdf: { build: 2 } });
    frames.forEach((callback) => callback(0));
    expect((await first).state!).toMatchObject({ compile: { status: "superseded" }, pdf: { build: 2 } });
  });

  it("doesn't take the place that another jump showed for its own", async () => {
    const places = [1, 5].map((page) => ({ page, x: 72, y: 144, width: 200, height: 10 }));
    const { send, readyState } = qaPlatform({ findInPdf: async (_build, _path, line) => places[line - 1]! });
    await readyState();
    await send({ command: "compile", args: { wait: true } });
    viewer.reveal.mockImplementation((place) => {
      viewer.mark = { ...place, inView: true };
      return true;
    });
    let draw!: () => void;
    viewer.drawn.mockImplementationOnce(() => new Promise<void>((resolve) => (draw = resolve)));
    const first = send({ command: "showInPdf", args: { path: "main.tex", line: 1 } });
    await waitFor(() => expect(draw).toBeDefined());
    expect((await send({ command: "showInPdf", args: { path: "main.tex", line: 2 } })).error).toBeNull();
    draw();
    expect((await first).error).toMatchObject({ code: "io", message: "Another place in the PDF was shown meanwhile." });
  });

  it("doesn't answer a jump with a state that is of a later one", async () => {
    const places = [1, 5].map((page) => ({ page, x: 72, y: 144, width: 200, height: 10 }));
    let line = 3;
    const { send, readyState } = qaPlatform({
      findInPdf: async (_build, _path, at) => places[at - 1]!,
      findInSource: async () => ({ path: "main.tex", line }),
    });
    await readyState();
    await send({ command: "compile", args: { wait: true } });
    viewer.reveal.mockImplementation((place) => {
      viewer.mark = { ...place, inView: true };
      return true;
    });
    // The text of the page is read after the first place is drawn, and the user goes elsewhere meanwhile.
    viewer.textOf.mockImplementationOnce(async () => {
      viewer.mark = { ...places[1]!, inView: true };
      return "";
    });
    const there = await send({ command: "showInPdf", args: { path: "main.tex", line: 1 } });
    expect(there.error).toMatchObject({ code: "io", message: "Another place in the PDF was shown meanwhile." });

    const frames: FrameRequestCallback[] = [];
    const frame = window.requestAnimationFrame;
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
    const back = send({ command: "showInSource", args: { page: 5, x: 80, y: 150 } });
    await waitFor(() => expect(frames.length).toBeGreaterThan(0));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    vi.stubGlobal("requestAnimationFrame", frame);
    line = 2;
    expect((await send({ command: "showInSource", args: { page: 5, x: 80, y: 150 } })).state!.activeLine).toBe(2);
    frames.forEach((callback) => callback(0));
    expect((await back).error).toMatchObject({ code: "io", message: "Another place in the source was shown meanwhile." });
  });

  it("turns the page of the version on screen when that is another one by the time it is drawn", async () => {
    const { send, readyState } = qaPlatform();
    await readyState();
    const { PdfViewer } = await import("../workspace/pdf/viewer");
    const newer = { ...viewer, pageCount: 32, scrollToPage: vi.fn(), drawn: vi.fn(async () => {}) };
    vi.mocked(PdfViewer.create).mockResolvedValueOnce(newer as never);
    let drawn!: () => void;
    viewer.drawn.mockImplementationOnce(() => new Promise<void>((resolve) => (drawn = resolve)));
    const turned = send({ command: "preview", args: { page: 9, zoom: null } });
    await waitFor(() => expect(drawn).toBeDefined());
    await send({ command: "compile", args: { wait: true } });
    drawn();
    expect((await turned).state!.pdf).toMatchObject({ build: 1, pages: 32 });
    expect(newer.scrollToPage).toHaveBeenCalledWith(9);
  });

  it("reads a PDF again that couldn't be read, also when the next build makes the same one", async () => {
    let broken = true;
    const readBuiltPdf = vi.fn(async () => {
      if (broken) throw new PlatformError("io", "the disk is busy");
      return new TextEncoder().encode("%PDF-1.7");
    });
    const { send, readyState } = qaPlatform({ readBuiltPdf });
    await readyState();
    const compile = { command: "compile", args: { wait: true } } as const;
    expect((await send(compile)).state!.pdf).toMatchObject({ status: "error", build: null, message: "the disk is busy" });
    broken = false;
    expect((await send(compile)).state!.pdf).toMatchObject({ status: "ready", build: 1, message: null });
    await send(compile);
    expect(readBuiltPdf).toHaveBeenCalledTimes(2); // not again once it is shown
  });

  it("turns pages and zooms, and tells what the page shows", async () => {
    const { send, readyState } = qaPlatform();
    await readyState();
    viewer.textOf.mockResolvedValue("A page of text");
    viewer.inkOf.mockReturnValue(0.1);
    const { state } = await send({ command: "preview", args: { page: 7, zoom: 1.5 } });
    expect(viewer.scrollToPage).toHaveBeenCalledWith(7);
    expect(viewer.setScale).toHaveBeenCalledWith(1.5);
    expect(state!.pdf.shown).toEqual({ text: "A page of text", ink: 0.1 });
    await send({ command: "preview", args: { page: null, zoom: 0 } });
    expect(viewer.fitToWidth).toHaveBeenCalledTimes(1);
    expect(viewer.scrollToPage).toHaveBeenCalledTimes(1);
    expect((await send({ command: "preview", args: { page: 32, zoom: null } })).error).toMatchObject({ code: "invalidRequest" });
  });

  it("says why a build couldn't run", async () => {
    const { send, readyState } = qaPlatform({
      writeText: async () => {
        throw new PlatformError("permissionDenied", "permission denied");
      },
    });
    await readyState();
    await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Edited" } });
    const { state } = await send({ command: "compile", args: { wait: true } });
    expect(state!.compile).toMatchObject({ status: "notRun", message: expect.stringContaining("main.tex couldn't be saved") });
  });

  it("reloads the workspace, dropping unsaved edits", async () => {
    const openWorkspace = vi.fn(async () => sampleWorkspace());
    const { send, readyState } = qaPlatform({ openWorkspace, readInfo: async () => sampleWorkspace() });
    await readyState();
    await send({ command: "edit", args: { path: "main.tex", line: 3, text: "Gone after reload" } });
    const reply = await send({ command: "reload" });
    expect(openWorkspace).toHaveBeenCalledTimes(2);
    expect(reply.state).toMatchObject({ ready: true, unsavedChanges: false, activeFile: "main.tex" });
  });

  it("reports a missing PDF without failing the workspace", async () => {
    const { readyState } = qaPlatform({
      readPdf: async () => {
        throw new PlatformError("notFound", "main.pdf does not exist");
      },
    });
    const state = await readyState();
    expect(state.pdf).toEqual({
      status: "missing",
      build: null,
      file: "main.pdf",
      pages: 0,
      currentPage: 0,
      zoom: 0,
      mark: null,
      shown: null,
      message: "main.pdf does not exist",
    });
    expect(screen.getByText(/no pdf yet/i)).toBeTruthy();
  });

  it("reports when animation frames are paused", async () => {
    vi.stubGlobal("requestAnimationFrame", () => 0); // a hidden window never runs the frame
    const { send } = qaPlatform();
    await waitFor(async () => {
      expect((await send({ command: "state", args: { text: false } })).state?.window.rendering).toBe(false);
    }, { timeout: 4000 });
  });

  it("is not installed outside QA mode", async () => {
    render(
      <PlatformProvider platform={fakePlatform()}>
        <Workspace />
      </PlatformProvider>,
    );
    await screen.findByRole("region", { name: /pdf preview, 31 pages/i });
    await act(async () => {});
    expect(window.__PENDULUM_QA_DRAIN__).toBeUndefined();
  });
});
