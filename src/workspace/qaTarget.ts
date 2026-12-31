// What QA commands can do to the workspace. Edits and saves take the same paths as the user's:
// edits are editor transactions, saves go through the project's `writeText`.
import type { RefObject } from "react";
import { flushSync } from "react-dom";
import { type PdfPlace, PlatformError, type QaRecoverAction, type QaState } from "../platform";
import type { QaTarget } from "../qa/bridge";
import { createEditorState, type EditorHandle } from "./EditorPane";
import { type BuildResult, type BuildState, explain } from "./builds";
import type { ToolchainState } from "./CompileSettings";
import type { ShownPdf } from "./PdfPane";
import type { ProjectSession } from "./session";
import type { JumpCommands, Loaded, PdfProgress } from "./Workspace";

type LoadState = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; loaded: Loaded };

export interface WorkspaceParts {
  live: RefObject<{ load: LoadState; pdf: PdfProgress; activePath: string | null }>;
  /** The search for LaTeX: whether it is under way, and its last result. */
  toolchain: RefObject<{ checking: boolean; result: ToolchainState }>;
  editor: RefObject<EditorHandle | null>;
  /** The PDF on screen, if it is one of the open project's document. */
  shownPdf(): ShownPdf | null;
  /** Show `path` in the editor. */
  activate(path: string): void;
  /** Save an open file the way the Save command does. Resolves whether it was written. */
  save(path: string): Promise<boolean>;
  /** Settle one thing an interrupted session left behind, as the recovery dialog does. */
  recover(id: string, action: QaRecoverAction): Promise<void>;
  /** Go from the source to the PDF or back, as the user does. */
  jump: RefObject<JumpCommands>;
  /** Load the workspace again from the core. */
  reload(): void;
}

/** A build as QA shows it. */
function describeBuild(status: BuildState["status"] | BuildResult["outcome"], message: string | null): QaState["compile"] {
  if (status === "idle") return { status: "notCompiled", message };
  return { status: status === "saving" ? "building" : status, message };
}

/** Longest a reload may take before the QA command reports it as stuck. */
const RELOAD_TIMEOUT_MS = 120_000;

/** Frames that take longer than this aren't slow, but stopped. A software-rendered display can need half a second. */
const FRAME_TIMEOUT_MS = 1000;

/** Whether an animation frame runs within `ms`. Web views skip frames for hidden windows. */
export function animationFrameWithin(ms: number): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    requestAnimationFrame(() => {
      clearTimeout(timer);
      resolve(true);
    });
  });
}

const settled = (parts: WorkspaceParts) => {
  const { load, pdf } = parts.live.current;
  return load.status === "error" || (load.status === "ready" && pdf.status !== "loading");
};

