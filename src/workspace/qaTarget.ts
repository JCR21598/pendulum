// What QA commands can do to the workspace. Edits and saves take the same paths as the user's:
// edits are editor transactions, saves go through the project's `writeText`.
import type { RefObject } from "react";
import { flushSync } from "react-dom";
import { PlatformError, type QaRecoverAction, type QaState } from "../platform";
import type { QaTarget } from "../qa/bridge";
import { createEditorState, type EditorHandle } from "./EditorPane";
import { type BuildResult, type BuildState, explain } from "./builds";
import type { ToolchainState } from "./CompileSettings";
import type { PdfHandle } from "./PdfPane";
import type { ProjectSession } from "./session";
import type { Loaded, PdfProgress } from "./Workspace";

type LoadState = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; loaded: Loaded };

export interface WorkspaceParts {
  live: RefObject<{ load: LoadState; pdf: PdfProgress; activePath: string | null }>;
  /** The search for LaTeX: whether it is under way, and its last result. */
  toolchain: RefObject<{ checking: boolean; result: ToolchainState }>;
  editor: RefObject<EditorHandle | null>;
  pdf: RefObject<PdfHandle | null>;
  /** Show `path` in the editor. */
  activate(path: string): void;
  /** Save an open file the way the Save command does. Resolves whether it was written. */
  save(path: string): Promise<boolean>;
  /** Settle one thing an interrupted session left behind, as the recovery dialog does. */
  recover(id: string, action: QaRecoverAction): Promise<void>;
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

  const target: QaTarget = {
    async state(withText) {
      const { load, pdf: progress, activePath } = parts.live.current;
      const current = load.status === "ready" ? load.loaded : null;
      const docs = current?.documents;
      const openFiles = (docs?.paths() ?? []).map((path) => {
        const doc = docs!.state(path).doc;
        const { dirty, conflicts } = docs!.files();
        return { path, lines: doc.lines, dirty: dirty.has(path), conflict: conflicts.has(path), text: withText ? doc.toString() : null };
      });
      const { checking, result } = parts.toolchain.current;
      const viewer = progress.status === "ready" ? parts.pdf.current?.viewer() : null;
      const build = current?.builds.state();
      const state: QaState = {
        ready: load.status === "ready" && progress.status !== "loading",
        workspace: current?.info ?? null,
        error: load.status === "error" ? load.message : null,
        activeFile: current ? activePath : null,
        openFiles,
        unsavedChanges: openFiles.some((file) => file.dirty),
        recovery: current?.recovery ?? { edits: [], stranded: [] },
        toolchain: { status: checking ? "checking" : result === "error" ? "failed" : "checked" },
        compile: describeBuild(build?.status ?? "idle", build?.message ?? null),
        diagnostics: build?.report?.diagnostics ?? [],
        pdf: {
          status: progress.status,
          file: current?.info.pdfFile ?? null,
          pages: viewer?.pageCount ?? 0,
          currentPage: viewer?.currentPage ?? 0,
          message: "message" in progress ? progress.message : null,
        },
        window: { visible: document.visibilityState === "visible", rendering: await animationFrameWithin(250) },
      };
      return state;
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
      await settle();
      const state = await target.state(false);
      check(session); // or that would be the state of another project
      const report = "report" in result ? result.report : null;
      const message = "message" in result ? result.message : report && result.outcome !== "succeeded" ? explain(report) : null;
      return { ...state, compile: describeBuild(result.outcome, message), diagnostics: report?.diagnostics ?? [] };
    },

    cancelCompile: () => loaded().builds.cancel(),

    async reload() {
      parts.reload();
      await settle();
    },
  };
  return target;
}
