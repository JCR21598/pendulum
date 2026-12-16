import { StreamLanguage } from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { Compartment, EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { basicSetup } from "codemirror";
import { type ReactNode, type Ref, useEffect, useImperativeHandle, useLayoutEffect, useRef } from "react";
import type { Documents } from "./documents";

export interface EditorHandle {
  focus(): void;
  hasFocus(): boolean;
  view(): EditorView | null;
}

const theme = EditorView.theme({
  "&": { height: "100%", fontSize: "14px", backgroundColor: "var(--surface)", color: "var(--text)" },
  ".cm-scroller": { fontFamily: "var(--font-mono)", lineHeight: "1.55" },
  ".cm-gutters": { backgroundColor: "var(--surface-2)", color: "var(--text-muted)", borderRight: "1px solid var(--border)" },
  ".cm-activeLine": { backgroundColor: "var(--active-line)" },
  ".cm-activeLineGutter": { backgroundColor: "var(--active-line)" },
  "&.cm-focused": { outline: "none" },
  ".cm-cursor": { borderLeftColor: "var(--text)" },
});

/** The tab panel holding the editor; the selected tab controls it. */
export const EDITOR_PANEL_ID = "editor-panel";

/** The editor's accessible name, which names the file and changes when the file is renamed. */
const label = new Compartment();
const labelFor = (path: string) => EditorView.contentAttributes.of({ "aria-label": `Source: ${path}` });

/** A fresh editor state for a file just read from disk. */
export function createEditorState(path: string, text: string): EditorState {
  return EditorState.create({
    doc: text,
    extensions: [basicSetup, StreamLanguage.define(stex), EditorView.lineWrapping, label.of(labelFor(path)), theme],
  });
}

/** The same editor state (text, selection, undo history) for a file now at `path`. */
export function relabelEditorState(state: EditorState, path: string): EditorState {
  return state.update({ effects: label.reconfigure(labelFor(path)) }).state;
}

/**
 * CodeMirror 6 with LaTeX highlighting, showing the open file `path` from `documents`. Tab is left
 * to the browser (no indentWithTab), so keyboard users can always move focus out of the editor.
 * `basicSetup` brings undo/redo, find/replace (Mod+F) and go to line (Mod+Alt+G).
 */
export function EditorPane({
  documents,
  path,
  dirty,
  tabs,
  tabId,
  actions,
  readOnly = false,
  onDocChange,
  ref,
}: {
  documents: Documents;
  path: string;
  dirty: boolean;
  /** The open files' tabs, shown above the editor. */
  tabs?: ReactNode;
  /** The id of the tab that shows `path`, which labels the editor's tab panel. */
  tabId?: string;
  /** Buttons for the file, such as Save, shown in the header. */
  actions?: ReactNode;
  /** Drop edits, e.g. while another project is opening and these files are about to close. */
  readOnly?: boolean;
  /** Called after an edit changes the text of `path`. */
  onDocChange?: (path: string) => void;
  ref?: Ref<EditorHandle>;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const pathRef = useRef(path);
  const onDocChangeRef = useRef(onDocChange);
  const readOnlyRef = useRef(readOnly);

  useEffect(() => {
    onDocChangeRef.current = onDocChange;
    readOnlyRef.current = readOnly;
  }, [onDocChange, readOnly]);

  // One view for the pane's lifetime; switching files swaps its state.
  useEffect(() => {
    const view = new EditorView({
      parent: hostRef.current!,
      state: documents.state(pathRef.current),
      dispatchTransactions(transactions, view) {
        const locked = readOnlyRef.current || documents.isLocked(pathRef.current);
        if (locked && transactions.some((tr) => tr.docChanged)) return;
        view.update(transactions);
        documents.update(pathRef.current, view.state);
        if (transactions.some((tr) => tr.docChanged)) onDocChangeRef.current?.(pathRef.current);
      },
    });
    viewRef.current = view;
    return () => {
      view.destroy();
      viewRef.current = null;
    };
  }, [documents]);

  // A layout effect, so a file shown with flushSync (QA edits) is in the view when it returns. It
  // runs on every render: a file reloaded from disk gets a new state without the path changing.
  useLayoutEffect(() => {
    pathRef.current = path;
    const view = viewRef.current;
    const state = documents.state(path);
    if (view && view.state !== state) view.setState(state);
  });

  useImperativeHandle(
    ref,
    () => ({
      focus: () => viewRef.current?.focus(),
      hasFocus: () => viewRef.current?.hasFocus ?? false,
      view: () => viewRef.current,
    }),
    [],
  );

  return (
    <section className="pane" aria-labelledby="editor-title">
      {tabs}
      <header className="pane-header">
        <h2 id="editor-title" className="pane-title">
          {path}
          {dirty && (
            <span className="unsaved">
              <span aria-hidden="true"> ●</span>
              <span className="visually-hidden">, unsaved changes</span>
            </span>
          )}
        </h2>
        {actions && <div className="pane-actions">{actions}</div>}
        <span className="pane-hint" aria-hidden="true">
          <kbd>{modLabel}</kbd>
          <kbd>1</kbd>
        </span>
      </header>
      <div
        className="editor-host"
        ref={hostRef}
        id={tabId ? EDITOR_PANEL_ID : undefined}
        role={tabId ? "tabpanel" : undefined}
        aria-labelledby={tabId}
      />
    </section>
  );
}

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.userAgent);
export const modLabel = isMac ? "⌘" : "Ctrl";
