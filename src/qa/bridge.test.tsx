// QA commands driving the real workspace, the way the QA host does: queue a command on `window`,
// drain, and read the `qa.reply` the UI sends back.
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PlatformProvider } from "../platform/context";
import type { BuildReport, QaReply, QaUiCommand } from "../platform/bindings";
import { PlatformError } from "../platform/platform";
import { type FakePlatform, fakePlatform, SAMPLE_SOURCE, sampleBuild, sampleWorkspace, versionOf } from "../test/fakePlatform";
import { Workspace } from "../workspace/Workspace";

const viewer = vi.hoisted(() => ({
  pageCount: 31,
  currentPage: 4,
  scale: 1,
  fitWidth: true,
  firstRender: Promise.resolve(12),
  zoomBy: () => {},
  fitToWidth: () => {},
  onChange: () => () => {},
  destroy: () => {},
}));
vi.mock("../workspace/pdf/viewer", () => ({
  loadPdf: () => ({ promise: Promise.resolve({ numPages: 31 }), destroy: async () => {} }),
  PdfViewer: { create: async () => viewer },
}));

beforeEach(() => {
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => setTimeout(() => callback(0), 0));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  delete window.__PENDULUM_QA_QUEUE__;
  delete window.__PENDULUM_QA_DRAIN__;
});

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
    });
    return reply!;
  };
  const readyState = async () => {
    let state: QaReply["state"] = null;
    await waitFor(async () => {
      state = (await send({ command: "state", args: { text: false } })).state;
      expect(state?.ready).toBe(true);
    });
    return state!;
  };
  return { send, readyState, writeText, disk };
}

describe("QA bridge", () => {
  it("reports the workspace state as JSON", async () => {
    const { readyState } = qaPlatform();
    await waitFor(async () => expect((await readyState()).toolchain.status).toBe("checked"));
    const state = await readyState();
    expect(state).toEqual({
      ready: true,
      workspace: sampleWorkspace(),
      error: null,
      activeFile: "main.tex",
      openFiles: [{ path: "main.tex", lines: 5, dirty: false, conflict: false, text: null }],
      unsavedChanges: false,
      recovery: { edits: [], stranded: [] },
      toolchain: { status: "checked" },
      compile: { status: "notCompiled", message: null },
      diagnostics: [],
      pdf: { status: "ready", file: "main.pdf", pages: 31, currentPage: 4, message: null },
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
    expect(state.pdf).toEqual({ status: "missing", file: "main.pdf", pages: 0, currentPage: 0, message: "main.pdf does not exist" });
    expect(screen.getByText(/no pdf yet/i)).toBeTruthy();
  });

  it("reports when animation frames are paused", async () => {
    vi.stubGlobal("requestAnimationFrame", () => 0); // a hidden window never runs the frame
    const { send } = qaPlatform();
    await waitFor(async () => {
      expect((await send({ command: "state", args: { text: false } })).state?.window.rendering).toBe(false);
    });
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
