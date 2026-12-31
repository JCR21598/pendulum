import { type KeyboardEvent, memo, type MouseEvent, type Ref, useEffect, useImperativeHandle, useRef, useState } from "react";
import { hasMod, isMac, modLabel } from "./keys";
import { loadPdf, type PageProblem, type PdfPoint, PdfViewer } from "./pdf/viewer";

export interface PdfHandle {
  focus(): void;
  hasFocus(): boolean;
  /** The version on screen, and the build that made it, which can be an earlier one than was asked for last. */
  shown(): ShownPdf | null;
}

export interface ShownPdf {
  viewer: PdfViewer;
  build: number | null;
  /** Which document it is a version of. */
  document: string;
}

export interface PdfTimings {
  openMs: number;
  firstPageMs: number;
  pages: number;
}

const ZOOM_STEP = 1.2;
const LINE_PX = 48;

/** What the toolbar shows of the document on screen. */
interface View {
  page: number;
  pages: number;
  scale: number;
  fitWidth: boolean;
  /** The first page in view that is empty, and why. */
  problem: PageProblem | null;
}

const viewOf = (viewer: PdfViewer): View => ({
  page: viewer.currentPage,
  pages: viewer.pageCount,
  scale: viewer.scale,
  fitWidth: viewer.fitWidth,
  problem: viewer.problem,
});

const sameView = (a: View | null, b: View) => JSON.stringify(a) === JSON.stringify(b);

/** "3 of 12", where the number can be typed. Enter goes there. */
function PageInput({ page, pages, onGo }: { page: number; pages: number; onGo: (page: number) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <form
      className="page-input"
      onSubmit={(event) => {
        event.preventDefault();
        const wanted = Number.parseInt(draft ?? "", 10);
        if (Number.isFinite(wanted)) onGo(Math.min(pages, Math.max(1, wanted)));
        setDraft(null);
      }}
    >
      <input
        type="text"
        inputMode="numeric"
        aria-label={`Page, of ${pages}`}
        value={draft ?? String(page)}
        size={String(pages).length}
        onFocus={(event) => event.currentTarget.select()}
        onChange={(event) => setDraft(event.currentTarget.value.replace(/\D/g, ""))}
        onBlur={() => setDraft(null)}
        onKeyDown={(event) => {
          if (event.key === "Escape") setDraft(null);
        }}
      />
      <span aria-hidden="true">of {pages}</span>
    </form>
  );
}

/**
 * The PDF preview, of one document: give it a `key` with `document`, or a version that can't be shown would
 * leave another document on screen. Memoized: rendering the workspace around it (tabs, messages) leaves it alone.
 */
