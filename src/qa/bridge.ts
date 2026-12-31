// The UI end of QA mode (`npm run qa`). The QA host pushes commands onto a queue on `window` and
// asks the bridge to drain it; each command runs against the workspace and is answered with a
// `qa.reply` request carrying the same id. Loaded only in QA builds started in QA mode.
import { isErrorCode, type Platform, PlatformError, type QaRecoverAction, type QaState, type QaUiCommand } from "../platform";
import type { CoreError, QaPointArgs, QaPreviewArgs, QaReply } from "../platform/bindings";

/** What QA commands act on: the workspace, in the app. */
export interface QaTarget {
  state(withText: boolean): Promise<QaState>;
  /** Replace a 1-based line (one past the end appends), opening and showing the file first. */
  edit(path: string, line: number, text: string): Promise<void>;
  /** Save one open file, or with `null` every file with unsaved changes. */
  save(path: string | null): Promise<void>;
  /** Settle one thing an interrupted session left behind. */
  recover(id: string, action: QaRecoverAction): Promise<void>;
  /** Compile the project. With `wait`, resolves once that build has ended and its PDF is drawn, to a state that tells how it went. */
  compile(wait: boolean): Promise<QaState>;
  /** Stop the build under way. */
  cancelCompile(): void;
  /** Open a file with the cursor on a 1-based line, and show that in the PDF. Resolves to a state in which it is in view. */
  showInPdf(path: string, line: number): Promise<QaState>;
  /** Put the cursor on the source of what is at a place in the PDF, in points from the page's top left corner. Resolves to a state in which it is there. */
  showInSource(point: QaPointArgs): Promise<QaState>;
  /** Turn to a page of the preview, and zoom it. Resolves to the state once that is drawn. */
  preview(view: QaPreviewArgs): Promise<QaState>;
  /** Load the workspace again and wait until it is ready. */
  reload(): Promise<void>;
}

declare global {
  interface Window {
    /** Commands from the QA host, as `[id, command]`, waiting for the bridge. */
    __PENDULUM_QA_QUEUE__?: Array<[number, QaUiCommand]>;
    /** Runs the queued commands; the host calls it after queueing one. */
    __PENDULUM_QA_DRAIN__?: () => void;
  }
}

function toCoreError(error: unknown): CoreError {
  const message = error instanceof Error ? error.message : String(error);
  const code = error instanceof PlatformError && isErrorCode(error.code) ? error.code : "io";
  return { code, message };
}

export async function runQaCommand(target: QaTarget, command: QaUiCommand): Promise<QaState> {
  switch (command.command) {
    case "state":
      return target.state(command.args.text);
    case "edit":
      await target.edit(command.args.path, command.args.line, command.args.text);
      return target.state(false);
    case "save":
      await target.save(command.args.path);
      return target.state(false);
    case "recover":
      await target.recover(command.args.id, command.args.action);
      return target.state(false);
    case "compile":
      return target.compile(command.args.wait);
    case "cancelCompile":
      target.cancelCompile();
      return target.state(false);
    case "showInPdf":
      return target.showInPdf(command.args.path, command.args.line);
    case "showInSource":
      return target.showInSource(command.args);
    case "preview":
      return target.preview(command.args);
    case "reload":
      await target.reload();
      return target.state(false);
  }
}

async function answer(platform: Platform, target: QaTarget, id: number, command: QaUiCommand) {
  let reply: QaReply;
  try {
    reply = { id, state: await runQaCommand(target, command), error: null };
  } catch (error) {
    reply = { id, state: null, error: toCoreError(error) };
  }
  try {
    await platform.qaReply(reply);
  } catch (error) {
    // For example a state with text too large to send: report that instead of leaving the host waiting.
    await platform.qaReply({ id, state: null, error: toCoreError(error) }).catch(() => {});
  }
}

let attached: { platform: Platform; target: QaTarget } | null = null;

function drain() {
  const current = attached;
  if (!current) return; // commands wait in the queue until a workspace attaches
  const queue = window.__PENDULUM_QA_QUEUE__ ?? [];
  window.__PENDULUM_QA_QUEUE__ = [];
  for (const [id, command] of queue) void answer(current.platform, current.target, id, command);
}

/** Start answering QA commands against `target`. Returns a function that detaches it. */
export function attachQaTarget(platform: Platform, target: QaTarget): () => void {
  const entry = { platform, target };
  attached = entry;
  window.__PENDULUM_QA_DRAIN__ = drain;
  drain();
  return () => {
    if (attached === entry) attached = null;
  };
}
