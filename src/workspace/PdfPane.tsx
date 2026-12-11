import { type KeyboardEvent, type Ref, useEffect, useImperativeHandle, useRef, useState } from "react";
import { modLabel } from "./EditorPane";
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

export function PdfPane({
  name,
  data,
  onReady,
  onError,
  ref,
}: {
  name: string;
  data: Uint8Array;
  /** Called once the first page is on screen. */
  onReady?: (timings: PdfTimings) => void;
  /** Called if the document can't be opened or its first page can't be rendered. */
  onError?: (message: string) => void;
  ref?: Ref<PdfHandle>;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<PdfViewer | null>(null);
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
    let unsubscribe = () => {};
    // Destroying the loading task releases the document whether it is still loading or open.
    const loading = loadPdf(data);
    (async () => {
      const started = performance.now();
      const doc = await loading.promise;
      const openMs = performance.now() - started;
      if (cancelled) return;
      const viewer = await PdfViewer.create(scrollRef.current!, doc);
      if (cancelled) return viewer.destroy();
      viewerRef.current = viewer;
      unsubscribe = viewer.onChange(() => setZoom({ scale: viewer.scale, fitWidth: viewer.fitWidth }));
      setZoom({ scale: viewer.scale, fitWidth: viewer.fitWidth });
      setState({ status: "ready", pages: viewer.pageCount });
      const firstPageMs = await viewer.firstRender;
      if (!cancelled) onReadyRef.current?.({ openMs, firstPageMs, pages: viewer.pageCount });
    })().catch((error: unknown) => {
      if (cancelled) return;
      const message = error instanceof Error ? error.message : String(error);
      setState({ status: "error", message });
      onErrorRef.current?.(message);
    });
    return () => {
      cancelled = true;
      unsubscribe();
      viewerRef.current?.destroy();
      viewerRef.current = null;
      void loading.destroy();
    };
  }, [data]);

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

  // Keyboard scrolling and zoom for the focused preview. Handled explicitly because not every web
  // view scrolls a focused overflow element from the keyboard.
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const el = event.currentTarget;
    const mod = event.metaKey || event.ctrlKey;
    const page = el.clientHeight * 0.9;
    const actions: Record<string, () => void> = mod
      ? { "=": () => zoomBy(ZOOM_STEP), "+": () => zoomBy(ZOOM_STEP), "-": () => zoomBy(1 / ZOOM_STEP), "0": fitWidth }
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
          <button type="button" onClick={fitWidth} aria-pressed={zoom.fitWidth} disabled={!pages}>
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
}
