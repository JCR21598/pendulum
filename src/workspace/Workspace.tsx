import { type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import {
  type Platform,
  PlatformError,
  type TextFile,
  type ToolchainStatus,
  usePlatform,
  type WorkspaceInfo,
} from "../platform";
import type { QaTarget } from "../qa/bridge";
import { Documents } from "./documents";
import { createEditorState, EditorPane, type EditorHandle, isMac } from "./EditorPane";
import { PdfPane, type PdfHandle, type PdfTimings } from "./PdfPane";
import { workspaceQaTarget } from "./qaTarget";

export interface LoadTimings {
  workspaceMs: number;
  sourceMs: number;
  pdfMs: number;
}

/** The compiled PDF as loaded: its bytes, or why there are none to show. */
export type PdfSource = { status: "loaded"; data: Uint8Array } | { status: "missing" | "error"; message: string };

export interface Loaded {
  info: WorkspaceInfo;
  source: TextFile;
  pdf: PdfSource;
  timings: LoadTimings;
  documents: Documents;
}

type LoadState = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; loaded: Loaded };

/** How far the PDF preview got: `ready` once its first page is on screen. */
export type PdfProgress = { status: "loading" | "ready" } | { status: "missing" | "error"; message: string };

async function timed<T>(work: Promise<T>): Promise<[T, number]> {
  const started = performance.now();
  const value = await work;
  return [value, performance.now() - started];
}

async function readPdf(platform: Platform, path: string): Promise<PdfSource> {
  try {
    return { status: "loaded", data: await platform.readPdf(path) };
  } catch (error) {
    // The source still opens without a PDF; the preview says why there is none.
    const message = error instanceof Error ? error.message : String(error);
    return { status: error instanceof PlatformError && error.code === "notFound" ? "missing" : "error", message };
  }
}

async function loadWorkspace(platform: Platform): Promise<Loaded> {
  const [info, workspaceMs] = await timed(platform.openWorkspace());
  if (!info.mainFile || !info.pdfFile) throw new Error("the project has no main file");
  const { mainFile, pdfFile } = info;
  const [[source, sourceMs], [pdf, pdfMs]] = await Promise.all([
    timed(platform.readText(mainFile)),
    timed(readPdf(platform, pdfFile)),
  ]);
  const documents = new Documents();
  documents.open(source.path, createEditorState(source.path, source.text));
  return { info, source, pdf, timings: { workspaceMs, sourceMs, pdfMs }, documents };
}

function useLayoutStorage(): Storage | undefined {
  try {
    return window.localStorage;
  } catch {
    return undefined; // storage can be unavailable; the layout then just isn't remembered
  }
}

/**
 * Pane focus shortcuts: Mod+1 editor, Mod+2 preview, F6 cycles between them.
 * Captured at the window so they work wherever focus is, including inside CodeMirror.
 */
function usePaneShortcuts(editor: RefObject<EditorHandle | null>, pdf: RefObject<PdfHandle | null>) {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const mod = isMac ? event.metaKey : event.ctrlKey;
      const plainMod = mod && !event.shiftKey && !event.altKey;
      if (plainMod && event.key === "1") {
        event.preventDefault();
        editor.current?.focus();
      } else if (plainMod && event.key === "2") {
        event.preventDefault();
        pdf.current?.focus();
      } else if (event.key === "F6" && !mod && !event.altKey) {
        event.preventDefault();
        (editor.current?.hasFocus() ? pdf.current : editor.current)?.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [editor, pdf]);
}

/** In QA builds, hand the QA bridge a way to drive this workspace (see `src/qa/`). */
function useQaBridge(platform: Platform, target: () => QaTarget) {
  useEffect(() => {
    if (!platform.qa) return;
    let detach: (() => void) | null = null;
    let cancelled = false;
    void import("../qa/bridge").then(({ attachQaTarget }) => {
      if (!cancelled) detach = attachQaTarget(platform, target());
    });
    return () => {
      cancelled = true;
      detach?.();
    };
  }, [platform, target]);
}

function ToolchainBadge({ status }: { status: ToolchainStatus | "error" | null }) {
  if (status === null) return <span className="badge">Checking for LaTeX…</span>;
  if (status === "error") return <span className="badge badge-warn">LaTeX check failed</span>;
  const { found, version } = status.latexmk;
  if (!found) return <span className="badge badge-warn">latexmk not found</span>;
  return <span className="badge badge-ok">latexmk {version ?? "(version unknown)"}</span>;
}

function PdfUnavailable({ name, pdf }: { name: string; pdf: Exclude<PdfSource, { status: "loaded" }> }) {
  return (
    <section className="pane" aria-labelledby="preview-title">
      <header className="pane-header">
        <h2 id="preview-title" className="pane-title">
          {name}
        </h2>
      </header>
      <p className="pane-message" role={pdf.status === "error" ? "alert" : "status"}>
        {pdf.status === "missing" ? "No PDF yet. It appears here once the project is compiled." : `The PDF could not be loaded: ${pdf.message}`}
      </p>
    </section>
  );
}