export function workspaceQaTarget(parts: WorkspaceParts): QaTarget {
  const loaded = (): Loaded => {
    const { load } = parts.live.current;
    if (load.status === "ready") return load.loaded;
    throw new PlatformError(
      "invalidRequest",
      load.status === "loading" ? "The workspace is still loading." : `The workspace could not be opened: ${load.message}`,
    );
  };

  /** After every wait: a command is about the project that was open when it came. */
  const check = (session: ProjectSession) => {
    if (session.ended) throw new PlatformError("sessionEnded", "The project was closed, or opened again, meanwhile.");
  };

  /** Wait until the workspace and its PDF are on screen, or failed to be. */
  const settle = async () => {
    const started = performance.now();
    while (!settled(parts)) {
      if (performance.now() - started > RELOAD_TIMEOUT_MS) {
        throw new PlatformError("io", "The workspace did not finish loading. Is the window hidden?");
      }
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  };

  /**
   * Wait until what is in view of the PDF of `build` is drawn, or can't be. Then `answer` at once, before
   * another one can take its place: with `false` if that PDF is never going to be shown, because a newer one
   * is or the main file is another one.
   */
  const rendered = async <T,>(build: number, mainFile: string, session: ProjectSession, answer: (shown: boolean) => T): Promise<T> => {
    const started = performance.now();
    for (;;) {
      check(session);
      const { load, pdf } = parts.live.current;
      if (load.status === "ready" && load.loaded.info.mainFile !== mainFile) return answer(false);
      if (pdf.build !== null && pdf.build > build) return answer(false);
      if (pdf.build === build && pdf.status !== "loading") return answer(true);
      if (performance.now() - started > RELOAD_TIMEOUT_MS) {
        throw new PlatformError("io", `The PDF of build ${build} was not drawn. Is the window hidden?`);
      }
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  };

  const viewer = () => {
    const shown = parts.shownPdf();
    if (!shown) throw new PlatformError("notFound", "There is no PDF on screen.");
    return shown.viewer;
  };

  /** Do something to the preview, and resolve to the state once that is drawn. Again if a newer version of the PDF takes its place. */
  const drawnAfter = async (session: ProjectSession, act: (shown: ShownPdf["viewer"]) => Promise<void> | void): Promise<QaState> => {
    const started = performance.now();
    for (;;) {
      const shown = viewer();
      await act(shown);
      await shown.drawn();
      await new Promise((resolve) => setTimeout(resolve)); // a version that is ready takes its place first
      check(session);
      const { problem } = shown;
      if (problem && parts.shownPdf()?.viewer === shown) throw new PlatformError("io", `Page ${problem.page} could not be drawn: ${problem.message}`);
      const state = await target.state(true);
      check(session);
      if (state.ready && parts.shownPdf()?.viewer === shown) return state;
      if (performance.now() - started > RELOAD_TIMEOUT_MS) throw new PlatformError("io", "The PDF keeps changing.");
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  };

  /** What can be read off the page at the top, of the version that is on screen by then. */
  const readPage = async () => {
    for (;;) {
      const shown = parts.shownPdf();
      if (!shown) return null;
      const page = shown.viewer.currentPage;
      const text = await shown.viewer.textOf(page).catch((error: unknown) => {
        if (parts.shownPdf() === shown) throw error;
        return null; // it was closed meanwhile
      });
      if (text !== null && parts.shownPdf() === shown && shown.viewer.currentPage === page) return { viewer: shown.viewer, text, ink: shown.viewer.inkOf(page) };
    }
  };

  /** The state at this moment, given what takes time to find out: whether frames are drawn, and what the page shows. */
  const snapshot = (rendering: boolean, withText: boolean, page: Awaited<ReturnType<typeof readPage>>): QaState => {
    const { load, pdf: progress, activePath } = parts.live.current;
    const current = load.status === "ready" ? load.loaded : null;
    const docs = current?.documents;
    const openFiles = (docs?.paths() ?? []).map((path) => {
      const doc = docs!.state(path).doc;
      const { dirty, conflicts } = docs!.files();
      return { path, lines: doc.lines, dirty: dirty.has(path), conflict: conflicts.has(path), text: withText ? doc.toString() : null };
    });
    const { checking, result } = parts.toolchain.current;
    const shown = progress.status === "loading" ? null : parts.shownPdf();
    const activeState = activePath !== null && docs?.has(activePath) ? docs.state(activePath) : null;
    const build = current?.builds.state();
    const state: QaState = {
      ready: load.status === "ready" && progress.status !== "loading",
      workspace: current?.info ?? null,
      error: load.status === "error" ? load.message : null,
      activeFile: current ? activePath : null,
      activeLine: activeState ? activeState.doc.lineAt(activeState.selection.main.head).number : null,
      openFiles,
      unsavedChanges: openFiles.some((file) => file.dirty),
      recovery: current?.recovery ?? { edits: [], stranded: [] },
      toolchain: { status: checking ? "checking" : result === "error" ? "failed" : "checked" },
      compile: describeBuild(build?.status ?? "idle", build?.message ?? null),
      diagnostics: build?.report?.diagnostics ?? [],
      pdf: {
        status: progress.status,
        build: shown?.build ?? null,
        file: current?.info.pdfFile ?? null,
        pages: shown?.viewer.pageCount ?? 0,
        currentPage: shown?.viewer.currentPage ?? 0,
        zoom: shown?.viewer.scale ?? 0,
        mark: shown?.viewer.mark ?? null,
        shown: page && shown?.viewer === page.viewer ? { text: page.text, ink: page.ink } : null,
        message: progress.message,
      },
      window: { visible: document.visibilityState === "visible", rendering },
    };
    return state;
  };

  const target: QaTarget = {
    async state(withText) {
      const rendering = await animationFrameWithin(FRAME_TIMEOUT_MS);
      for (;;) {
        const page = withText && parts.live.current.pdf.status !== "loading" ? await readPage() : null;
        if (!page || parts.shownPdf()?.viewer === page.viewer) return snapshot(rendering, withText, page);
      }
    },

    async edit(given, line, text) {
      const { documents, session, info } = loaded();
      if (info.readOnly) throw new PlatformError("readOnly", "The project is open in another window, so it can't be edited here.");
      let path = given;
      if (!documents.has(path)) {
        const file = await session.core.readText(path);
        check(session);
        path = file.path; // canonical, so an alias edits the one buffer the file has
        documents.open(path, createEditorState(path, file.text), file.version);
      }
      const doc = documents.state(path).doc;
      if (!Number.isInteger(line) || line < 1 || line > doc.lines + 1) {
        throw new PlatformError("invalidRequest", `${path} has ${doc.lines} lines; line ${line} is out of range.`);
      }
      const change =
        line <= doc.lines
          ? { from: doc.line(line).from, to: doc.line(line).to, insert: text }
          : { from: doc.length, insert: `\n${text}` };
      const spec = { changes: change, selection: { anchor: change.from + change.insert.length }, scrollIntoView: true };

      // Show the file first, then edit through the editor view, as typing would.
      flushSync(() => parts.activate(path));
      const view = parts.editor.current?.view();
      if (view && view.state === documents.state(path)) {
        view.dispatch(spec);
      } else {
        documents.replace(path, documents.state(path).update(spec).state);
      }
    },

    async save(given) {
      const { documents, session } = loaded();
      const canonical = (alias: string) => session.core.readText(alias).then((file) => file.path, () => alias);
      const path = given === null || documents.has(given) ? given : await canonical(given);
      check(session);
      if (path !== null && !documents.has(path)) {
        throw new PlatformError("invalidRequest", `${path} is not open, so it has nothing to save.`);
      }
      const paths = path === null ? documents.paths().filter((p) => documents.isDirty(p)) : [path];
      for (const p of paths) {
        const saved = await parts.save(p);
        check(session);
        if (!saved) throw new PlatformError("io", `${p} was closed before it was saved.`);
      }
    },

    recover: (id, action) => {
      loaded();
      return parts.recover(id, action);
    },

    async compile(wait) {
      const { builds, session, info } = loaded();
      if (info.readOnly) throw new PlatformError("readOnly", "The project is open in another window, so it can't be compiled here.");
      const building = builds.compile();
      if (!wait) return target.state(false);
      const result = await building;
      check(session);
      const report = "report" in result ? result.report : null;
      const rendering = await animationFrameWithin(FRAME_TIMEOUT_MS);
      check(session); // or that would be the state of another project
      const answer = (shown: boolean): QaState => {
        const outcome = shown ? result.outcome : "superseded";
        const message = "message" in result ? result.message : report && outcome !== "succeeded" ? explain(report) : null;
        return { ...snapshot(rendering, false, null), compile: describeBuild(outcome, message), diagnostics: report?.diagnostics ?? [] };
      };
      if (report?.built) return rendered(report.built.build, report.mainFile, session, answer);
      await settle();
      check(session);
      return answer(true);
    },

    cancelCompile: () => loaded().builds.cancel(),

    async showInPdf(given, line) {
      const { documents, session } = loaded();
      let path = given;
      if (!documents.has(path)) {
        const file = await session.core.readText(path);
        check(session);
        path = file.path;
        if (!documents.has(path)) documents.open(path, createEditorState(path, file.text), file.version);
      }
      const { doc } = documents.state(path);
      if (line < 1 || line > doc.lines) {
        throw new PlatformError("invalidRequest", `${path} has ${doc.lines} lines; line ${line} is out of range.`);
      }
      flushSync(() => parts.activate(path));
      const spec = { selection: { anchor: doc.line(line).from }, scrollIntoView: true };
      const view = parts.editor.current?.view();
      if (view && view.state === documents.state(path)) view.dispatch(spec);
      else documents.replace(path, documents.state(path).update(spec).state);
      let place: PdfPlace | null = null;
      const state = await drawnAfter(session, async () => {
        place = await parts.jump.current.toPdf(path, line);
        check(session);
        if (!place) throw new PlatformError("notFound", `The PDF on screen doesn't show line ${line} of ${path}.`);
      });
      // Checked in the state that is the answer, since other jumps can happen until then.
      const { mark } = state.pdf;
      const same = (["page", "x", "y", "width", "height"] as const).every((part) => mark?.[part] === place?.[part]);
      if (mark && !same) throw new PlatformError("io", "Another place in the PDF was shown meanwhile.");
      if (!mark?.inView) throw new PlatformError("io", "The place in the PDF did not come into view.");
      return state;
    },

    async showInSource(point) {
      const { session } = loaded();
      if (point.page > viewer().pageCount) throw new PlatformError("invalidRequest", `The PDF has ${viewer().pageCount} pages.`);
      const place = await parts.jump.current.toSource(point);
      check(session);
      if (!place) throw new PlatformError("notFound", "What is there in the PDF on screen has no source in the project.");
      const state = await target.state(false);
      check(session);
      if (state.activeFile !== place.path || state.activeLine !== place.line) {
        throw new PlatformError("io", "Another place in the source was shown meanwhile.");
      }
      return state;
    },

    async preview({ page, zoom }) {
      const { session } = loaded();
      return drawnAfter(session, (shown) => {
        if (page !== null && (page < 1 || page > shown.pageCount)) {
          throw new PlatformError("invalidRequest", `The PDF has ${shown.pageCount} pages; there is no page ${page}.`);
        }
        if (zoom === 0) shown.fitToWidth();
        else if (zoom !== null) shown.setScale(zoom);
        if (page !== null) shown.scrollToPage(page);
      });
    },

    async reload() {
      parts.reload();
      await settle();
    },
  };
  return target;
}
