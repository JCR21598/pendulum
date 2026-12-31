import type { CoreError, ErrorCode, FolderEntry, ProjectEvent, QaReply, Request, Response, SessionEvent } from "../platform/bindings";
import type { Invoke } from "../platform/tauri";
import { sampleTex, sampleWorkspace, versionOf } from "./fakePlatform";

/** Commands that are not about the open project. */
const APP_COMMANDS: ReadonlySet<Request["command"]> = new Set<Request["command"]>([
  "recovery.discard",
  "project.choose",
  "project.recent",
  "tex.status",
  "app.close",
  "qa.reply",
]);

interface Held {
  request: Request;
  release(): void;
}

/**
 * The core's end of the IPC, for tests of the real adapter: several projects of plain files, one of
 * them open, each opening in a session of its own. Replies can be held back, and events are sent only
 * when a test says so, so every late arrival happens exactly when the test wants it to.
 */
export class FakeCore {
  session = 1;
  /** The folder the picker returns next. */
  pick = "";
  /** Which replies to hold back until released. The command itself has already run. */
  hold: (request: Request) => boolean = () => false;
  readonly held: Held[] = [];
  /** The `toolchain.detect` commands taken so far. */
  readonly checks: { session: number; task: number }[] = [];
  /** The `project.watch` commands taken so far. */
  readonly watches: { session: number; task: number }[] = [];
  /** The `build.start` commands taken so far. */
  readonly builds: { session: number; task: number }[] = [];
  /** The files unsaved text was kept of, for recovery. */
  readonly kept: string[] = [];
  /** What the page answered QA commands with. */
  readonly answers: QaReply[] = [];
  readonly #projects: Record<string, Record<string, string>>;
  #open: string;

  constructor(projects: Record<string, Record<string, string>>, open: string) {
    this.#projects = projects;
    this.#open = open;
  }

  readonly invoke: Invoke = async (_command, args) => {
    const { session, request } = args as { session?: number; request: Request };
    let settle: () => unknown;
    try {
      const reply = this.#handle(session, request);
      settle = () => reply;
    } catch (error) {
      settle = () => {
        throw error;
      };
    }
    if (this.hold(request)) await new Promise<void>((release) => this.held.push({ request, release }));
    return settle();
  };

  /** Send an event about the latest check, unless told which. */
  send(event: ProjectEvent, from: { session: number; task: number } = this.checks.at(-1)!) {
    const detail: SessionEvent = { ...from, event };
    window.dispatchEvent(new CustomEvent("pendulum:session-event", { detail }));
  }

  /** Open `name` in a new session, as the picker's reply does and the host does for QA. */
  open(name: string) {
    this.#open = name;
    this.session++;
  }

  #info() {
    return sampleWorkspace({ session: this.session, name: this.#open, location: `/projects/${this.#open}`, pdfFile: null });
  }

  #handle(session: number | undefined, request: Request): Response | undefined {
    if (session === undefined ? !APP_COMMANDS.has(request.command) && request.command !== "workspace.open" : session !== this.session) {
      return fail(session === undefined ? "invalidRequest" : "sessionEnded", "the project was closed, or opened again, since");
    }
    const files = this.#projects[this.#open]!;
    switch (request.command) {
      case "workspace.open":
        return { kind: "workspace", data: this.#info() };
      case "project.choose":
        this.open(this.pick);
        return { kind: "workspace", data: this.#info() };
      case "folder.list": {
        const entries = Object.keys(files).map((path): FolderEntry => ({ name: path, path, kind: "file" }));
        return { kind: "folder", data: { path: request.args.path, entries, truncated: false } };
      }
      case "file.readText": {
        const { path } = request.args;
        const text = files[path];
        if (text === undefined) return fail("notFound", `${path} does not exist`);
        return { kind: "text", data: { path, text, version: versionOf(text) } };
      }
      case "file.create":
        if (request.args.path in files) return fail("alreadyExists", `${request.args.path} already exists`);
        files[request.args.path] = "";
        return { kind: "workspace", data: this.#info() };
      case "file.writeText": {
        const { path, text } = request.args;
        files[path] = text;
        return { kind: "written", data: { path, version: versionOf(text) } };
      }
      case "entry.move":
        files[request.args.to] = files[request.args.from]!;
        delete files[request.args.from];
        return { kind: "workspace", data: this.#info() };
      case "entry.trash":
        delete files[request.args.path];
        return { kind: "workspace", data: this.#info() };
      case "qa.reply":
        this.answers.push(request.args);
        return { kind: "ack" };
      case "recovery.list":
        return { kind: "recovery", data: { edits: [], stranded: [] } };
      case "toolchain.detect":
        this.checks.push({ session: this.session, task: request.args.task });
        return { kind: "ack" };
      case "project.watch":
        this.watches.push({ session: this.session, task: request.args.task });
        return { kind: "ack" };
      case "recovery.write":
        this.kept.push(request.args.path);
        return { kind: "ack" };
      case "build.start":
        this.builds.push({ session: this.session, task: request.args.task });
        return { kind: "ack" };
      case "tex.status":
        return { kind: "managedTex", data: sampleTex() };
      case "build.cancel":
      case "recovery.discard":
      case "app.close":
        return { kind: "ack" };
      default:
        return fail("forbidden", `this fake doesn't know ${request.command}`);
    }
  }
}

function fail(code: ErrorCode, message: string): never {
  throw { code, message } satisfies CoreError;
}
