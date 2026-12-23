import { EditorSelection, type EditorState, type Text, type Transaction } from "@codemirror/state";
import { fileProblem } from "../platform/errors";
import { changesBetween, placeAfter } from "./compare";
import { isWithin, rebase } from "./tree/paths";

/** Why an open file can't be saved: something else `changed` it on disk, or it is `missing`. */
export type Conflict = "changed" | "missing";

interface OpenDocument {
  /** Names this document for as long as it is open, whatever its path. */
  readonly id: string;
  /** The text last read from or saved to disk. */
  saved: Text;
  /** Names the contents then on disk; a save only replaces those. */
  version: string;
  /** The editor's state for this file: text, selection and undo history. */
  state: EditorState;
  /** What `state` came from, when that was a change made outside the editor. */
  step: Transaction | null;
  /** The last save queued for this file; the next one starts after it settles. */
  saving: Promise<unknown>;
  /** How many changes to the file outside the editor are under way; see `lock`. */
  locks: number;
  /** Whether `state` differs from `saved`. */
  dirty: boolean;
  /**
   * Set when something else is on disk that the editor doesn't show, until it is as before, a save
   * works or the user chooses.
   */
  conflict: Conflict | null;
}

/** An open file as something that keeps its unsaved text sees it. */
export type DocumentView = Readonly<Pick<OpenDocument, "version" | "dirty" | "conflict">> & {
  readonly path: string;
  readonly text: Text;
};

/** What the UI around the editor shows of the open files. */
export interface OpenFiles {
  /** Open paths, in the order they were opened. */
  readonly paths: readonly string[];
  /** Those with unsaved changes. */
  readonly dirty: ReadonlySet<string>;
  /** Those that can't be saved until the user chooses what to keep. */
  readonly conflicts: ReadonlyMap<string, Conflict>;
}

export const NO_OPEN_FILES: OpenFiles = { paths: [], dirty: new Set(), conflicts: new Map() };

/**
 * Replaces the file at `path`, if it still is `version`, with `text`. Resolves the version then on
 * disk; rejects if it couldn't be written.
 */
export type WriteText = (path: string, text: string, version: string) => Promise<string>;

/** What is on disk for a file: its text, or why there is none to show. */
export type OnDisk = { text: string; version: string } | Conflict;

/** What a failed write says about the file on disk, if anything. */
function conflictIn(error: unknown): Conflict | null {
  const problem = fileProblem(error);
  return problem === "changed" || problem === "missing" ? problem : null;
}

/** 32 hex digits, as the core wants recovery ids. (`randomUUID` needs a secure context.) */
const newId = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");

/** Runs `work` when its turn among other users of the same file comes. */
export type TakeTurn = <T>(work: () => Promise<T>) => Promise<T>;

/**
 * The source files open in the editor, in the order they were opened (the editor's tabs). Each
 * keeps its own editor state, so switching files keeps selection and undo history, and the text
 * last read or saved, so unsaved changes can be told.
 *
 * Paths are canonical (as `readText` replies), so a file has one document whatever it is opened as.
 *
 * It is also a store for `useSyncExternalStore`. Listeners hear when a file opens, closes, moves,
 * becomes unsaved or saved, or gets a new state from outside the editor. Typing and moving the cursor
 * otherwise notify nobody: the editor already shows them. What keeps unsaved text safe does need to
 * hear about every edit, and uses `watch`.
 */
