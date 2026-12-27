import type { CloseStep, ProjectEvent, Request, Response, SessionEvent } from "./bindings";
import { isErrorCode } from "./errors";
import { type DiagnosticsMode, type Platform, PlatformError, type ProjectPlatform } from "./platform";

/** The shape of `invoke` from `@tauri-apps/api/core`, injected so tests can fake it. */
export type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

function toPlatformError(error: unknown): PlatformError {
  if (typeof error === "object" && error !== null && "code" in error && "message" in error) {
    const { code, message } = error as { code: unknown; message: unknown };
    if (isErrorCode(code) && typeof message === "string") return new PlatformError(code, message);
  }
  return new PlatformError("transport", typeof error === "string" ? error : "The core could not be reached.");
}

function expectKind<K extends Response["kind"]>(reply: unknown, kind: K): Extract<Response, { kind: K }> {
  if (typeof reply === "object" && reply !== null && (reply as { kind?: unknown }).kind === kind) {
    return reply as Extract<Response, { kind: K }>;
  }
  throw new PlatformError("unexpectedReply", `Expected a "${kind}" reply from the core.`);
}

/** The reply to a write of text, which always names the version now on disk. */
function expectWritten(reply: unknown) {
  const { path, version } = expectKind(reply, "written").data;
  if (version === null) throw new PlatformError("unexpectedReply", "The core didn't say which version it wrote.");
  return { path, version };
}

function expectPdf(reply: unknown): Uint8Array {
  // Tag checks rather than `instanceof`, which fails for buffers created in another realm.
  const tag = Object.prototype.toString.call(reply);
  const bytes =
    tag === "[object ArrayBuffer]"
      ? new Uint8Array(reply as ArrayBuffer)
      : tag === "[object Uint8Array]"
        ? (reply as Uint8Array)
        : null;
  if (!bytes) throw new PlatformError("unexpectedReply", "Expected PDF bytes from the core.");
  const head = new TextDecoder("latin1").decode(bytes.subarray(0, 1024));
  if (!head.includes("%PDF-")) throw new PlatformError("unexpectedReply", "The core returned bytes that are not a PDF.");
  return bytes;
}

/** The event the desktop host sends the page when the user quits or closes the window. */
const CLOSE_REQUESTED = "pendulum:close-requested";

/** The event the desktop host sends the page with a {@link SessionEvent} as its `detail`. */
const SESSION_EVENT = "pendulum:session-event";

/** Every kind of event the core can send. Doesn't compile while one is missing. */
const EVENT_KINDS: Record<ProjectEvent["kind"], true> = {
  "toolchain.progress": true,
  "toolchain.detected": true,
  "toolchain.failed": true,
  "build.started": true,
  "build.finished": true,
  "build.failed": true,
  "files.changed": true,
  "files.watchFailed": true,
};

function isSessionEvent(detail: unknown): detail is SessionEvent {
  if (typeof detail !== "object" || detail === null) return false;
  const { session, task, event } = detail as Partial<Record<keyof SessionEvent, unknown>>;
  if (typeof session !== "number" || typeof task !== "number" || typeof event !== "object" || event === null) return false;
  const { kind } = event as { kind?: unknown };
  return typeof kind === "string" && Object.hasOwn(EVENT_KINDS, kind);
}

/**
 * The platform over Tauri IPC: every call is one `core_call` carrying a typed {@link Request}, and
 * the session it is from when it is about the open project.
 */
