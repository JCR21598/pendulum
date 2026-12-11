import type { EditorState, Text } from "@codemirror/state";

interface OpenDocument {
  /** The text last read from or saved to disk. */
  saved: Text;
  /** The editor's state for this file: text, selection and undo history. */
  state: EditorState;
}

/**
 * The source files open in the editor. Each keeps its own editor state, so switching files keeps
 * selection and undo history, and the text last read or saved, so unsaved changes can be told.
 */
export class Documents {
  readonly #docs = new Map<string, OpenDocument>();

  has(path: string): boolean {
    return this.#docs.has(path);
  }

  /** Open paths, in the order they were opened. */
  paths(): string[] {
    return [...this.#docs.keys()];
  }

  /** Start tracking a file whose state was just created from its text on disk. */
  open(path: string, state: EditorState) {
    if (!this.#docs.has(path)) this.#docs.set(path, { saved: state.doc, state });
  }

  state(path: string): EditorState {
    return this.#get(path).state;
  }

  update(path: string, state: EditorState) {
    this.#get(path).state = state;
  }

  isDirty(path: string): boolean {
    const doc = this.#get(path);
    return !doc.state.doc.eq(doc.saved);
  }

  /** Record that `text` is now what the file holds on disk. */
  markSaved(path: string, text: Text) {
    this.#get(path).saved = text;
  }

  #get(path: string): OpenDocument {
    const doc = this.#docs.get(path);
    if (!doc) throw new Error(`${path} is not open`);
    return doc;
  }
}