export class Documents {
  #docs = new Map<string, OpenDocument>();
  #files = NO_OPEN_FILES;
  #listeners = new Set<() => void>();
  #watchers = new Set<(id: string) => void>();
  /** Saves that have not settled, those of files closed since included. */
  #saves = new Set<Promise<unknown>>();

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  };

  /** Call `watcher` with a document's id after its text, path, saved version or conflict changes, or it closes. */
  watch(watcher: (id: string) => void): () => void {
    this.#watchers.add(watcher);
    return () => void this.#watchers.delete(watcher);
  }

  /** The open document `id`, or `null` once it is closed. */
  find(id: string): DocumentView | null {
    for (const [path, doc] of this.#docs) if (doc.id === id) return { ...doc, path, text: doc.state.doc };
    return null;
  }

  id(path: string): string {
    return this.#get(path).id;
  }

  ids(): string[] {
    return [...this.#docs.values()].map((doc) => doc.id);
  }

  /** The open files now: the same object until listeners are notified. */
  readonly files = (): OpenFiles => this.#files;

  has(path: string): boolean {
    return this.#docs.has(path);
  }

  /** Open paths, in the order they were opened. */
  paths(): string[] {
    return [...this.#docs.keys()];
  }

  /** Start tracking a file whose state was just created from its text on disk, which is `version`. */
  open(path: string, state: EditorState, version: string) {
    if (this.#docs.has(path)) return;
    const saving = Promise.resolve();
    this.#docs.set(path, { id: newId(), saved: state.doc, version, state, step: null, saving, locks: 0, dirty: false, conflict: null });
    this.#changed();
  }

  state(path: string): EditorState {
    return this.#get(path).state;
  }

  /** Take in the state the editor now shows for `path`. */
  update(path: string, state: EditorState) {
    const doc = this.#get(path);
    const edited = doc.state.doc !== state.doc;
    doc.state = state;
    doc.step = null;
    if (!edited) return;
    if (this.#compare(doc)) this.#changed();
    this.#touched(doc);
  }

  /** The change that led to the state of `path`, if it was made outside the editor and is the last one. */
  step(path: string): Transaction | null {
    return this.#get(path).step;
  }

  /** Give `path` a state the editor doesn't show yet, which `step` led to. */
  replace(path: string, state: EditorState, step: Transaction | null = null) {
    const doc = this.#get(path);
    doc.state = state;
    doc.step = step;
    this.#compare(doc);
    this.#changed();
    this.#touched(doc);
  }

  isDirty(path: string): boolean {
    return this.#get(path).dirty;
  }

  /**
   * Save `path` through `write`. Saves of one file run one at a time, in order. Each writes the
   * text as it is when its turn comes, to wherever the file is then (it may have been renamed),
   * and only once the write succeeds is that text recorded as saved: edits made meanwhile stay
   * unsaved, and a failed write leaves the buffer and its unsaved state as they were. When its turn
   * comes and an earlier save has written that same text, there is nothing left to write.
   *
   * A file that more than the editor writes takes its turn through `takeTurn`, which covers both the
   * write and recording it as saved.
   *
   * A write that finds something else on disk marks the file as in conflict; see `keepMine` and
   * `takeDisk`.
   *
   * Resolves `true` once written, `false` if the file was closed before its turn; rejects with the
   * write's error.
   */
  save(path: string, write: WriteText, takeTurn: TakeTurn = (work) => work()): Promise<boolean> {
    const doc = this.#get(path);
    const run = async () => {
      const at = this.#pathOf(doc);
      if (at === null) return false;
      if (!doc.dirty) return true;
      const text = doc.state.doc;
      try {
        doc.version = await write(at, text.toString(), doc.version);
      } catch (error) {
        const conflict = conflictIn(error);
        if (conflict !== null) this.#setConflict(doc, conflict);
        throw error;
      }
      doc.saved = text;
      const resolved = this.#setConflict(doc, null);
      if (this.#compare(doc) && !resolved) this.#changed();
      this.#touched(doc);
      return true;
    };
    const start = () => takeTurn(run);
    const turn = doc.saving.then(start, start);
    const settled = turn.then(
      () => {},
      () => {},
    );
    doc.saving = settled;
    this.#track(settled);
    return turn;
  }

  /**
   * Run `work`, which moves or removes what is at `path`, while no save of a file at or under it is
   * under way. Saves queued before it are done first; those queued since wait, and then go to where
   * the file is by then, or nowhere if it was closed.
   */
  exclusive<T>(path: string, work: () => Promise<T>): Promise<T> {
    const docs = this.pathsWithin(path).map((p) => this.#get(p));
    const turn = Promise.all(docs.map((doc) => doc.saving)).then(work);
    const settled = turn.then(
      () => {},
      () => {},
    );
    for (const doc of docs) doc.saving = settled;
    this.#track(settled);
    return turn;
  }

  #track(settled: Promise<void>) {
    this.#saves.add(settled);
    void settled.then(() => this.#saves.delete(settled));
  }

  /** Resolves once the saves under way have settled; `null` when there are none. */
  settling(): Promise<void> | null {
    return this.#saves.size === 0 ? null : Promise.all(this.#saves).then(() => {});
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
   * Look what is on disk for `path`, once the saves queued for it are done, and take it in. Text goes
   * through `reload`; a file with none to show is in conflict, and keeps what the editor has. `read`
   * gets the path the file has by then. Resolves whether the file was another than the one known;
   * rejects as `read` does, in which case nothing is known.
   */
  check(path: string, read: (path: string) => Promise<OnDisk>): Promise<boolean> {
    const doc = this.#get(path);
    const run = async () => {
      const asked = this.#pathOf(doc);
      if (asked === null) return false;
      const disk = await read(asked);
      const at = this.#pathOf(doc);
      if (at === null) return false;
      if (typeof disk === "string") return this.#setConflict(doc, disk);
      const known = doc.version === disk.version && doc.conflict === null;
      this.reload(at, disk.text, disk.version);
      return !known;
    };
    const turn = doc.saving.then(run);
    doc.saving = turn.then(
      () => {},
      () => {},
    );
    return turn;
  }

  /** `path` is gone from the disk, or can't be shown any more. What the editor has stays. */
  lost(path: string, conflict: Conflict) {
    this.#setConflict(this.#get(path), conflict);
  }

  /**
   * Take in the text now on disk for a file something other than the editor may have written. It
   * becomes the saved text, as one undoable change that leaves the rest of the text, and the cursor in
   * it, alone. Returns `false`, and marks the file as in conflict, when the text differs from both the
   * saved and the unsaved one.
   */
  reload(path: string, text: string, version: string): boolean {
    const doc = this.#get(path);
    const disk = doc.state.toText(text);
    const saved = disk.eq(doc.saved);
    if (saved || disk.eq(doc.state.doc)) {
      const news = doc.version !== version || !saved;
      doc.version = version;
      if (!saved) doc.saved = doc.state.doc;
      const told = this.#setConflict(doc, null);
      if (this.#compare(doc) && !told) this.#changed();
      if (news) this.#touched(doc);
      return true;
    }
    if (this.isDirty(path)) {
      this.#setConflict(doc, "changed");
      return false;
    }
    this.takeDisk(path, text, version);
    return true;
  }

  /** Show what is on disk instead of the unsaved changes, which undo still brings back. */
  takeDisk(path: string, text: string, version: string) {
    const doc = this.#get(path);
    const changes = changesBetween(doc.state.doc.toString(), doc.state.toText(text).toString());
    const { ranges, mainIndex } = doc.state.selection;
    const moved = ranges.map(({ anchor, head }) => EditorSelection.range(placeAfter(changes, anchor), placeAfter(changes, head)));
    const selection = EditorSelection.create(moved, mainIndex);
    const step = doc.state.update({ changes, selection, userEvent: "reload" }); // a step of its own to undo
    doc.saved = step.state.doc;
    doc.version = version;
    doc.conflict = null;
    this.replace(path, step.state, step);
  }

  /** Keep the unsaved changes over what is now on disk, `version`: the next save replaces that. */
  keepMine(path: string, text: string, version: string) {
    const doc = this.#get(path);
    doc.saved = doc.state.toText(text);
    doc.version = version;
    doc.conflict = null;
    this.replace(path, doc.state);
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
      doc.step = null;
      next.set(target, doc);
      moved.push([path, target]);
    }
    this.#docs = next;
    if (moved.length > 0) this.#changed();
    for (const [, path] of moved) this.#touched(this.#get(path));
    return moved;
  }

  /** Stop tracking `path` and any open files inside it. Returns the paths closed. */
  close(path: string): string[] {
    const closed = this.pathsWithin(path);
    const docs = closed.map((p) => this.#get(p));
    for (const p of closed) this.#docs.delete(p);
    if (closed.length > 0) this.#changed();
    for (const doc of docs) this.#touched(doc);
    return closed;
  }

  /** Work out whether `doc` has unsaved changes. Returns whether that is news. */
  #compare(doc: OpenDocument): boolean {
    const before = doc.dirty;
    doc.dirty = !doc.state.doc.eq(doc.saved);
    return doc.dirty !== before;
  }

  /** Returns whether that was news, in which case listeners have heard. */
  #setConflict(doc: OpenDocument, conflict: Conflict | null): boolean {
    if (doc.conflict === conflict) return false;
    doc.conflict = conflict;
    this.#compare(doc);
    this.#changed();
    this.#touched(doc);
    return true;
  }

  #touched(doc: OpenDocument) {
    for (const watcher of [...this.#watchers]) watcher(doc.id);
  }

  #changed() {
    const paths = this.paths();
    const conflicts = new Map<string, Conflict>();
    for (const [path, { conflict }] of this.#docs) if (conflict !== null) conflicts.set(path, conflict);
    this.#files = { paths, dirty: new Set(paths.filter((path) => this.isDirty(path))), conflicts };
    for (const listener of [...this.#listeners]) listener();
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
