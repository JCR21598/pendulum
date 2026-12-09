import { type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import { type Platform, type TextFile, type ToolchainStatus, usePlatform, type WorkspaceInfo } from "../platform";
import { EditorPane, type EditorHandle, isMac } from "./EditorPane";
import { PdfPane, type PdfHandle, type PdfTimings } from "./PdfPane";

export interface LoadTimings {
  workspaceMs: number;
  sourceMs: number;
  pdfMs: number;
}

interface Loaded {
  info: WorkspaceInfo;
  source: TextFile;
  pdf: Uint8Array;
  timings: LoadTimings;
}

type LoadState = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; loaded: Loaded };

async function timed<T>(work: Promise<T>): Promise<[T, number]> {
  const started = performance.now();
  const value = await work;
  return [value, performance.now() - started];
}

async function loadWorkspace(platform: Platform): Promise<Loaded> {
  const [info, workspaceMs] = await timed(platform.openWorkspace());
  const [[source, sourceMs], [pdf, pdfMs]] = await Promise.all([
    timed(platform.readText(info.mainFile)),
    timed(platform.readPdf(info.pdfFile)),
  ]);
  return { info, source, pdf, timings: { workspaceMs, sourceMs, pdfMs } };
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

function ToolchainBadge({ status }: { status: ToolchainStatus | "error" | null }) {
  if (status === null) return <span className="badge">Checking for LaTeX…</span>;
  if (status === "error") return <span className="badge badge-warn">LaTeX check failed</span>;
  const { found, version } = status.latexmk;
  if (!found) return <span className="badge badge-warn">latexmk not found</span>;
  return <span className="badge badge-ok">latexmk {version ?? "(version unknown)"}</span>;
}

export function Workspace() {
  const platform = usePlatform();
  const [state, setState] = useState<LoadState>({ status: "loading" });
  const [toolchain, setToolchain] = useState<ToolchainStatus | "error" | null>(null);
  const editorRef = useRef<EditorHandle>(null);
  const pdfRef = useRef<PdfHandle>(null);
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
    loadWorkspace(platform).then(
      (loaded) => !cancelled && setState({ status: "ready", loaded }),
      (error: unknown) =>
        !cancelled && setState({ status: "error", message: error instanceof Error ? error.message : String(error) }),
    );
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
      if (platform.diagnostics === "off" || !loaded) return;
      void import("../diagnostics/run").then(({ runDiagnostics }) =>
        runDiagnostics(platform, { load: loaded.timings, pdf, source: loaded.source, info: loaded.info, editorRef, pdfRef }),
      );
    },
    [platform, loaded],
  );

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
        {loaded && (
          <Group
            orientation="horizontal"
            className="panes"
            defaultLayout={layout.defaultLayout}
            onLayoutChanged={layout.onLayoutChanged}
          >
            <Panel id="editor" minSize="20%" defaultSize="50%">
              <EditorPane ref={editorRef} path={loaded.source.path} text={loaded.source.text} />
            </Panel>
            <Separator className="divider" aria-label="Resize editor and preview" />
            <Panel id="preview" minSize="20%" defaultSize="50%">
              <PdfPane ref={pdfRef} name={loaded.info.pdfFile} data={loaded.pdf} onReady={onPdfReady} />
            </Panel>
          </Group>
        )}
      </main>
    </div>
  );
}
