import type { BuildReport, BuildTrigger, Diagnostic, SessionEvent } from "../platform";
import type { Documents } from "./documents";

/** How long after the last change an automatic build starts, unless the user chooses otherwise. */
export const DEFAULT_IDLE_MS = 1000;

export interface BuildWork {
  /** Save every open file with unsaved changes. Resolves why there can't be a build now, or `null`. */
  save(): Promise<string | null>;
  /** Start a build, in place of one under way. How it goes comes as `build.*` events with this number. */
  start(task: number, trigger: BuildTrigger): Promise<void>;
  /** Stop the build with this number, if it is still under way. */
  cancel(task: number): Promise<void>;
  /** A build ended by itself. */
  finished(report: BuildReport): void;
}

export interface BuildOptions {
  /** Build after changes, without being asked. */
  automatic: boolean;
  /** How long after the last change. */
  idleMs: number;
  /** Names all that builds depend on besides the project's files. A build made with other settings is no use. */
  settings: string;
}

/** What became of the build that was asked for, and not of one that took its place. */
export type BuildResult =
  | { outcome: BuildReport["outcome"]; report: BuildReport }
  | { outcome: "cancelled" }
  | { outcome: "superseded" }
  /** It didn't run: a file couldn't be saved, say, or LaTeX isn't installed. */
  | { outcome: "notRun"; message: string };

export interface BuildState {
  /** `idle`: nothing has been built since the project was opened. */
  readonly status: "idle" | "saving" | "building" | Exclude<BuildResult["outcome"], "superseded">;
  /** Who asked for the build this is about. */
  readonly trigger: BuildTrigger;
  /** The build under way isn't the last: something changed since it began. */
  readonly again: boolean;
  /** The main file of the build under way, once the core has started it. */
  readonly mainFile: string | null;
  /** The last build that ended by itself, also while the next one is under way. */
  readonly report: BuildReport | null;
  /** When that build ended, in milliseconds since 1970. */
  readonly reportedAt: number;
  /** Something changed since that build began, so what it says about lines may be off. */
  readonly outdated: boolean;
  /** Why the last build didn't work out, until the next one begins. */
  readonly message: string | null;
}

const NO_BUILD: BuildState = {
  status: "idle",
  trigger: "manual",
  again: false,
  mainFile: null,
  report: null,
  reportedAt: 0,
  outdated: false,
  message: null,
};

interface Run {
  readonly task: number;
  readonly trigger: BuildTrigger;
  /** What it is a build of; see `Builds.#revision`. */
  revision: number;
  /** The core has been asked for it. */
  started: boolean;
  readonly result: Promise<BuildResult>;
  settle(result: BuildResult): void;
}

/** The files of a build. One in the project, by the user's own latexmk say, isn't a change to the source. */
const BUILD_FILE = /\.(aux|log|fls|fdb_latexmk|synctex(\.gz)?|toc|lof|lot|out|bbl|blg|bcf|run\.xml|nav|snm|vrb)$/i;

/** Not from 0: the page can be loaded again in the same session, and then has to tell its builds from earlier ones. */
let lastTask = crypto.getRandomValues(new Uint32Array(1))[0]! >>> 1;

/** Where a diagnostic is, for people. `null` when that isn't known. */
export function placeOf({ file, line }: Pick<Diagnostic, "file" | "line">): string | null {
  if (file === null) return null;
  return line === null ? file : `${file}, line ${line}`;
}

/** What to tell about a build that failed: its first error, with where it is. */
export function explain({ message, diagnostics }: BuildReport): string | null {
  const error = diagnostics.find((d) => d.severity === "error");
  if (message !== null || !error) return message;
  const place = placeOf(error);
  return place === null ? error.message : `${place}: ${error.message}`;
}

/**
 * Builds the project when the user asks, and by itself after changes if that is on.
 *
 * There is one build at a time. Asking for one in the middle of another starts over, if anything
 * changed since that one began. Changes alone let it finish, however many there are, and are built
 * together after it, once typing has paused. Each build saves all open files first, and doesn't run
 * if one can't be saved.
 *
 * It is also a store for `useSyncExternalStore`.
 */
