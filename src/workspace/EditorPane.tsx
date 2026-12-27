import { StreamLanguage } from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { Compartment, EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { basicSetup } from "codemirror";
import { type ReactNode, type Ref, useEffect, useImperativeHandle, useLayoutEffect, useRef } from "react";
import type { Documents } from "./documents";
import { modLabel } from "./keys";

export interface EditorHandle {
  focus(): void;
  /** Focus the editor with the cursor in the middle of what is shown. */
  focusCursor(): void;
  /** Focus the editor with the cursor at the start of a line, counted from 1, or of the last one if there are fewer. */
  goToLine(line: number): void;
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
  ref?: Ref<EditorHandle>;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const pathRef = useRef(path);
  const readOnlyRef = useRef(readOnly);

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
      },
    });
    viewRef.current = view;
    return () => {
      view.destroy();
      viewRef.current = null;
    };
  }, [documents]);

  // After the view is there.
  useEffect(() => {
    readOnlyRef.current = readOnly;
    viewRef.current?.contentDOM.setAttribute("aria-readonly", String(readOnly));
  }, [readOnly, documents]);

  // A layout effect, so a file shown with flushSync (QA edits) is in the view when it returns. It
  // runs on every render: a file reloaded from disk gets a new state without the path changing.
  useLayoutEffect(() => {
    pathRef.current = path;
    const view = viewRef.current;
    const state = documents.state(path);
    if (!view || view.state === state) return;
    // A change to the text on screen leaves the rest where it is; another state starts at its top.
    const step = documents.step(path);
    if (step?.startState === view.state && step.state === state) view.update([step]);
    else view.setState(state);
  });

  useImperativeHandle(
    ref,
    () => ({
      focus: () => viewRef.current?.focus(),
      focusCursor: () => {
        const view = viewRef.current;
        view?.dispatch({ effects: EditorView.scrollIntoView(view.state.selection.main.head, { y: "center" }) });
        view?.focus();
      },
      goToLine: (line) => {
        const view = viewRef.current;
        if (!view) return;
        const { from } = view.state.doc.line(Math.min(Math.max(line, 1), view.state.doc.lines));
        view.dispatch({ selection: { anchor: from }, effects: EditorView.scrollIntoView(from, { y: "center" }) });
        view.focus();
      },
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
