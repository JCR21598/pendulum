import type { EditorState, Text } from "@codemirror/state";
import { isWithin, rebase } from "./tree/paths";

interface OpenDocument {
  /** The text last read from or saved to disk. */
  saved: Text;
  /** The editor's state for this file: text, selection and undo history. */
  state: EditorState;
  /** The last save queued for this file; the next one starts after it settles. */
  saving: Promise<unknown>;
  /** How many changes to the file outside the editor are under way; see `lock`. */
  locks: number;
}

/** Writes `text` to the file at `path`, rejecting if it couldn't be written. */
export type WriteText = (path: string, text: string) => Promise<void>;

/** Runs `work` when its turn among other users of the same file comes. */
export type TakeTurn = <T>(work: () => Promise<T>) => Promise<T>;

/**
 * The source files open in the editor, in the order they were opened (the editor's tabs). Each
 * keeps its own editor state, so switching files keeps selection and undo history, and the text
 * last read or saved, so unsaved changes can be told.
 */
export class Documents {
  #docs = new Map<string, OpenDocument>();

  has(path: string): boolean {
    return this.#docs.has(path);
  }

  /** Open paths, in the order they were opened. */
  paths(): string[] {
    return [...this.#docs.keys()];
  }

  /** Start tracking a file whose state was just created from its text on disk. */
  open(path: string, state: EditorState) {
    if (!this.#docs.has(path)) this.#docs.set(path, { saved: state.doc, state, saving: Promise.resolve(), locks: 0 });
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

  /**
   * Save `path` through `write`. Saves of one file run one at a time, in order. Each writes the
   * text as it is when its turn comes, to wherever the file is then (it may have been renamed),
   * and only once the write succeeds is that text recorded as saved: edits made meanwhile stay
   * unsaved, and a failed write leaves the buffer and its unsaved state as they were.
   *
   * A file that more than the editor writes takes its turn through `takeTurn`, which covers both the
   * write and recording it as saved.
   *
   * Resolves `true` once written, `false` if the file was closed before its turn; rejects with the
   * write's error.
   */
  save(path: string, write: WriteText, takeTurn: TakeTurn = (work) => work()): Promise<boolean> {
    const doc = this.#get(path);
    const run = async () => {
      const at = this.#pathOf(doc);
      if (at === null) return false;
      const text = doc.state.doc;
      await write(at, text.toString());
      doc.saved = text;
      return true;
    };
    const start = () => takeTurn(run);
    const turn = doc.saving.then(start, start);
    doc.saving = turn.catch(() => {});
    return turn;
  }

  /**
   * Keep the editor from changing `path` while something else writes it. Returns the unlock
   * function, which works wherever the file is by then.
   */
  lock(path: string): () => void {
    const doc = this.#get(path);
    doc.locks++;
    return () => void doc.locks--;
  }

  isLocked(path: string): boolean {
    return (this.#docs.get(path)?.locks ?? 0) > 0;
  }

  /**
   * Take in the text now on disk for a file something other than the editor may have written. It
   * becomes the saved text, as one undoable change that keeps the cursor near its place. Returns
   * `false`, changing nothing, when the text differs but the file has unsaved changes.
   */
  reload(path: string, text: string): boolean {
    const doc = this.#get(path);
    const insert = doc.state.toText(text);
    if (insert.eq(doc.saved)) return true;
    if (this.isDirty(path)) return false;
    const anchor = Math.min(doc.state.selection.main.head, insert.length);
    doc.state = doc.state.update({
      changes: { from: 0, to: doc.state.doc.length, insert },
      selection: { anchor },
    }).state;
    doc.saved = doc.state.doc;
    return true;
  }

  /** Open paths that are `path` itself or inside it, when `path` is a folder. */
  pathsWithin(path: string): string[] {
    return this.paths().filter((p) => isWithin(p, path));
  }

  /**
   * Follow a rename or move: every open file at or under `from` moves to the same place under
   * `to`, keeping its place among the tabs, its text, unsaved changes and undo history. `relabel`
   * updates each editor state for its new path. Returns the `[old, new]` paths that moved.
   */
  rename(from: string, to: string, relabel: (state: EditorState, path: string) => EditorState): Array<[string, string]> {
    const moved: Array<[string, string]> = [];
    const next = new Map<string, OpenDocument>();
    for (const [path, doc] of this.#docs) {
      if (!isWithin(path, from)) {
        next.set(path, doc);
        continue;
      }
      const target = rebase(path, from, to);
      doc.state = relabel(doc.state, target);
      next.set(target, doc);
      moved.push([path, target]);
    }
    this.#docs = next;
    return moved;
  }

  /** Stop tracking `path` and any open files inside it. Returns the paths closed. */
  close(path: string): string[] {
    const closed = this.pathsWithin(path);
    for (const p of closed) this.#docs.delete(p);
    return closed;
  }

  #pathOf(doc: OpenDocument): string | null {
    for (const [path, d] of this.#docs) if (d === doc) return path;
    return null;
  }

  #get(path: string): OpenDocument {
    const doc = this.#docs.get(path);
    if (!doc) throw new Error(`${path} is not open`);
    return doc;
  }
}
