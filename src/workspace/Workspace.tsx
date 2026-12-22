import { type RefObject, useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import {
  type EntryKind,
  type Platform,
  PlatformError,
  type SettingsUpdate,
  type TextFile,
  usePlatform,
  type WorkspaceInfo,
} from "../platform";
import type { QaTarget } from "../qa/bridge";
import { CompileSettingsDialog, ToolchainBadge, type ToolchainState } from "./CompileSettings";
import { ClosingDialog, ConfirmDialog, PathDialog, SaveChangesDialog } from "./dialogs";
import { Documents, NO_OPEN_FILES, type OpenFiles, type TakeTurn, type WriteText } from "./documents";
import { createEditorState, EditorPane, type EditorHandle, relabelEditorState } from "./EditorPane";
import { EditorTabs, tabId, type TabsHandle } from "./EditorTabs";
import { hasMod, isMac, modLabel } from "./keys";
import { PdfPane, type PdfHandle, type PdfTimings } from "./PdfPane";
import { ProjectMenu } from "./ProjectMenu";
import { workspaceQaTarget } from "./qaTarget";
import { FileTree, type TreeCommand, type TreeHandle } from "./tree/FileTree";
import { isWithin, joinPath, nameOf, parentOf, rebase } from "./tree/paths";
import { useProjectTree } from "./tree/useProjectTree";
import { type ClosingWork, useClosing } from "./useClosing";

export interface LoadTimings {
  workspaceMs: number;
  sourceMs: number;
  pdfMs: number;
}

/** The compiled PDF as loaded: its bytes, or why there are none to show. */
export type PdfSource = { status: "loaded"; data: Uint8Array } | { status: "missing" | "error"; message: string };

export interface Loaded {
  info: WorkspaceInfo;
  /** The main file as first opened, or `null` when there is none or it couldn't be read. */
  source: TextFile | null;
  /** Why the main file couldn't be opened, if it couldn't. */
  sourceError: string | null;
  pdf: PdfSource;
  timings: LoadTimings;
  documents: Documents;
}

type LoadState = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; loaded: Loaded };

/** How far the PDF preview got: `ready` once its first page is on screen. */
export type PdfProgress = { status: "loading" | "ready" } | { status: "missing" | "error"; message: string };

/** A message for the status bar: what an operation did, or why it failed. */
type Notice = { tone: "info" | "error"; text: string };

/** The project's shared settings. Both the editor and the core (for Compile Settings) write it. */
const SETTINGS_FILE = "pendulum.json";
const SWITCHING = "another project was opened first";
const NOT_LISTENING = () => () => {};
const NO_FILES = () => NO_OPEN_FILES;
const SETTINGS_UNSAVED = `${SETTINGS_FILE} has unsaved changes in the editor. Save or close it first.`;

/** The dialog on screen, if any. */
type Dialog =
  | { kind: "create"; type: "file" | "folder"; folder: string }
  | { kind: "move"; path: string; entry: EntryKind }
  | { kind: "trash"; path: string; entry: EntryKind; unsaved: string[] }
  | { kind: "discard"; unsaved: string[]; run: () => void }
  | { kind: "compile" }
  | { kind: "close"; path: string };

async function timed<T>(work: Promise<T>): Promise<[T, number]> {
  const started = performance.now();
  const value = await work;
  return [value, performance.now() - started];
}

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

async function readPdf(platform: Platform, path: string | null): Promise<PdfSource> {
  if (path === null) return { status: "missing", message: "The project has no main file yet." };
  try {
    return { status: "loaded", data: await platform.readPdf(path) };
  } catch (error) {
    // The source still opens without a PDF; the preview says why there is none.
    return { status: error instanceof PlatformError && error.code === "notFound" ? "missing" : "error", message: message(error) };
  }
}

/** The main file, or why it couldn't be read: the tree still opens either way. */
async function readSource(platform: Platform, path: string | null): Promise<TextFile | string | null> {
  if (path === null) return null;
  try {
    return await platform.readText(path);
  } catch (error) {
    return `${path} could not be opened: ${message(error)}`;
  }
}

async function loadWorkspace(platform: Platform): Promise<Loaded> {
  const [info, workspaceMs] = await timed(platform.openWorkspace());
  const [[read, sourceMs], [pdf, pdfMs]] = await Promise.all([
    timed(readSource(platform, info.mainFile)),
    timed(readPdf(platform, info.pdfFile)),
  ]);
  const source = typeof read === "string" ? null : read;
  const sourceError = typeof read === "string" ? read : null;
  const documents = new Documents();
  if (source) documents.open(source.path, createEditorState(source.path, source.text));
  return { info, source, sourceError, pdf, timings: { workspaceMs, sourceMs, pdfMs }, documents };
}

function useLayoutStorage(): Storage | undefined {
  try {
    return window.localStorage;
  } catch {
    return undefined; // storage can be unavailable; the layout then just isn't remembered
  }
}

interface FocusStop {
  focus(): void;
  hasFocus(): boolean;
}

/** The open files, rendering again only when one opens, closes, moves, or becomes unsaved or saved. */
function useOpenFiles(documents: Documents | null): OpenFiles {
  return useSyncExternalStore(documents?.subscribe ?? NOT_LISTENING, documents?.files ?? NO_FILES);
}

/** What the workspace's keyboard shortcuts do with files. */
interface FileCommands {
  /** A modal dialog is open: no shortcut may act behind it, or move focus out of it. */
  modal: boolean;
  save(): void;
  saveAll(): void;
  closeTab(): void;
  /** Show the next (1) or previous (-1) tab. */
  cycleTab(step: 1 | -1): void;
}

