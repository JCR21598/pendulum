import type { Text } from "@codemirror/state";
import type { RecoveryWrite } from "../platform";
import type { Documents, DocumentView } from "./documents";

export interface AutosaveTimings {
  /** A file is saved once it hasn't been edited for this long. */
  saveMs: number;
  /** Unsaved text is kept for recovery at most this long after an edit, also while typing goes on. */
  keepMs: number;
}

export const AUTOSAVE_TIMINGS: AutosaveTimings = { saveMs: 1000, keepMs: 500 };

/** Copying a long text takes the page a moment, so long texts are kept less often. */
const CHARACTERS_PER_MS = 2000;
/** How long to wait before trying again to keep text that couldn't be kept. */
const RETRY_MS = 10_000;

export interface AutosaveWork {
  /** Save an open file as the Save command does, and say so if it fails. Never rejects. */
  save(path: string): Promise<unknown>;
  /** Keep unsaved text for recovery, in place of what was kept under the same id. */
  keep(entry: RecoveryWrite): Promise<void>;
  /** Drop what was kept. */
  drop(id: string): Promise<void>;
  /** Unsaved text of this file can't be kept. Called once until it can be again. */
  keepFailed(path: string, error: unknown): void;
}

/**
 * - `none`: save and keep as usual;
 * - `saves`: save nothing, e.g. while the user is asked whether to;
 * - `all`: keep nothing either, because another project may be open in the core by now.
 */
export type Hold = "none" | "saves" | "all";

interface Tracked {
  /** The text at the last edit. */
  text: Text;
  saveTimer: ReturnType<typeof setTimeout> | undefined;
  /** The file was due to be saved while saves were on hold. */
  saveDue: boolean;
  /** The file was in conflict with the disk when last looked at. */
  conflict: boolean;
  keepTimer: ReturnType<typeof setTimeout> | undefined;
  /** What the recovery entry holds, or `null` when there is none. */
  kept: Pick<DocumentView, "text" | "path" | "version"> | null;
  /** The last write to or removal of the entry; they run one at a time. */
  busy: Promise<void> | null;
  failed: boolean;
}

/**
 * Saves open files by themselves and, until they are saved, keeps their unsaved text where a crash
 * can't reach it.
 *
 * Each burst of edits is followed by one save, once typing pauses. Saves go through
 * `Documents.save`, so they queue with the user's own. Files in conflict with the disk are left for
 * the user to settle. The recovery entry of a file follows its text, path and version, and is
 * dropped when the file has no unsaved changes left or is closed.
 */
export class Autosave {
  readonly #documents: Documents;
  readonly #work: AutosaveWork;
  readonly #timings: AutosaveTimings;
  readonly #files = new Map<string, Tracked>();
  /** Documents whose entry outlives them; see `leave`. */
  readonly #left = new Set<string>();
  #hold: Hold = "none";
  #stopped = false;

  constructor(documents: Documents, work: AutosaveWork, timings: AutosaveTimings = AUTOSAVE_TIMINGS) {
    this.#documents = documents;
    this.#work = work;
    this.#timings = timings;
  }