export const PdfPane = memo(function PdfPane({
  document: shownDocument,
  name,
  note,
  data,
  build,
  problem = null,
  onReady,
  onError,
  onPick,
  ref,
}: {
  /** Names the document this shows versions of. */
  document: string;
  name: string;
  /** Shown next to the name: where the PDF is from, say. */
  note?: string;
  /** The document. Newer data is taken for a new version of the same one, and opens at the same place. */
  data: Uint8Array;
  /** The number of the build that made it, if one did. */
  build: number | null;
  /** Why there is no newer version to show, if there should be. */
  problem?: string | null;
  /** Called once the pages in view are on screen. */
  onReady?: (data: Uint8Array, timings: PdfTimings) => void;
  /** Called if the document can't be opened, or a page in view can't be drawn. What was on screen stays. */
  onError?: (data: Uint8Array, message: string) => void;
  /** The user asks for the source of what is at this point. */
  onPick?: (point: PdfPoint) => void;
  ref?: Ref<PdfHandle>;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  /** The document on screen. It stays there until the next one can take its place. */
  const shownRef = useRef<(ShownPdf & { close(): void }) | null>(null);
  const callbacks = useRef({ onReady, onError });
  /** The data that is on screen, or can't be. */
  const [settled, setSettled] = useState<Uint8Array | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [view, setView] = useState<View | null>(null);

  useEffect(() => {
    callbacks.current = { onReady, onError };
  }, [onReady, onError]);

  useEffect(() => {
    let cancelled = false;
    // Destroying the loading task releases the document whether it is still loading or open.
    const task = loadPdf(data);
    let shown = false;
    const open = async () => {
      const started = performance.now();
      const doc = await task.promise;
      const openMs = performance.now() - started;
      if (cancelled) return;
      const viewer = await PdfViewer.create(scrollRef.current!, doc, { previous: () => shownRef.current?.viewer ?? null, wanted: () => !cancelled });
      if (!viewer) return;
      shownRef.current?.close();
      shown = true;
      shownRef.current = {
        viewer,
        build,
        document: shownDocument,
        close: () => {
          viewer.destroy();
          void task.destroy();
        },
      };
      const look = () => setView((before) => (sameView(before, viewOf(viewer)) ? before : viewOf(viewer)));
      viewer.onChange(look);
      look();
      setFailure(null);
      await viewer.drawn();
      if (cancelled) return;
      setSettled(data);
      if (viewer.problem !== null) callbacks.current.onError?.(data, `Page ${viewer.problem.page}: ${viewer.problem.message}`);
      else callbacks.current.onReady?.(data, { openMs, firstPageMs: viewer.firstPageMs, pages: viewer.pageCount });
    };
    open().catch((error: unknown) => {
      if (cancelled) return;
      if (!shown) void task.destroy();
      const message = error instanceof Error ? error.message : String(error);
      setSettled(data);
      setFailure(message);
      callbacks.current.onError?.(data, message);
    });
    return () => {
      cancelled = true;
      if (!shown) void task.destroy();
    };
  }, [data, build, shownDocument]);

  useEffect(
    () => () => {
      shownRef.current?.close();
      shownRef.current = null;
    },
    [],
  );

  useImperativeHandle(
    ref,
    () => ({
      focus: () => scrollRef.current?.focus(),
      hasFocus: () => !!scrollRef.current && scrollRef.current.contains(document.activeElement),
      shown: () => shownRef.current,
    }),
    [],
  );

  const viewer = () => shownRef.current?.viewer;
  const zoomBy = (factor: number) => viewer()?.zoomBy(factor);
  const fitWidth = () => viewer()?.fitToWidth();
  const goTo = (page: number) => viewer()?.scrollToPage(page);
  const turn = (by: 1 | -1) => goTo((viewer()?.currentPage ?? 0) + by);

  // Keyboard scrolling and zoom for the focused preview: Mod+= and Mod+- zoom, Mod+9 fits the width.
  // (Mod+0 is the workspace's, which moves to Files from everywhere.) Scrolling is handled explicitly
  // because not every web view scrolls a focused overflow element from the keyboard.
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented) return; // a workspace shortcut
    const el = event.currentTarget;
    const mod = hasMod(event);
    if (!mod && (event.metaKey || event.ctrlKey)) return;
    const page = el.clientHeight * 0.9;
    /** Another page or, when zoomed in, further to the side of this one. */
    const sideways = (by: 1 | -1) => (el.scrollWidth > el.clientWidth + 1 ? el.scrollBy({ left: by * LINE_PX }) : turn(by));
    const actions: Record<string, () => void> = mod
      ? { "=": () => zoomBy(ZOOM_STEP), "+": () => zoomBy(ZOOM_STEP), "-": () => zoomBy(1 / ZOOM_STEP), "9": fitWidth }
      : {
          ArrowDown: () => el.scrollBy({ top: LINE_PX }),
          ArrowUp: () => el.scrollBy({ top: -LINE_PX }),
          ArrowRight: () => sideways(1),
          ArrowLeft: () => sideways(-1),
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

  const pick = (event: MouseEvent) => {
    const point = viewer()?.pointAt(event.clientX, event.clientY);
    if (point) onPick?.(point);
  };

  const pages = view?.pages ?? null;
  const why = failure ?? problem;
  return (
    <section className="pane" aria-labelledby="preview-title">
      <header className="pane-header pdf-header">
        <h2 id="preview-title" className="pane-title">
          {name}
        </h2>
        {note && <span className="pane-note">{note}</span>}
        <div className="toolbar" role="toolbar" aria-label="PDF pages">
          <button type="button" onClick={() => turn(-1)} aria-label="Previous page" disabled={!view || view.page <= 1}>
            ‹
          </button>
          {view && <PageInput page={view.page} pages={view.pages} onGo={goTo} />}
          <button type="button" onClick={() => turn(1)} aria-label="Next page" disabled={!view || view.page >= view.pages}>
            ›
          </button>
        </div>
        <div className="toolbar" role="toolbar" aria-label="PDF zoom">
          <button type="button" onClick={() => zoomBy(1 / ZOOM_STEP)} aria-label="Zoom out" disabled={!pages}>
            −
          </button>
          <output className="zoom-level" aria-live="polite">
            {Math.round((view?.scale ?? 1) * 100)}%
          </output>
          <button type="button" onClick={() => zoomBy(ZOOM_STEP)} aria-label="Zoom in" disabled={!pages}>
            +
          </button>
          <button
            type="button"
            title={`Fit width (${modLabel}${isMac ? "" : "+"}9)`}
            onClick={fitWidth}
            aria-pressed={view?.fitWidth ?? true}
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
      {(why !== null || (view?.problem ?? null) !== null) && (
        <p className={pages ? "pdf-problem" : "pane-message"} role="alert">
          {why === null
            ? `Page ${view!.problem!.page} could not be drawn: ${view!.problem!.message}`
            : pages
              ? `The new PDF could not be displayed, so this is still the one before it: ${why}`
              : `The PDF could not be displayed: ${why}`}
        </p>
      )}
      <div
        ref={scrollRef}
        className="pdf-scroll"
        tabIndex={0}
        role="region"
        aria-label={pages ? `PDF preview, ${pages} pages` : "PDF preview, loading"}
        aria-busy={settled !== data}
        onKeyDown={onKeyDown}
        onDoubleClick={pick}
        onClick={(event) => {
          if (hasMod(event)) pick(event);
        }}
      />
    </section>
  );
});