/** The letter a shortcut names, also when Option/Alt changes the character typed (Mac). */
const letterOf = (event: KeyboardEvent) =>
  event.code.startsWith("Key") ? event.code.slice(3).toLowerCase() : event.key.toLowerCase();

/**
 * Workspace shortcuts, captured at the window so they work wherever focus is, including inside
 * CodeMirror:
 * - Mod+0 files, Mod+1 editor, Mod+2 preview, from every pane, so no pane may give them another use;
 *   F6 and Shift+F6 cycle files, tabs, editor and preview.
 * - Mod+S save, Mod+Alt+S save all, Mod+W close the tab, Ctrl+Tab and Ctrl+Shift+Tab switch tabs.
 *
 * While a modal dialog is open they do nothing.
 */
function useWorkspaceKeys(
  tree: RefObject<FocusStop | null>,
  tabs: RefObject<FocusStop | null>,
  editor: RefObject<FocusStop | null>,
  pdf: RefObject<FocusStop | null>,
  commands: RefObject<FileCommands>,
) {
  useEffect(() => {
    const cycleFocus = (step: 1 | -1) => {
      const stops = [tree, tabs, editor, pdf].map((ref) => ref.current).filter((stop) => stop !== null);
      const at = stops.findIndex((stop) => stop.hasFocus());
      // From outside the panes, start at the editor, where there is one.
      const next = at === -1 ? (editor.current ?? stops[0]) : stops[(at + step + stops.length) % stops.length];
      next?.focus();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      const mod = hasMod(event);
      const plainMod = mod && !event.shiftKey && !event.altKey;
      const letter = letterOf(event);
      let run: (() => void) | undefined;
      if (plainMod && event.key === "0") run = () => tree.current?.focus();
      else if (plainMod && event.key === "1") run = () => editor.current?.focus();
      else if (plainMod && event.key === "2") run = () => pdf.current?.focus();
      else if (event.key === "F6" && !mod && !event.altKey) run = () => cycleFocus(event.shiftKey ? -1 : 1);
      else if (plainMod && letter === "s") run = () => commands.current.save();
      else if (mod && event.altKey && !event.shiftKey && letter === "s") run = () => commands.current.saveAll();
      else if (plainMod && letter === "w") run = () => commands.current.closeTab();
      else if (event.ctrlKey && !event.metaKey && !event.altKey && event.key === "Tab") {
        run = () => commands.current.cycleTab(event.shiftKey ? -1 : 1);
      }
      if (!run) return;
      // Also behind a dialog, so the webview doesn't give the key a meaning of its own.
      event.preventDefault();
      if (!commands.current.modal) run();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [tree, tabs, editor, pdf, commands]);
}

/** In QA builds, hand the QA bridge a way to drive this workspace (see `src/qa/`). */
function useQaBridge(platform: Platform, target: () => QaTarget) {
  useEffect(() => {
    if (!platform.qa) return;
    let detach: (() => void) | null = null;
    let cancelled = false;
    void import("../qa/bridge").then(({ attachQaTarget }) => {
      if (!cancelled) detach = attachQaTarget(platform, target());
    });
    return () => {
      cancelled = true;
      detach?.();
    };
  }, [platform, target]);
}

function PdfUnavailable({ name, pdf }: { name: string | null; pdf: Exclude<PdfSource, { status: "loaded" }> }) {
  const text =
    name === null
      ? "Choose a main file (right-click a .tex file in Files) to preview its PDF."
      : pdf.status === "missing"
        ? "No PDF yet. It appears here once the project is compiled."
        : `The PDF could not be loaded: ${pdf.message}`;
  return (
    <section className="pane" aria-labelledby="preview-title">
      <header className="pane-header">
        <h2 id="preview-title" className="pane-title">
          {name ?? "Preview"}
        </h2>
      </header>
      <p className="pane-message" role={pdf.status === "error" ? "alert" : "status"}>
        {text}
      </p>
    </section>
  );
}

function NoFileOpen() {
  return (
    <section className="pane" aria-labelledby="editor-title">
      <header className="pane-header">
        <h2 id="editor-title" className="pane-title">
          Editor
        </h2>
      </header>
      <p className="pane-message">
        Choose a file in Files to edit it (<kbd>{modLabel}</kbd> <kbd>0</kbd> moves there).
      </p>
    </section>
  );
}

function SettingsIssues({ info, onOpen }: { info: WorkspaceInfo; onOpen(): void }) {
  if (info.settings.issues.length === 0) return null;
  const choose = info.settings.mainFile === null && info.settings.mainCandidates.length > 0;
  return (
    <section className="settings-issues" aria-label="Project settings problems">
      <ul>
        {info.settings.issues.map((issue) => (
          <li key={`${issue.field ?? ""}:${issue.message}`}>{issue.message}</li>
        ))}
      </ul>
      <button type="button" className="link-button" onClick={onOpen}>
        {choose ? "Choose Main File…" : "Compile Settings…"}
      </button>
    </section>
  );
}

/** "chapter 1" for top-level paths, "chapters/chapter 1" otherwise: where something is going. */
const folderLabel = (folder: string) => (folder === "" ? "the project folder" : folder);

export function Workspace() {
  const platform = usePlatform();
  const [state, setState] = useState<LoadState>({ status: "loading" });
  const [generation, setGeneration] = useState(0);
  const [activePath, setActivePath] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [toolchain, setToolchain] = useState<ToolchainState>(null);
  /** The toolchain is being detected again; `toolchain` is the last result until then. */
  const [checkingToolchain, setCheckingToolchain] = useState(false);
  /** Bumped to detect the toolchain again: its problems depend on the project's settings. */
  const [toolchainCheck, setToolchainCheck] = useState(0);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  /** Another project is opening: edits and file operations wait until it is loaded. */
  const [switching, setSwitching] = useState(false);
  const treeRef = useRef<TreeHandle>(null);
  /** Counts finished renames, moves and trashes, so reads that straddle one can be dropped. */
  const moves = useRef(0);
  /** Counts project switches, so replies about the previous project can be dropped. */
  const project = useRef(0);
  /** Counts workspace infos taken in, so an older reply never replaces a newer one. */
  const infos = useRef(0);
  /** The last of the operations on the settings file, which run one at a time; see `inSettingsTurn`. */
  const settingsQueue = useRef<Promise<unknown>>(Promise.resolve());
  /** How many of them have not finished. */
  const settingsTurns = useRef(0);
  /** Counts dialogs closed, so work started from one can tell it was cancelled. */
  const dialogs = useRef(0);
  /** Counts file opens, so only the latest one shows its file. */
  const opening = useRef(0);
  const editorRef = useRef<EditorHandle>(null);
  const tabsRef = useRef<TabsHandle>(null);
  const pdfRef = useRef<PdfHandle>(null);
  /** Mirrors `switching` for saves that wait their turn: none may start once a switch begins. */
  const switchingRef = useRef(false);
  // The latest load, PDF progress and active file, for code outside React's render (QA).
  const live = useRef<{ load: LoadState; pdf: PdfProgress; activePath: string | null }>({
    load: state,
    pdf: { status: "loading" },
    activePath: null,
  });
  const storage = useLayoutStorage();
  const layout = useDefaultLayout({ id: "pendulum.workspace.v2", panelIds: ["files", "editor", "preview"], storage });
  const tree = useProjectTree(platform, generation);

  const commands = useRef<FileCommands>({ modal: false, save() {}, saveAll() {}, closeTab() {}, cycleTab() {} });
  useWorkspaceKeys(treeRef, tabsRef, editorRef, pdfRef, commands);
  useEffect(() => {
    switchingRef.current = switching;
  }, [switching]);

  // WebKit pauses animation frames, and with them pdf.js rendering, while the window is hidden or
  // fully covered. Measurement runs log visibility so a stalled run can be told apart from a hang.
  useEffect(() => {
    if (platform.diagnostics === "off") return;
    const report = () =>
      void platform
        .reportDiagnostics("visibility", { hidden: document.visibilityState === "hidden" ? 1 : 0 })
        .catch(() => {});
    report(); // the starting state too: a window can open hidden
    document.addEventListener("visibilitychange", report);
    return () => document.removeEventListener("visibilitychange", report);
  }, [platform]);

  useEffect(() => {
    let cancelled = false;
    const settle = (next: LoadState) => {
      if (cancelled) return;
      setSwitching(false);
      live.current.load = next;
      if (next.status === "ready") {
        const { pdf, source } = next.loaded;
        live.current.pdf = pdf.status === "loaded" ? { status: "loading" } : pdf;
        live.current.activePath = source?.path ?? null;
        setActivePath(source?.path ?? null);
        setSelected(source?.path ?? null);
        const { sourceError } = next.loaded;
        setNotice(sourceError ? { tone: "error", text: sourceError } : null);
      } else if (next.status === "error") {
        live.current.pdf = { status: "error", message: next.message };
      }
      setState(next);
    };
    live.current = { load: { status: "loading" }, pdf: { status: "loading" }, activePath: null };
    loadWorkspace(platform).then(
      (loaded) => settle({ status: "ready", loaded }),
      (error: unknown) => settle({ status: "error", message: message(error) }),
    );
    return () => {
      cancelled = true;
    };
  }, [platform, generation]);

  useEffect(() => {
    let cancelled = false;
    const settle = (result: ToolchainState) => {
      if (cancelled) return;
      setToolchain(result);
      setCheckingToolchain(false);
    };
    platform.detectToolchain().then(settle, () => settle("error"));
    return () => {
      cancelled = true;
    };
  }, [platform, generation, toolchainCheck]);

  const loaded = state.status === "ready" ? state.loaded : null;

  const activate = useCallback((path: string | null) => {
    live.current.activePath = path;
    setActivePath(path);
  }, []);

  /** Replace the loaded workspace in place (same documents), keeping QA's view in step. */
  const patchLoaded = useCallback((patch: (loaded: Loaded) => Loaded) => {
    setState((prev) => {
      if (prev.status !== "ready") return prev;
      const next: LoadState = { status: "ready", loaded: patch(prev.loaded) };
      live.current.load = next;
      return next;
    });
  }, []);

  /** Detect the toolchain again. The last result stays until the new one is in. */
  const recheckToolchain = useCallback(() => {
    setCheckingToolchain(true);
    setToolchainCheck((n) => n + 1);
  }, []);

  /**
   * Take in what the core says the workspace is now. Reload the PDF if the main file changed, and
   * check the toolchain again if what the project needs from it did.
   */
  const applyInfo = useCallback(
    (info: WorkspaceInfo) => {
      infos.current++;
      const current = live.current.load.status === "ready" ? live.current.load.loaded : null;
      patchLoaded((l) => ({ ...l, info }));
      const before = current?.info.settings;
      if (before && (before.engine !== info.settings.engine || before.bibliography !== info.settings.bibliography)) {
        recheckToolchain();
      }
      if (current && current.info.pdfFile !== info.pdfFile) {
        const at = project.current;
        live.current.pdf = { status: "loading" };
        void readPdf(platform, info.pdfFile).then((pdf) => {
          if (project.current !== at) return;
          if (pdf.status !== "loaded") live.current.pdf = pdf;
          patchLoaded((l) => (l.info.pdfFile === info.pdfFile ? { ...l, pdf } : l));
        });
      }
    },
    [platform, patchLoaded, recheckToolchain],
  );

  /** The open documents now, whatever was on screen when the caller was made. */
  const openDocuments = useCallback(
    () => (live.current.load.status === "ready" ? live.current.load.loaded.documents : null),
    [],
  );

  /** Where the settings file really is: elsewhere in the project when `pendulum.json` is a link. */
  const settingsPath = useCallback(
    () => (live.current.load.status === "ready" ? live.current.load.loaded.info.settings.file : SETTINGS_FILE),
    [],
  );

  /** Stop showing `path`; the tab after it (or else before it) is shown if it was the current one. */
  const dropTab = useCallback(
    (path: string) => {
      const documents = openDocuments();
      if (!documents?.has(path)) return;
      const order = documents.paths();
      const i = order.indexOf(path);
      documents.close(path);
      if (live.current.activePath === path) activate(order[i + 1] ?? order[i - 1] ?? null);
    },
    [openDocuments, activate],
  );

  /**
   * Run `work` once every earlier operation on the settings file is done. The editor and the core
   * both write that file, so opening it, saving it, changing settings, moving files and reloading
   * its tab all take turns: none can act on text another is replacing. `work` must not wait for
   * another turn.
   */
  const inSettingsTurn: TakeTurn = useCallback((work) => {
    settingsTurns.current++;
    const turn = settingsQueue.current.then(work);
    const finished = () => void settingsTurns.current--;
    settingsQueue.current = turn.then(finished, finished);
    return turn;
  }, []);

  const settingsUnsaved = useCallback(() => {
    const documents = openDocuments();
    return !!documents?.has(settingsPath()) && documents.isDirty(settingsPath());
  }, [openDocuments, settingsPath]);

  /** Keep an open settings file from being edited while it is written elsewhere. Returns the unlock. */
  const lockSettingsTab = useCallback(() => {
    const documents = openDocuments();
    return documents?.has(settingsPath()) && !settingsUnsaved() ? documents.lock(settingsPath()) : () => {};
  }, [openDocuments, settingsUnsaved, settingsPath]);

  /**
   * Bring an open settings file in step with the disk, so saving its tab later can't put old
   * settings back. Unsaved changes are kept, with a warning if the file changed under them. A tab
   * that can't be read again closes rather than keep text that may be out of date. Runs in a
   * settings turn. It goes on while another project is being chosen: that can still be cancelled,
   * and if it isn't, these documents are dropped anyway.
   */
  const syncSettingsTab = useCallback(async () => {
    const documents = openDocuments();
    const path = settingsPath();
    if (!documents?.has(path)) return;
    const at = project.current;
    const gone = () => project.current !== at || !documents.has(path);
    const unlock = lockSettingsTab();
    try {
      const { text } = await platform.readText(path);
      if (gone()) return;
      if (!documents.reload(path, text)) {
        const text = `${SETTINGS_FILE} changed on disk while its tab has unsaved changes. Saving the tab replaces what is on disk.`;
        setNotice({ tone: "error", text });
      }
    } catch (error) {
      if (gone() || settingsUnsaved()) return;
      dropTab(path);
      setNotice({ tone: "error", text: `${SETTINGS_FILE} was closed because it could not be read again: ${message(error)}` });
    } finally {
      unlock();
    }
  }, [platform, openDocuments, settingsPath, settingsUnsaved, lockSettingsTab, dropTab]);

  /** Read the settings again, e.g. after their file was edited, into the workspace and its tab. */
  const refreshInfo = useCallback(() => {
    const at = project.current;
    const gone = () => project.current !== at;
    return inSettingsTurn(async () => {
      try {
        for (;;) {
          if (gone()) return;
          const seen = infos.current;
          const info = await platform.openWorkspace();
          if (gone()) return;
          // Another reply came in meanwhile, and which is newer can't be told: ask again.
          if (infos.current !== seen) continue;
          applyInfo(info);
          break;
        }
        await syncSettingsTab();
      } catch (error) {
        if (gone()) return;
        setNotice({ tone: "error", text: `The project settings could not be read again: ${message(error)}` });
      }
    });
  }, [platform, applyInfo, inSettingsTurn, syncSettingsTab]);

  /** Save one open file through `write`. Saving the settings file puts its settings into effect. */
  const saveDocument = useCallback(
    async (documents: Documents, path: string, write: WriteText) => {
      if (path !== settingsPath()) return documents.save(path, write);
      const saved = await documents.save(path, write, inSettingsTurn);
      void refreshInfo();
      return saved;
    },
    [inSettingsTurn, refreshInfo, settingsPath],
  );

  const onPdfReady = useCallback(
    (pdf: PdfTimings) => {
      live.current.pdf = { status: "ready" };
      if (platform.diagnostics === "off" || !loaded?.source) return;
      const source = loaded.source;
      void import("../diagnostics/run").then(({ runDiagnostics }) =>
        runDiagnostics(platform, { load: loaded.timings, pdf, source, info: loaded.info, editorRef, pdfRef }),
      );
    },
    [platform, loaded],
  );
  const onPdfError = useCallback((message: string) => {
    live.current.pdf = { status: "error", message };
  }, []);

  const qaTarget = useCallback(
    () =>
      workspaceQaTarget({
        platform,
        live,
        editor: editorRef,
        pdf: pdfRef,
        activate,
        save: async (path) => {
          const documents = openDocuments();
          return !!documents && saveDocument(documents, path, (at, text) => platform.writeText(at, text));
        },
        reload: () => {
          project.current++;
          live.current = { load: { status: "loading" }, pdf: { status: "loading" }, activePath: null };
          setGeneration((g) => g + 1);
        },
      }),
    [platform, openDocuments, saveDocument, activate],
  );
  useQaBridge(platform, qaTarget);

  const documents = loaded?.documents ?? null;
  const { paths: openPaths, dirty } = useOpenFiles(documents);
  /** Open files with unsaved changes, optionally only those at or under `within`. */
  const unsaved = (within?: string) =>
    documents ? documents.paths().filter((p) => documents.isDirty(p) && (within === undefined || isWithin(p, within))) : [];

  /**
   * Change the shared settings through the core, keeping an open tab of the file in step. Refused
   * while that tab has unsaved changes, since saving either one would undo the other. Says `saved`
   * once written. Resolves `false` if another project was opened meanwhile.
   */
  const writeSettings = (update: SettingsUpdate, saved: string): Promise<boolean> => {
    const at = project.current;
    return inSettingsTurn(async () => {
      if (project.current !== at) return false;
      if (switchingRef.current) throw new Error(SWITCHING);
      if (settingsUnsaved()) throw new Error(SETTINGS_UNSAVED);
      const unlock = lockSettingsTab();
      try {
        const info = await platform.updateSettings(update);
        if (project.current !== at) return false;
        applyInfo(info);
        setNotice({ tone: "info", text: saved });
        await syncSettingsTab();
        return project.current === at;
      } finally {
        unlock();
      }
    });
  };

  const closeDialog = () => {
    dialogs.current++;
    setDialog(null);
    setDialogError(null);
    setBusy(false);
  };

  const openFile = async (path: string) => {
    if (!documents) return;
    const ticket = ++opening.current;
    if (!documents.has(path)) {
      const before = { moves: moves.current, project: project.current };
      // Another file was chosen since (only the latest choice shows), the project changed, or a
      // rename, move or trash finished while reading, so `path` may name something else now.
      const stale = () => opening.current !== ticket || project.current !== before.project;
      /**
       * Read the file and open it under its canonical path, the same for every alias of it (a link,
       * say), so it only ever has one buffer. Resolves that path, or `null` when out of date.
       */
      const load = async (inTurn: boolean) => {
        const file = await platform.readText(path);
        if (stale() || moves.current !== before.moves || openDocuments() !== documents) return null;
        // An alias of the settings file, read out of turn: its text may be about to change.
        if (file.path === settingsPath() && !inTurn) return file.path;
        if (!documents.has(file.path)) documents.open(file.path, createEditorState(file.path, file.text));
        return file.path;
      };
      const loadInTurn = () => inSettingsTurn(() => load(true));
      try {
        const known = path === SETTINGS_FILE || path === settingsPath();
        let opened = await (known ? loadInTurn() : load(false));
        if (opened !== null && !documents.has(opened)) opened = await loadInTurn();
        if (opened === null) return;
        path = opened;
      } catch (error) {
        if (stale()) return;
        const why =
          error instanceof PlatformError && error.code === "notText"
            ? "it isn't a text file"
            : error instanceof PlatformError && error.code === "fileTooLarge"
              ? "it is too large for the editor"
              : message(error);
        setNotice({ tone: "error", text: `${nameOf(path)} can't be opened in the editor: ${why}.` });
        return;
      }
    }
    activate(path);
  };

  /**
   * Run a structure change. On success, take in the new workspace info and close the dialog. On
   * failure, show why in the dialog (so the name can be corrected), or through `failed`. Either way
   * the tree is read again, so it shows what is on disk.
   */
  const change = async (
    work: () => Promise<WorkspaceInfo>,
    done: (info: WorkspaceInfo) => void,
    failed?: (text: string) => void,
  ) => {
    setBusy(true);
    const at = project.current;
    try {
      const info = await work();
      if (project.current !== at) return; // about the previous project
      applyInfo(info);
      done(info);
      closeDialog();
    } catch (error) {
      if (project.current !== at) return;
      if (failed) {
        closeDialog();
        failed(message(error));
      } else {
        setBusy(false);
        setDialogError(message(error));
      }
    } finally {
      if (project.current === at) void tree.refresh();
    }
  };

  /** `change` for work that may write, move or remove the settings file. */
  const changeInSettingsTurn: typeof change = (work, done, failed) => {
    const at = project.current;
    setBusy(true);
    return inSettingsTurn(async () => {
      if (project.current !== at) return;
      const unlock = lockSettingsTab();
      try {
        await change(
          async () => {
            if (switchingRef.current) throw new Error(SWITCHING);
            return work();
          },
          done,
          failed,
        );
        await syncSettingsTab();
      } finally {
        unlock();
      }
    });
  };

  const create = (type: "file" | "folder", folder: string, name: string) => {
    const path = joinPath(folder, name);
    void change(
      () => (type === "file" ? platform.createFile(path) : platform.createFolder(path)),
      () => {
        if (folder !== "") tree.expand(folder);
        tree.reveal(path);
        setSelected(path);
        setNotice({ tone: "info", text: `Created ${path}.` });
        if (type === "file") void openFile(path);
      },
    );
  };

  const move = (from: string, to: string) => {
    if (to === from) return closeDialog();
    void changeInSettingsTurn(
      () => {
        // Moving the main file updates its name in the settings file.
        const main = live.current.load.status === "ready" ? live.current.load.loaded.info.settings.mainFile : null;
        if (main && isWithin(main, from) && settingsUnsaved()) throw new Error(SETTINGS_UNSAVED);
        return platform.moveEntry(from, to);
      },
      () => {
        moves.current++;
        documents?.rename(from, to, relabelEditorState);
        // The active file now, not when the move started: a file may have opened meanwhile.
        const active = live.current.activePath;
        if (active !== null && isWithin(active, from)) activate(rebase(active, from, to));
        tree.moved(from, to);
        tree.reveal(to);
        setSelected(to);
        const renamed = parentOf(from) === parentOf(to);
        setNotice({ tone: "info", text: renamed ? `Renamed ${nameOf(from)} to ${nameOf(to)}.` : `Moved ${from} to ${to}.` });
      },
    );
  };

  const trash = (path: string) => {
    void changeInSettingsTurn(
      () => platform.trashEntry(path),
      () => {
        moves.current++;
        documents?.close(path);
        const active = live.current.activePath;
        if (active !== null && isWithin(active, path)) activate(null);
        setSelected(parentOf(path) || null);
        setNotice({ tone: "info", text: `Moved ${path} to the Trash. You can restore it from there.` });
      },
      (text) => setNotice({ tone: "error", text }),
    );
  };

  const setMain = (path: string) => {
    const at = project.current;
    writeSettings({ mainFile: path, engine: null, bibliography: null }, `${path} is now the main file.`).catch(
      (error: unknown) =>
        project.current === at &&
        setNotice({ tone: "error", text: `The main file could not be set: ${message(error)}` }),
    );
  };

  const saveCompileSettings = (update: SettingsUpdate) => {
    const at = project.current;
    setBusy(true);
    setDialogError(null);
    writeSettings(update, "Compile settings saved.").then(
      (done) => done && closeDialog(),
      (error: unknown) => {
        if (project.current !== at) return;
        setBusy(false);
        setDialogError(`The settings could not be saved: ${message(error)}`);
      },
    );
  };

  const setBuildTrust = (trusted: boolean) => {
    const at = project.current;
    const from = dialogs.current;
    // The dialog this was chosen in is still the one open.
    const here = () => project.current === at && dialogs.current === from;
    setBusy(true);
    setDialogError(null);
    platform.setBuildTrust(trusted).then(
      (info) => {
        if (project.current === at) applyInfo(info);
        if (here()) setBusy(false);
      },
      (error: unknown) => {
        if (!here()) return;
        setBusy(false);
        setDialogError(`Build trust could not be changed: ${message(error)}`);
      },
    );
  };

  /** Check Again: both the settings file and the installation may have been fixed since. */
  const checkAgain = () => {
    setDialogError(null);
    void refreshInfo();
    recheckToolchain();
  };

  const openCompileSettings = () => {
    setDialogError(null);
    setDialog({ kind: "compile" });
  };

  const onCommand = (command: TreeCommand, path: string | null, kind?: EntryKind) => {
    setNotice(null);
    switch (command) {
      case "open":
        if (path) void openFile(path);
        return;
      case "newFile":
      case "newFolder":
        setDialog({ kind: "create", type: command === "newFile" ? "file" : "folder", folder: path ?? "" });
        return;
      case "rename":
        if (path && kind) setDialog({ kind: "move", path, entry: kind });
        return;
      case "trash":
        if (path && kind) setDialog({ kind: "trash", path, entry: kind, unsaved: unsaved(path) });
        return;
      case "setMain":
        if (path) setMain(path);
        return;
      case "refresh":
        void tree.refresh();
        return;
    }
  };

  /** Ask before a project switch drops unsaved changes. */
  const confirmSwitch = (run: () => void) => {
    const changed = unsaved();
    if (changed.length === 0) run();
    else setDialog({ kind: "discard", unsaved: changed, run });
  };
  const onProjectOpened = useCallback(() => {
    project.current++;
    setNotice(null);
    live.current = { load: { status: "loading" }, pdf: { status: "loading" }, activePath: null };
    setGeneration((g) => g + 1);
  }, []);
  const onProjectError = useCallback((text: string) => setNotice({ tone: "error", text }), []);

  /**
   * Save `paths` and say how it went in the status bar: only what was written is called saved. A
   * file whose write fails keeps its text and its unsaved mark, and so do changes made after the
   * text was handed to be written. Resolves whether every file was written.
   */
  const saveFiles = async (paths: string[]): Promise<boolean> => {
    if (paths.length === 0) return true;
    if (!documents) return false;
    if (switchingRef.current) {
      setNotice({ tone: "error", text: "Nothing was saved, because another project is opening." });
      return false;
    }
    const at = project.current;
    // Saves wait their turn per file; one whose turn comes after a project switch began must not
    // write, since the same relative path may now name a file in the other project.
    const write = (path: string, text: string) =>
      project.current !== at || switchingRef.current
        ? Promise.reject(new Error(SWITCHING))
        : platform.writeText(path, text);
    const results = await Promise.allSettled(paths.map((path) => saveDocument(documents, path, write)));
    if (project.current !== at) return false;
    const label = (path: string) => (paths.length === 1 ? nameOf(path) : path);
    const failed: string[] = [];
    const skipped: string[] = [];
    const written: string[] = [];
    results.forEach((result, i) => {
      const path = paths[i]!;
      if (result.status === "rejected") failed.push(`${label(path)} wasn't saved: ${message(result.reason)}.`);
      else (result.value ? written : skipped).push(path);
    });
    const text = [
      ...failed,
      failed.length > 0 ? "Your changes are still in the editor." : "",
      ...skipped.map((path) => `${label(path)} was closed before it was saved.`),
    ];
    if (failed.length === 0 && written.length > 0) {
      text.push(written.length === 1 ? `Saved ${nameOf(written[0]!)}.` : `Saved ${written.length} files.`);
      const newer = written.filter((path) => documents.has(path) && documents.isDirty(path));
      if (newer.length > 0) text.push(`Changes made to ${newer.map(label).join(", ")} since then aren't saved yet.`);
    }
    setNotice({ tone: failed.length > 0 ? "error" : "info", text: text.filter(Boolean).join(" ") });
    return written.length === paths.length;
  };

  /** Close a tab, asking first when its file has unsaved changes. */
  const closeTab = (path: string) => {
    if (!documents?.has(path) || switchingRef.current) return;
    if (documents.isDirty(path)) setDialog({ kind: "close", path });
    else dropTab(path);
  };

  const saveAndClose = async (path: string) => {
    setBusy(true);
    const dialogAt = dialogs.current;
    const saved = await saveFiles([path]);
    if (dialogs.current !== dialogAt) return; // cancelled while saving: the file stays open
    closeDialog();
    // Changes made while it was being written are only in the editor.
    if (saved && documents?.has(path) && !documents.isDirty(path)) dropTab(path);
  };

  // Quitting the app or closing its window. What is open now, not when this was rendered.
  const closingWork = useRef<ClosingWork>({ settling: () => null, unsaved: () => [], save: async () => true, failed() {} });
  useLayoutEffect(() => {
    closingWork.current = {
      settling: () => {
        const saves = documents?.settling() ?? null;
        if (settingsTurns.current === 0) return saves;
        return Promise.all([saves, settingsQueue.current]).then(() => {});
      },
      unsaved: () => unsaved(),
      save: saveFiles,
      failed: (error) => setNotice({ tone: "error", text: `Pendulum could not be closed: ${message(error)}` }),
    };
  });
  const quit = useClosing(platform, closingWork);

  const shownPath = loaded && activePath && loaded.documents.has(activePath) ? activePath : null;
  // The shortcuts act on what is shown now.
  useLayoutEffect(() => {
    commands.current = {
      modal: dialog !== null || quit.closing !== null,
      save: () => void (shownPath && documents?.isDirty(shownPath) && saveFiles([shownPath])),
      saveAll: () => void saveFiles(unsaved()),
      closeTab: () => shownPath && closeTab(shownPath),
      cycleTab: (step) => {
        if (shownPath === null || openPaths.length < 2) return;
        const i = openPaths.indexOf(shownPath);
        activate(openPaths[(i + step + openPaths.length) % openPaths.length]!);
      },
    };
  });
  return (
    <div className="app">
      <header className="app-header">
        <h1 className="app-title" title={loaded?.info.location}>
          {loaded?.info.name ?? "Pendulum"}
        </h1>
        <div className="app-header-actions">
          <ProjectMenu
            platform={platform}
            location={loaded?.info.location ?? null}
            switching={switching}
            confirmSwitch={confirmSwitch}
            onSwitching={setSwitching}
            onOpened={onProjectOpened}
            onError={onProjectError}
          />
          <ToolchainBadge status={checkingToolchain ? null : toolchain} onOpen={openCompileSettings} />
        </div>
      </header>
      {loaded && <SettingsIssues info={loaded.info} onOpen={openCompileSettings} />}
      {/* While another project opens, these files are about to close: take no edits or changes. */}
      <main className="workspace" inert={switching} aria-busy={switching}>
        {state.status === "loading" && (
          <p className="pane-message" role="status">
            Opening the workspace…
          </p>
        )}
        {state.status === "error" && (
          <p className="pane-message" role="alert">
            The workspace could not be opened: {state.message}
          </p>
        )}
        {loaded && (
          <Group
            orientation="horizontal"
            className="panes"
            defaultLayout={layout.defaultLayout}
            onLayoutChanged={layout.onLayoutChanged}
          >
            <Panel id="files" minSize="12%" defaultSize="20%">
              <FileTree
                ref={treeRef}
                tree={tree}
                projectName={loaded.info.name}
                selected={selected}
                onSelect={setSelected}
                activePath={shownPath}
                mainFile={loaded.info.mainFile}
                dirty={dirty}
                onCommand={onCommand}
              />
            </Panel>
            <Separator className="divider" aria-label="Resize files and editor" />
            <Panel id="editor" minSize="20%" defaultSize="40%">
              {shownPath ? (
                <EditorPane
                  ref={editorRef}
                  documents={loaded.documents}
                  path={shownPath}
                  dirty={dirty.has(shownPath)}
                  readOnly={switching}
                  tabId={tabId(openPaths.indexOf(shownPath))}
                  tabs={
                    <EditorTabs
                      ref={tabsRef}
                      paths={openPaths}
                      active={shownPath}
                      dirty={dirty}
                      onSelect={activate}
                      onClose={closeTab}
                    />
                  }
                  actions={
                    <>
                      <button
                        type="button"
                        className="icon-button"
                        title={`Save (${modLabel}S)`}
                        disabled={!dirty.has(shownPath) || switching}
                        onClick={() => void saveFiles([shownPath])}
                      >
                        Save
                      </button>
                      <button
                        type="button"
                        className="icon-button"
                        title={`Save All (${modLabel}${isMac ? "⌥" : "Alt+"}S)`}
                        disabled={dirty.size === 0 || switching}
                        onClick={() => void saveFiles(unsaved())}
                      >
                        Save All
                      </button>
                    </>
                  }
                />
              ) : (
                <NoFileOpen />
              )}
            </Panel>
            <Separator className="divider" aria-label="Resize editor and preview" />
            <Panel id="preview" minSize="20%" defaultSize="40%">
              {loaded.pdf.status === "loaded" && loaded.info.pdfFile ? (
                <PdfPane
                  ref={pdfRef}
                  name={loaded.info.pdfFile}
                  data={loaded.pdf.data}
                  onReady={onPdfReady}
                  onError={onPdfError}
                />
              ) : (
                <PdfUnavailable
                  name={loaded.info.pdfFile}
                  pdf={loaded.pdf.status === "loaded" ? { status: "missing", message: "" } : loaded.pdf}
                />
              )}
            </Panel>
          </Group>
        )}
      </main>
      <footer className="status-bar">
        {notice && (
          <p className={`notice notice-${notice.tone}`} role={notice.tone === "error" ? "alert" : "status"}>
            <span>{notice.text}</span>
            <button type="button" className="link-button" aria-label="Dismiss message" onClick={() => setNotice(null)}>
              ×
            </button>
          </p>
        )}
      </footer>
      {dialog?.kind === "create" && (
        <PathDialog
          title={dialog.type === "file" ? "New File" : "New Folder"}
          label={dialog.type === "file" ? "File name" : "Folder name"}
          hint={`In ${folderLabel(dialog.folder)}.`}
          initial={dialog.type === "file" ? "untitled.tex" : "untitled folder"}
          submitLabel="Create"
          error={dialogError}
          busy={busy}
          onSubmit={(name) => create(dialog.type, dialog.folder, name)}
          onCancel={closeDialog}
        />
      )}
      {dialog?.kind === "move" && (
        <PathDialog
          title={`Rename or Move ${nameOf(dialog.path)}`}
          label="New path in the project"
          hint="Change the name to rename it, or the folders before it to move it (e.g. chapters/intro.tex)."
          initial={dialog.path}
          submitLabel={dialog.entry === "folder" ? "Rename or Move Folder" : "Rename or Move"}
          error={dialogError}
          busy={busy}
          onSubmit={(to) => move(dialog.path, to.replace(/^\/+|\/+$/g, ""))}
          onCancel={closeDialog}
        />
      )}
      {dialog?.kind === "trash" && (
        <ConfirmDialog
          title={`Move ${nameOf(dialog.path)} to the Trash?`}
          confirmLabel="Move to Trash"
          busy={busy}
          onConfirm={() => trash(dialog.path)}
          onCancel={closeDialog}
        >
          <p>
            {dialog.entry === "folder"
              ? `The folder ${dialog.path} and everything in it will be moved to the Trash.`
              : `${dialog.path} will be moved to the Trash.`}{" "}
            You can restore it from there.
          </p>
          {dialog.unsaved.length > 0 && (
            <p className="dialog-warning">
              Unsaved changes in {dialog.unsaved.join(", ")} will be lost.
            </p>
          )}
        </ConfirmDialog>
      )}
      {dialog?.kind === "compile" && loaded && (
        <CompileSettingsDialog
          info={loaded.info}
          toolchain={toolchain}
          checking={checkingToolchain}
          busy={busy}
          error={dialogError}
          onSave={saveCompileSettings}
          onTrust={setBuildTrust}
          onRecheck={checkAgain}
          onCancel={closeDialog}
        />
      )}
      {dialog?.kind === "close" && (
        <SaveChangesDialog
          title={`Save changes to ${nameOf(dialog.path)}?`}
          busy={busy}
          onSave={() => void saveAndClose(dialog.path)}
          onDiscard={() => {
            closeDialog();
            dropTab(dialog.path);
          }}
          onCancel={closeDialog}
        >
          <p>Your changes will be lost if you close {nameOf(dialog.path)} without saving.</p>
        </SaveChangesDialog>
      )}
      {dialog?.kind === "discard" && (
        <ConfirmDialog
          title="Discard unsaved changes?"
          confirmLabel="Discard and Open"
          onConfirm={() => {
            const { run } = dialog;
            closeDialog();
            run();
          }}
          onCancel={closeDialog}
        >
          <p>Opening another project closes this one. Unsaved changes in {dialog.unsaved.join(", ")} will be lost.</p>
        </ConfirmDialog>
      )}
      {quit.closing && (
        <ClosingDialog
          closing={quit.closing}
          onSave={() => void quit.save()}
          onDiscard={() => void quit.discard()}
          onCancel={quit.cancel}
        />
      )}
    </div>
  );
}