export function createTauriPlatform(invoke: Invoke, diagnostics: DiagnosticsMode, qa = false): Platform {
  const send = async (args: { request: Request; session?: number }): Promise<unknown> => {
    try {
      return await invoke("core_call", args);
    } catch (error) {
      throw toPlatformError(error);
    }
  };
  const call = (request: Request) => send({ request });

  const answerClose = async (step: CloseStep) => {
    expectKind(await call({ command: "app.close", args: { step } }), "ack");
  };

  const project = (session: number): ProjectPlatform => {
    const call = (request: Request) => send({ session, request });
    return {
      async readInfo() {
        return expectKind(await call({ command: "workspace.open" }), "workspace").data;
      },
      async readText(path) {
        return expectKind(await call({ command: "file.readText", args: { path } }), "text").data;
      },
      async writeText(path, text, version) {
        return expectWritten(await call({ command: "file.writeText", args: { path, text, version } })).version;
      },
      async writeCopy(path, text) {
        return expectWritten(await call({ command: "file.writeCopy", args: { path, text } }));
      },
      async readPdf(path) {
        return expectPdf(await call({ command: "file.readPdf", args: { path } }));
      },
      async listFolder(path) {
        return expectKind(await call({ command: "folder.list", args: { path } }), "folder").data;
      },
      async createFile(path) {
        return expectKind(await call({ command: "file.create", args: { path } }), "workspace").data;
      },
      async createFolder(path) {
        return expectKind(await call({ command: "folder.create", args: { path } }), "workspace").data;
      },
      async moveEntry(from, to) {
        return expectKind(await call({ command: "entry.move", args: { from, to } }), "workspace").data;
      },
      async trashEntry(path) {
        return expectKind(await call({ command: "entry.trash", args: { path } }), "workspace").data;
      },
      async putBack(id) {
        return expectKind(await call({ command: "entry.putBack", args: { id } }), "written").data.path;
      },
      async listRecovery() {
        return expectKind(await call({ command: "recovery.list" }), "recovery").data;
      },
      async readRecovery(id) {
        return expectKind(await call({ command: "recovery.read", args: { id } }), "text").data;
      },
      async writeRecovery(entry) {
        expectKind(await call({ command: "recovery.write", args: entry }), "ack");
      },
      async claimProject() {
        return expectKind(await call({ command: "project.claim" }), "workspace").data;
      },
      async updateSettings(update) {
        return expectKind(await call({ command: "project.updateSettings", args: update }), "workspace").data;
      },
      async setBuildTrust(trusted) {
        return expectKind(await call({ command: "project.setBuildTrust", args: { trusted } }), "workspace").data;
      },
      async watchFiles(task) {
        expectKind(await call({ command: "project.watch", args: { task } }), "ack");
      },
      async detectToolchain(task) {
        expectKind(await call({ command: "toolchain.detect", args: { task } }), "ack");
      },
      async startBuild(task, trigger) {
        expectKind(await call({ command: "build.start", args: { task, trigger } }), "ack");
      },
      async cancelBuild(task) {
        expectKind(await call({ command: "build.cancel", args: { task } }), "ack");
      },
      async readBuiltPdf(build) {
        return expectPdf(await call({ command: "build.readPdf", args: { build } }));
      },
      async readBuildLog(log, offset) {
        return expectKind(await call({ command: "build.readLog", args: { log, offset } }), "buildLog").data;
      },
      onEvent(handler) {
        const listener = ({ detail }: CustomEvent<unknown>) => {
          if (!isSessionEvent(detail)) console.error("The core sent an event the UI doesn't know:", detail);
          else if (detail.session === session) handler(detail);
        };
        window.addEventListener(SESSION_EVENT, listener as EventListener);
        return () => window.removeEventListener(SESSION_EVENT, listener as EventListener);
      },
    };
  };

  return {
    diagnostics,
    qa,
    async openWorkspace() {
      return expectKind(await call({ command: "workspace.open" }), "workspace").data;
    },
    project,
    async discardRecovery(id) {
      expectKind(await call({ command: "recovery.discard", args: { id } }), "ack");
    },
    async chooseProject() {
      const reply = await call({ command: "project.choose" });
      if (typeof reply === "object" && reply !== null && (reply as { kind?: unknown }).kind === "cancelled") return null;
      return expectKind(reply, "workspace").data;
    },
    async recentProjects() {
      return expectKind(await call({ command: "project.recent" }), "recentProjects").data;
    },
    async openRecentProject(path) {
      return expectKind(await call({ command: "project.openRecent", args: { path } }), "workspace").data;
    },
    async forgetRecentProject(path) {
      return expectKind(await call({ command: "project.forgetRecent", args: { path } }), "recentProjects").data;
    },
    async readTex() {
      return expectKind(await call({ command: "tex.status" }), "managedTex").data;
    },
    async installTex() {
      return expectKind(await call({ command: "tex.install" }), "managedTex").data;
    },
    async findTexPackages(files) {
      return expectKind(await call({ command: "tex.findPackages", args: { files } }), "texPackages").data;
    },
    async addTexPackages(packages) {
      return expectKind(await call({ command: "tex.addPackages", args: { packages } }), "managedTex").data;
    },
    async cancelTex() {
      return expectKind(await call({ command: "tex.cancel" }), "managedTex").data;
    },
    async removeTex() {
      return expectKind(await call({ command: "tex.remove" }), "managedTex").data;
    },
    onCloseRequested(handler) {
      const report = (error: unknown) => console.error("The app can't ask about unsaved changes:", error);
      const listener = () => {
        answerClose("received").catch(report);
        handler();
      };
      window.addEventListener(CLOSE_REQUESTED, listener);
      answerClose("ready").catch(report);
      return () => window.removeEventListener(CLOSE_REQUESTED, listener);
    },
    confirmClose: () => answerClose("confirm"),
    async reportDiagnostics(event, metrics) {
      if (diagnostics === "off") throw new PlatformError("forbidden", "Diagnostics are off in this session.");
      expectKind(await call({ command: "diagnostics.report", args: { event, metrics } }), "ack");
    },
    async qaReply(reply) {
      if (!qa) throw new PlatformError("forbidden", "QA mode is off in this session.");
      expectKind(await call({ command: "qa.reply", args: reply }), "ack");
    },
  };
}
