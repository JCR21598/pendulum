import { StreamLanguage } from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { basicSetup } from "codemirror";
import { type Ref, useEffect, useImperativeHandle, useRef } from "react";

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

/**
 * CodeMirror 6 with LaTeX highlighting. Tab is left to the browser (no indentWithTab), so keyboard
 * users can always move focus out of the editor.
 */
export function EditorPane({ path, text, ref }: { path: string; text: string; ref?: Ref<EditorHandle> }) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);

  useEffect(() => {
    const view = new EditorView({
      parent: hostRef.current!,
      state: EditorState.create({
        doc: text,
        extensions: [
          basicSetup,
          StreamLanguage.define(stex),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({ "aria-label": `Source: ${path}` }),
          theme,
        ],
      }),
    });
    viewRef.current = view;
    return () => {
      view.destroy();
      viewRef.current = null;
    };
  }, [path, text]);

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
      <header className="pane-header">
        <h2 id="editor-title" className="pane-title">
          {path}
        </h2>
        <span className="pane-hint" aria-hidden="true">
          <kbd>{modLabel}</kbd>
          <kbd>1</kbd>
        </span>
      </header>
      <div className="editor-host" ref={hostRef} />
    </section>
  );
}

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.userAgent);
export const modLabel = isMac ? "⌘" : "Ctrl";