  /** Start watching the open files. Returns a function that stops, leaving entries as they are. */
  start(): () => void {
    this.#stopped = false;
    const stop = this.#documents.watch((id) => this.#look(id));
    for (const id of this.#documents.ids()) this.#look(id);
    return () => {
      stop();
      this.#stopped = true; // work under way ends without starting more
      for (const file of this.#files.values()) this.#clearTimers(file);
      this.#files.clear();
    };
  }

  hold(hold: Hold) {
    if (this.#hold === hold) return;
    this.#hold = hold;
    for (const [id, file] of this.#files) {
      if (hold === "none" && file.saveDue) this.#scheduleSave(id, file);
      if (hold !== "all") this.#scheduleKeep(id, file);
    }
  }

  /** Keep the unsaved text of the open file at `path` now. Resolves whether it is safely kept. */
  async keepNow(path: string): Promise<boolean> {
    const id = this.#documents.id(path);
    for (;;) {
      this.#look(id);
      const file = this.#files.get(id);
      const doc = this.#documents.find(id);
      if (!file || !doc?.dirty) return false;
      if (file.busy) await file.busy;
      else if (isKept(file, doc)) return true;
      else {
        await this.#keep(id, file);
        if (file.failed) return false;
      }
    }
  }

  /** Let the entry of the open file at `path` outlast it: the file is about to close unsaved. */
  leave(path: string) {
    this.#left.add(this.#documents.id(path));
  }

  /** Drop every entry: the user chose to lose the changes. `null` when there are none. */
  dropAll(): Promise<void> | null {
    const dropping = [...this.#files].map(([id, file]) => this.#drop(id, file)).filter((drop) => drop !== null);
    return dropping.length === 0 ? null : Promise.all(dropping).then(() => {});
  }

  /** Resolves once the writes to entries under way are done; `null` when there are none. */
  settling(): Promise<void> | null {
    const busy = [...this.#files.values()].flatMap((file) => file.busy ?? []);
    return busy.length === 0 ? null : Promise.all(busy).then(() => {});
  }

  /** Catch up with a document that changed. */
  #look(id: string) {
    if (this.#stopped) return;
    const doc = this.#documents.find(id);
    let file = this.#files.get(id);
    if (!doc?.dirty) {
      if (!file) return;
      this.#clearTimers(file);
      if (!doc && this.#left.delete(id)) this.#files.delete(id);
      else void this.#drop(id, file);
      return;
    }
    if (!file) {
      file = { text: doc.text, saveTimer: undefined, saveDue: false, conflict: false, keepTimer: undefined, kept: null, busy: null, failed: false };
      this.#files.set(id, file);
      this.#scheduleSave(id, file);
    } else if (file.text !== doc.text || (file.conflict && !doc.conflict)) {
      file.text = doc.text;
      this.#scheduleSave(id, file); // also when it was only the conflict that kept it from being saved
    }
    file.conflict = doc.conflict !== null;
    this.#scheduleKeep(id, file);
  }

  #scheduleSave(id: string, file: Tracked) {
    clearTimeout(file.saveTimer);
    file.saveDue = false;
    file.saveTimer = setTimeout(() => {
      file.saveTimer = undefined;
      const doc = this.#documents.find(id);
      if (!doc?.dirty || doc.conflict) return;
      if (this.#hold === "none") void this.#work.save(doc.path);
      else file.saveDue = true;
    }, this.#timings.saveMs);
  }

  #scheduleKeep(id: string, file: Tracked, after = this.#timings.keepMs + file.text.length / CHARACTERS_PER_MS) {
    if (file.keepTimer !== undefined || file.busy) return; // `#keep` looks again when it is done
    const doc = this.#documents.find(id);
    if (!doc?.dirty || isKept(file, doc)) return;
    file.keepTimer = setTimeout(() => {
      file.keepTimer = undefined;
      if (this.#hold !== "all") void this.#keep(id, file);
    }, after);
  }

  /** Write the entry. Nothing else may be using it. Never rejects. */
  #keep(id: string, file: Tracked): Promise<void> {
    clearTimeout(file.keepTimer);
    file.keepTimer = undefined;
    const doc = this.#documents.find(id);
    if (!doc?.dirty) return Promise.resolve();
    const { path, text, version } = doc;
    const write = this.#work.keep({ id, path, text: text.toString(), version }).then(
      () => {
        file.kept = { path, text, version };
        file.failed = false;
      },
      (error: unknown) => {
        if (!file.failed) this.#work.keepFailed(path, error);
        file.failed = true;
      },
    );
    const busy: Promise<void> = write.then(() => {
      if (file.busy !== busy) return; // being dropped by now
      file.busy = null;
      if (this.#files.get(id) !== file) return; // closed, and its entry left or dropped
      if (this.#documents.find(id)?.dirty) this.#scheduleKeep(id, file, file.failed ? RETRY_MS : undefined);
    });
    file.busy = busy;
    return busy;
  }

  /** Remove the entry, once a write to it under way is done. `null` when there is none. */
  #drop(id: string, file: Tracked): Promise<void> | null {
    this.#clearTimers(file);
    if (!file.busy && !file.kept) {
      if (!this.#documents.find(id)?.dirty) this.#files.delete(id);
      return null;
    }
    const dropped: Promise<void> = (file.busy ?? Promise.resolve())
      // Edited again in the meantime: the entry is needed after all, or will be replaced.
      .then(() => {
        if (!file.kept) return;
        file.kept = null;
        // Left behind if this fails, it is recognized as saved the next time the project opens.
        return this.#work.drop(id).catch(() => {});
      })
      .then(() => {
        if (file.busy !== dropped) return; // dropped again meanwhile, which looks once it is done
        file.busy = null;
        this.#look(id);
      });
    file.busy = dropped;
    return dropped;
  }

  #clearTimers(file: Tracked) {
    clearTimeout(file.saveTimer);
    clearTimeout(file.keepTimer);
    file.saveTimer = file.keepTimer = undefined;
    file.saveDue = false;
  }
}

function isKept({ kept }: Tracked, doc: DocumentView): boolean {
  return kept !== null && kept.text === doc.text && kept.path === doc.path && kept.version === doc.version;
}