export class Builds {
  #work: BuildWork | null = null;
  #options: BuildOptions = { automatic: false, idleMs: DEFAULT_IDLE_MS, settings: "" };
  /** Counts changes to anything a build depends on. */
  #revision = 0;
  /** The revision last built, or that a build was tried of. */
  #built = -1;
  /** The revision that the last report is about. */
  #reported = -1;
  #timer: ReturnType<typeof setTimeout> | undefined;
  /** An automatic build waits for the one under way, or for `hold`. */
  #due = false;
  #held = false;
  #run: Run | null = null;
  #calls: Promise<unknown> = Promise.resolve();
  #state = NO_BUILD;
  readonly #listeners = new Set<() => void>();

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  };

  readonly state = (): BuildState => this.#state;

  /** Start building through `work`, and after changes to `documents`. Returns a function that stops. */
  start(documents: Documents, work: BuildWork): () => void {
    this.#work = work;
    const known = new Map(documents.ids().map((id) => [id, documents.find(id)]));
    const unwatch = documents.watch((id) => {
      const [before, now] = [known.get(id), documents.find(id)];
      known.set(id, now);
      if (!now) known.delete(id);
      // Also when it was only a conflict that kept a file from being saved.
      else if (before ? before.text !== now.text || (before.conflict && !now.conflict) : now.dirty) this.changed();
    });
    this.#next();
    return () => {
      unwatch();
      this.#forgetChanges();
      this.#end({ outcome: "cancelled" });
      this.#work = null;
    };
  }

  /** Something builds depend on is different now. Files only count if LaTeX could read them. */
  changed(paths?: readonly string[]) {
    if (paths && !paths.some((path) => !BUILD_FILE.test(path))) return;
    this.#revision++;
    this.#show(this.#run ? { again: this.#options.automatic } : {});
    if (!this.#options.automatic) return;
    this.#forgetChanges(); // the wait starts anew, also for one that was over already
    this.#timer = setTimeout(() => {
      this.#timer = undefined;
      this.#due = true;
      this.#next();
    }, this.#options.idleMs);
  }

  /** Take in the settings. With other ones a build under way starts over. */
  configure(options: BuildOptions) {
    const before = this.#options;
    this.#options = options;
    if (!options.automatic) this.#forgetChanges();
    if (before.settings !== options.settings) {
      this.#revision++;
      this.#show({});
      const run = this.#run;
      // One that is still saving reads the settings after that.
      if (run && !run.started) run.revision = this.#revision;
      else if (run?.trigger === "automatic" && !options.automatic) this.cancel();
      else if (run) void this.#begin(run.trigger);
    }
    if (options.automatic && (!before.automatic || before.settings !== options.settings)) {
      this.#due = true;
      this.#next();
    }
  }

  /** Start no automatic builds for now, e.g. while the user is asked about unsaved changes. */
  hold(held: boolean) {
    this.#held = held;
    this.#next();
  }

  /** Build now. Resolves how that build went, or `superseded` when another took its place. */
  compile(): Promise<BuildResult> {
    this.#forgetChanges();
    // Pressed again, with nothing new to build.
    if (this.#run?.revision === this.#revision) return this.#run.result;
    return this.#begin("manual");
  }

  /** Stop the build under way, and don't go on with what changed since it began. */
  cancel() {
    if (!this.#run) return;
    const run = this.#run;
    this.#forgetChanges();
    this.#end({ outcome: "cancelled" });
    this.#stop(run);
  }

  /** The user has read the message. */
  dismiss() {
    this.#show({ message: null });
  }

  /** Take in what the core says about a build. */
  heard({ task, event }: SessionEvent) {
    if (task !== this.#run?.task) return;
    if (event.kind === "build.started") this.#show({ mainFile: event.data.mainFile });
    else if (event.kind === "build.failed") this.#end({ outcome: "notRun", message: event.data.message });
    else if (event.kind === "build.finished") {
      const report = event.data;
      this.#work?.finished(report);
      this.#end({ outcome: report.outcome, report });
    }
  }

  /**
   * Send the core a command once it has taken in the one before. It works on several at a time, so a build
   * could otherwise start after it was cancelled.
   */
  #call(command: () => Promise<void>): Promise<void> {
    const turn = this.#calls.then(command);
    this.#calls = turn.catch(() => {});
    return turn;
  }

  /** Tell the core to stop `run`, if it was asked for it. */
  #stop({ task, started }: Run) {
    const work = this.#work;
    if (!started || !work) return;
    this.#call(() => work.cancel(task)).catch((error: unknown) => console.error("The build couldn't be stopped:", error));
  }

  /** Start the automatic build that is due, if nothing is in its way. */
  #next() {
    if (!this.#due || this.#held || this.#run || !this.#work || !this.#options.automatic) return;
    this.#due = false;
    if (this.#built !== this.#revision) void this.#begin("automatic");
  }

  #begin(trigger: BuildTrigger): Promise<BuildResult> {
    const work = this.#work;
    if (!work) return Promise.resolve({ outcome: "notRun", message: "The project can't be compiled here." });
    const stale = this.#run;
    let settle!: Run["settle"];
    const result = new Promise<BuildResult>((resolve) => (settle = resolve));
    const run: Run = { task: ++lastTask, trigger, revision: this.#revision, started: false, result, settle };
    this.#run = run;
    stale?.settle({ outcome: "superseded" });
    this.#show({ status: "saving", trigger, again: false, mainFile: null, message: null });

    const failed = (error: unknown) => {
      const message = error instanceof Error ? error.message : String(error);
      if (this.#run === run) this.#end({ outcome: "notRun", message });
    };
    const prepare = async () => {
      // Right away, since saving can take a while, or fail.
      if (stale) this.#stop(stale);
      const problem = await work.save();
      if (this.#run !== run) return;
      if (problem !== null) return this.#end({ outcome: "notRun", message: problem });
      run.started = true;
      this.#show({ status: "building" });
      await this.#call(async () => {
        if (this.#run === run) await work.start(run.task, trigger);
      });
    };
    prepare().catch(failed);
    return result;
  }

  /** The build under way has come to its end. */
  #end(result: Exclude<BuildResult, { outcome: "superseded" }>) {
    const run = this.#run;
    if (!run) return;
    this.#run = null;
    this.#built = run.revision;
    const reported = "report" in result ? { report: result.report, reportedAt: Date.now() } : {};
    if ("report" in result) this.#reported = run.revision;
    const failed = "report" in result && result.outcome !== "succeeded" ? explain(result.report) : null;
    const message = "message" in result ? result.message : failed;
    this.#show({ status: result.outcome, again: false, mainFile: null, ...reported, message });
    run.settle(result);
    this.#next();
  }

  #forgetChanges() {
    clearTimeout(this.#timer);
    this.#timer = undefined;
    this.#due = false;
  }

  #show(change: Partial<BuildState>) {
    const next = { ...this.#state, ...change };
    next.outdated = next.report !== null && this.#reported !== this.#revision;
    if ((Object.keys(next) as (keyof BuildState)[]).every((key) => next[key] === this.#state[key])) return;
    this.#state = next;
    for (const listener of [...this.#listeners]) listener();
  }
}