export function Workspace() {
  const platform = usePlatform();
  const [state, setState] = useState<LoadState>({ status: "loading" });
  const [generation, setGeneration] = useState(0);
  const [activePath, setActivePath] = useState<string | null>(null);
  const [, setEdits] = useState(0);
  const [toolchain, setToolchain] = useState<ToolchainStatus | "error" | null>(null);
  const editorRef = useRef<EditorHandle>(null);
  const pdfRef = useRef<PdfHandle>(null);
  // The latest load, PDF progress and active file, for code outside React's render (QA).
  const live = useRef<{ load: LoadState; pdf: PdfProgress; activePath: string | null }>({
    load: state,
    pdf: { status: "loading" },
    activePath: null,
  });
  const storage = useLayoutStorage();
  const layout = useDefaultLayout({ id: "pendulum.workspace", panelIds: ["editor", "preview"], storage });

  usePaneShortcuts(editorRef, pdfRef);

  // WebKit pauses animation frames, and with them pdf.js rendering, while the window is hidden or
  // fully covered. Measurement runs log visibility so a stalled run can be told apart from a hang.
  useEffect(() => {
    if (platform.diagnostics === "off") return;
    const report = () =>
      void platform
        .reportDiagnostics("visibility", { hidden: document.visibilityState === "hidden" ? 1 : 0 })
        .catch(() => {});
    report(); // the starting state too: a window can open hidden
    document.addEventListener("visibilitychange", report);
    return () => document.removeEventListener("visibilitychange", report);
  }, [platform]);

  useEffect(() => {
    let cancelled = false;
    const settle = (next: LoadState) => {
      if (cancelled) return;
      live.current.load = next;
      if (next.status === "ready") {
        const { pdf, source } = next.loaded;
        live.current.pdf = pdf.status === "loaded" ? { status: "loading" } : pdf;
        live.current.activePath = source.path;
        setActivePath(source.path);
      } else if (next.status === "error") {
        live.current.pdf = { status: "error", message: next.message };
      }
      setState(next);
    };
    live.current = { load: { status: "loading" }, pdf: { status: "loading" }, activePath: null };
    loadWorkspace(platform).then(
      (loaded) => settle({ status: "ready", loaded }),
      (error: unknown) => settle({ status: "error", message: error instanceof Error ? error.message : String(error) }),
    );
    return () => {
      cancelled = true;
    };
  }, [platform, generation]);

  useEffect(() => {
    let cancelled = false;
    platform.detectToolchain().then(
      (status) => !cancelled && setToolchain(status),
      () => !cancelled && setToolchain("error"),
    );
    return () => {
      cancelled = true;
    };
  }, [platform]);

  const loaded = state.status === "ready" ? state.loaded : null;
  const onPdfReady = useCallback(
    (pdf: PdfTimings) => {
      live.current.pdf = { status: "ready" };
      if (platform.diagnostics === "off" || !loaded) return;
      void import("../diagnostics/run").then(({ runDiagnostics }) =>
        runDiagnostics(platform, { load: loaded.timings, pdf, source: loaded.source, info: loaded.info, editorRef, pdfRef }),
      );
    },
    [platform, loaded],
  );
  const onPdfError = useCallback((message: string) => {
    live.current.pdf = { status: "error", message };
  }, []);
  const onDocChange = useCallback(() => setEdits((n) => n + 1), []);

  const qaTarget = useCallback(
    () =>
      workspaceQaTarget({
        platform,
        live,
        editor: editorRef,
        pdf: pdfRef,
        activate: (path) => {
          live.current.activePath = path;
          setActivePath(path);
        },
        changed: onDocChange,
        reload: () => {
          live.current = { load: { status: "loading" }, pdf: { status: "loading" }, activePath: null };
          setGeneration((g) => g + 1);
        },
      }),
    [platform, onDocChange],
  );
  useQaBridge(platform, qaTarget);

  const shownPath = loaded && activePath && loaded.documents.has(activePath) ? activePath : null;
  return (
    <div className="app">
      <header className="app-header">
        <h1 className="app-title">{loaded?.info.name ?? "Pendulum"}</h1>
        <ToolchainBadge status={toolchain} />
      </header>
      <main className="workspace">
        {state.status === "loading" && (
          <p className="pane-message" role="status">
            Opening the workspace…
          </p>
        )}
        {state.status === "error" && (
          <p className="pane-message" role="alert">
            The workspace could not be opened: {state.message}
          </p>
        )}
        {loaded && shownPath && (
          <Group
            orientation="horizontal"
            className="panes"
            defaultLayout={layout.defaultLayout}
            onLayoutChanged={layout.onLayoutChanged}
          >
            <Panel id="editor" minSize="20%" defaultSize="50%">
              <EditorPane
                ref={editorRef}
                documents={loaded.documents}
                path={shownPath}
                dirty={loaded.documents.isDirty(shownPath)}
                onDocChange={onDocChange}
              />
            </Panel>
            <Separator className="divider" aria-label="Resize editor and preview" />
            <Panel id="preview" minSize="20%" defaultSize="50%">
              {loaded.pdf.status === "loaded" ? (
                <PdfPane
                  ref={pdfRef}
                  name={loaded.info.pdfFile ?? ""}
                  data={loaded.pdf.data}
                  onReady={onPdfReady}
                  onError={onPdfError}
                />
              ) : (
                <PdfUnavailable name={loaded.info.pdfFile ?? ""} pdf={loaded.pdf} />
              )}
            </Panel>
          </Group>
        )}
      </main>
    </div>
  );
}
