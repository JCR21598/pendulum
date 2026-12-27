import { type KeyboardEvent, memo, type Ref, useEffect, useImperativeHandle, useRef, useState } from "react";
import { hasMod, isMac, modLabel } from "./keys";
import { loadPdf, PdfViewer } from "./pdf/viewer";

export interface PdfHandle {
  focus(): void;
  hasFocus(): boolean;
  viewer(): PdfViewer | null;
}

export interface PdfTimings {
  openMs: number;
  firstPageMs: number;
  pages: number;
}

const ZOOM_STEP = 1.2;
const LINE_PX = 48;

type State = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; pages: number };

/** The PDF preview. Memoized: rendering the workspace around it (tabs, messages) leaves it alone. */
export const PdfPane = memo(function PdfPane({
  name,
  note,
  data,
  onReady,
  onError,
  ref,
}: {
  name: string;
  /** Shown next to the name: where the PDF is from, say. */
  note?: string;
  /** The document. Newer data is taken for a new version of the same one, and opens at the same place. */
  data: Uint8Array;
  /** Called once the first page is on screen. */
  onReady?: (timings: PdfTimings) => void;
  /** Called if the document can't be opened or its first page can't be rendered. */
  onError?: (message: string) => void;
  ref?: Ref<PdfHandle>;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<PdfViewer | null>(null);
  /** Releases the document on screen. It stays there until the next one can take its place. */
  const closeRef = useRef<() => void>(() => {});
  const onReadyRef = useRef(onReady);
  const onErrorRef = useRef(onError);
  const [state, setState] = useState<State>({ status: "loading" });
  const [zoom, setZoom] = useState({ scale: 1, fitWidth: true });

  useEffect(() => {
    onReadyRef.current = onReady;
    onErrorRef.current = onError;
  }, [onReady, onError]);

  useEffect(() => {
    let cancelled = false;
    // Destroying the loading task releases the document whether it is still loading or open.
    const loading = loadPdf(data);
    let shown = false;
    (async () => {
      const started = performance.now();
      const doc = await loading.promise;
      const openMs = performance.now() - started;
      if (cancelled) return;
      const viewer = await PdfViewer.create(scrollRef.current!, doc, { previous: () => viewerRef.current, wanted: () => !cancelled });
      if (!viewer) return;
      closeRef.current();
      shown = true;
      viewerRef.current = viewer;
      closeRef.current = () => {
        viewer.destroy();
        void loading.destroy();
      };
      viewer.onChange(() => setZoom({ scale: viewer.scale, fitWidth: viewer.fitWidth }));
      setZoom({ scale: viewer.scale, fitWidth: viewer.fitWidth });
      setState({ status: "ready", pages: viewer.pageCount });
      const firstPageMs = await viewer.firstRender;
      if (!cancelled) onReadyRef.current?.({ openMs, firstPageMs, pages: viewer.pageCount });
    })().catch((error: unknown) => {
      if (cancelled) return;
      const message = error instanceof Error ? error.message : String(error);
      if (!shown) {
        closeRef.current(); // the document from before is out of date
        closeRef.current = () => {};
        viewerRef.current = null;
      }
      setState({ status: "error", message });
      onErrorRef.current?.(message);
    });
    return () => {
      cancelled = true;
      if (!shown) void loading.destroy();
    };
  }, [data]);

  useEffect(
    () => () => {
      closeRef.current();
      closeRef.current = () => {};
      viewerRef.current = null;
    },
    [],
  );

  useImperativeHandle(
    ref,
    () => ({
      focus: () => scrollRef.current?.focus(),
      hasFocus: () => !!scrollRef.current && scrollRef.current.contains(document.activeElement),
      viewer: () => viewerRef.current,
    }),
    [],
  );

  const zoomBy = (factor: number) => viewerRef.current?.zoomBy(factor);
  const fitWidth = () => viewerRef.current?.fitToWidth();

  // Keyboard scrolling and zoom for the focused preview: Mod+= and Mod+- zoom, Mod+9 fits the width.
  // (Mod+0 is the workspace's, which moves to Files from everywhere.) Scrolling is handled explicitly
  // because not every web view scrolls a focused overflow element from the keyboard.
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented) return; // a workspace shortcut
    const el = event.currentTarget;
    const mod = hasMod(event);
    if (!mod && (event.metaKey || event.ctrlKey)) return;
    const page = el.clientHeight * 0.9;
    const actions: Record<string, () => void> = mod
      ? { "=": () => zoomBy(ZOOM_STEP), "+": () => zoomBy(ZOOM_STEP), "-": () => zoomBy(1 / ZOOM_STEP), "9": fitWidth }
      : {
          ArrowDown: () => el.scrollBy({ top: LINE_PX }),
          ArrowUp: () => el.scrollBy({ top: -LINE_PX }),
          PageDown: () => el.scrollBy({ top: page }),
          PageUp: () => el.scrollBy({ top: -page }),
          " ": () => el.scrollBy({ top: event.shiftKey ? -page : page }),
          Home: () => el.scrollTo({ top: 0 }),
          End: () => el.scrollTo({ top: el.scrollHeight }),
        };
    const action = actions[event.key];
    if (action) {
      event.preventDefault();
      action();
    }
  };

  const pages = state.status === "ready" ? state.pages : null;
  return (
    <section className="pane" aria-labelledby="preview-title">
      <header className="pane-header">
        <h2 id="preview-title" className="pane-title">
          {name}
        </h2>
        {note && <span className="pane-note">{note}</span>}
        <div className="toolbar" role="toolbar" aria-label="PDF zoom">
          <button type="button" onClick={() => zoomBy(1 / ZOOM_STEP)} aria-label="Zoom out" disabled={!pages}>
            −
          </button>
          <output className="zoom-level" aria-live="polite">
            {Math.round(zoom.scale * 100)}%
          </output>
          <button type="button" onClick={() => zoomBy(ZOOM_STEP)} aria-label="Zoom in" disabled={!pages}>
            +
          </button>
          <button
            type="button"
            title={`Fit width (${modLabel}${isMac ? "" : "+"}9)`}
            onClick={fitWidth}
            aria-pressed={zoom.fitWidth}
            disabled={!pages}
          >
            Fit width
          </button>
        </div>
        <span className="pane-hint" aria-hidden="true">
          <kbd>{modLabel}</kbd>
          <kbd>2</kbd>
        </span>
      </header>
      {state.status === "error" && (
        <p className="pane-message" role="alert">
          The PDF could not be displayed: {state.message}
        </p>
      )}
      <div
        ref={scrollRef}
        className="pdf-scroll"
        tabIndex={0}
        role="region"
        aria-label={pages ? `PDF preview, ${pages} pages` : "PDF preview, loading"}
        aria-busy={state.status === "loading"}
        onKeyDown={onKeyDown}
      />
    </section>
  );
});
