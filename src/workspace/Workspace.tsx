import { type RefObject, useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import {
  type EntryKind,
  fileProblem,
  type PdfPlace,
  type Platform,
  PlatformError,
  type ProjectChanges,
  type ProjectPlatform,
  type QaRecoverAction,
  type Recovery,
  type SettingsUpdate,
  type SourcePlace,
  type TextFile,
  usePlatform,
  type WorkspaceInfo,
} from "../platform";
import type { QaTarget } from "../qa/bridge";
import { type AutoCompile, keepAutoCompile, readAutoCompile } from "./autoCompile";
import { Autosave, AUTOSAVE_TIMINGS, type AutosaveTimings } from "./autosave";
import { BuildControls, BuildLogDialog, BuildMessage } from "./BuildControls";
import { Builds } from "./builds";
import { CompileSettingsDialog, ToolchainBadge } from "./CompileSettings";
import { ClosingDialog, ConfirmDialog, PathDialog, SaveChangesDialog } from "./dialogs";
import { Documents, NO_OPEN_FILES, type OnDisk, type OpenFiles, type TakeTurn, type WriteText } from "./documents";
import { createEditorState, EditorPane, type EditorHandle, relabelEditorState } from "./EditorPane";
import { EditorTabs, tabId, type TabsHandle } from "./EditorTabs";
import { hasMod, isMac, modLabel } from "./keys";
import type { PdfPoint } from "./pdf/viewer";
import { PdfPane, type PdfHandle, type PdfTimings } from "./PdfPane";
import { ProjectMenu } from "./ProjectMenu";
import { workspaceQaTarget } from "./qaTarget";
import { ProjectSession } from "./session";
import { endOfChange } from "./compare";
import { ConflictDialog, Conflicts, countOf, type RecoverStep, RecoveryDialog, type Resolution } from "./recovery";
import { FileTree, type TreeCommand, type TreeHandle } from "./tree/FileTree";
import { isWithin, joinPath, nameOf, parentOf, rebase } from "./tree/paths";
import { useProjectTree } from "./tree/useProjectTree";
import { type ClosingWork, useClosing } from "./useClosing";
import { EVERYTHING, useDiskChanges } from "./useDiskChanges";
import { useToolchain } from "./useToolchain";

export interface LoadTimings {
  workspaceMs: number;
  sourceMs: number;
  pdfMs: number;
}

/** The compiled PDF as loaded: its bytes, or why there are none to show. */
export type PdfSource =
  /**
   * `document`: what it is a version of. `build`: the number of the build that made it; `null` when it was in
   * the project already. `file`: its name. `problem`: why there is no newer one, when that couldn't be read.
   */
  | { status: "loaded"; document: string; data: Uint8Array; build: number | null; file: string; problem: string | null }
 | { status: "missing" | "error"; message: string };

export interface Loaded {
  session: ProjectSession;
  info: WorkspaceInfo;
  /** The main file as first opened, or `null` when there is none or it couldn't be read. */
  source: TextFile | null;
  /** Why the main file couldn't be opened, if it couldn't. */
  sourceError: string | null;
  pdf: PdfSource;
  timings: LoadTimings;
  documents: Documents;
  builds: Builds;
  /** What an interrupted session left behind, until it is settled. */
  recovery: Recovery;
}

type LoadState = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; loaded: Loaded };

/**
 * How far the PDF preview got with the PDF it should show, which build `build` made: `ready` once the pages
 * in view are on screen. After an error the one before it can still be there. `data`: the PDF, once it is read.
 */
export interface PdfProgress {
  status: "loading" | "ready" | "missing" | "error";
  message: string | null;
  build: number | null;
  data: Uint8Array | null;
}
const NO_PDF_YET: PdfProgress = { status: "loading", message: null, build: null, data: null };
/** How far the preview is with what was read, or before that. */
const progressOf = (info: WorkspaceInfo, pdf: PdfSource | null = null): PdfProgress => ({
  status: pdf === null || pdf.status === "loaded" ? "loading" : pdf.status,
  message: pdf === null || pdf.status === "loaded" ? null : pdf.message,
  build: info.builtPdf?.build ?? null,
  data: pdf?.status === "loaded" ? pdf.data : null,
});

/** Names the document whose versions the preview shows: the main file's, as long as the project is open. */
const documentOf = ({ session, mainFile }: WorkspaceInfo) => JSON.stringify([session, mainFile]);

/** What recovering something did. `inPlace`: the file is where it was, with the edits in it. */
type Recovered = { inPlace: boolean; text: string };

/** A message for the status bar: what an operation did, or why it failed. */
type Notice = { tone: "info" | "error"; text: string };

/** Jumps between the source and the PDF. They resolve where they went, or `null` if nowhere. */
export interface JumpCommands {
  toPdf(path: string, line: number): Promise<PdfPlace | null>;
  toSource(point: PdfPoint): Promise<SourcePlace | null>;
}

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
  | { kind: "log" }
  | { kind: "conflict"; path: string }
  | { kind: "close"; path: string };

const NOTHING_TO_RECOVER: Recovery = { edits: [], stranded: [] };
const countRecovery = ({ edits, stranded }: Recovery) => edits.length + stranded.length;

/** What there is to recover, leaving out what `documents` itself keeps. Measurements never recover. */
async function readRecovery(platform: Platform, core: ProjectPlatform, documents: Documents): Promise<Recovery> {
  if (platform.diagnostics !== "off") return NOTHING_TO_RECOVER;
  const { edits, stranded } = await core.listRecovery();
  const own = new Set(documents.ids());
  return { edits: edits.filter(({ id }) => !own.has(id)), stranded };
}

async function timed<T>(work: Promise<T>): Promise<[T, number]> {
  const started = performance.now();
  const value = await work;
  return [value, performance.now() - started];
}

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

/** The last PDF the app made of the main file. Before there is one, what the project came with. */
async function readPdf(core: ProjectPlatform, info: WorkspaceInfo): Promise<PdfSource> {
  const { builtPdf, pdfFile } = info;
  if (pdfFile === null) return { status: "missing", message: "The project has no main file yet." };
  try {
    const data = await (builtPdf ? core.readBuiltPdf(builtPdf.build) : core.readPdf(pdfFile));
    return { status: "loaded", document: documentOf(info), data, build: builtPdf?.build ?? null, file: pdfFile, problem: null };
  } catch (error) {
    // The source still opens without a PDF; the preview says why there is none.
    return { status: fileProblem(error) === "missing" ? "missing" : "error", message: message(error) };
  }
}

/** The same path but for letter case and accents' encoding, which some disks don't tell apart. */
const sameName = (a: string, b: string) => a.normalize().toLowerCase() === b.normalize().toLowerCase();

/** The main file, or why it couldn't be read: the tree still opens either way. */
async function readSource(core: ProjectPlatform, path: string | null): Promise<TextFile | string | null> {
  if (path === null) return null;
  try {
    return await core.readText(path);
  } catch (error) {
    return `${path} could not be opened: ${message(error)}`;
  }
}

/** Load the open project. `begin` starts the session it is loaded in. */
async function loadWorkspace(platform: Platform, begin: (info: WorkspaceInfo) => ProjectSession): Promise<Loaded> {
  const [info, workspaceMs] = await timed(platform.openWorkspace());
  const session = begin(info);
  const documents = new Documents();
  const [[read, sourceMs], [pdf, pdfMs], recovery] = await Promise.all([
    timed(readSource(session.core, info.mainFile)),
    timed(readPdf(session.core, info)),
    // What there is may be what the window that has the project open is keeping right now.
    (info.readOnly ? Promise.resolve(NOTHING_TO_RECOVER) : readRecovery(platform, session.core, documents)).catch((error: unknown) => {
      console.error("What the last session left behind can't be listed:", error);
      return NOTHING_TO_RECOVER;
    }),
  ]);
  const source = typeof read === "string" ? null : read;
  const sourceError = typeof read === "string" ? read : null;
  if (source) documents.open(source.path, createEditorState(source.path, source.text), source.version);
  return { session, info, source, sourceError, pdf, timings: { workspaceMs, sourceMs, pdfMs }, documents, builds: new Builds(), recovery };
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
  compile(): void;
  /** From the preview, show the source of what is in the middle; from elsewhere, show the cursor's line in the PDF. */
  jump(): void;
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
 * - Mod+Enter compile, Mod+J jump between a place in the source and in the PDF.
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
      else if (plainMod && event.key === "Enter") run = () => commands.current.compile();
      else if (plainMod && letter === "j") run = () => commands.current.jump();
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
        ? "No PDF yet. Compile the project to see it here."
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

/** Says that the project is open in another window, which can change it. */
function ReadOnlyNotice({ busy, onClaim }: { busy: boolean; onClaim(): void }) {
  return (
    <section className="settings-issues" role="status" aria-label="Read-only project">
      <p>
        <strong>Read-only.</strong> This project is open in another Pendulum window. Close it there to edit it here.
      </p>
      <button type="button" className="link-button" disabled={busy} onClick={onClaim}>
        Edit Here
      </button>
    </section>
  );
}

function SettingsIssues({ info, disabled, onOpen }: { info: WorkspaceInfo; disabled: boolean; onOpen(): void }) {
  if (info.settings.issues.length === 0) return null;
  const choose = info.settings.mainFile === null && info.settings.mainCandidates.length > 0;
  return (
    <section className="settings-issues" aria-label="Project settings problems">
      <ul>
        {info.settings.issues.map((issue) => (
          <li key={`${issue.field ?? ""}:${issue.message}`}>{issue.message}</li>
        ))}
      </ul>
      <button type="button" className="link-button" disabled={disabled} onClick={onOpen}>
        {choose ? "Choose Main File…" : "Compile Settings…"}
      </button>
    </section>
  );
}

/** "chapter 1" for top-level paths, "chapters/chapter 1" otherwise: where something is going. */
const folderLabel = (folder: string) => (folder === "" ? "the project folder" : folder);

export function Workspace({ timings = AUTOSAVE_TIMINGS }: { timings?: AutosaveTimings }) {
  const platform = usePlatform();
  const [state, setState] = useState<LoadState>({ status: "loading" });
  const [generation, setGeneration] = useState(0);
  const [activePath, setActivePath] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  /** Another project is opening: edits and file operations wait until it is loaded. */
  const [switching, setSwitching] = useState(false);
  /** Counts the times files may have changed on disk, for what reads one by itself. */
  const [diskRevision, setDiskRevision] = useState(0);
  /** The same for what every running app shares. */
  const [sharedRevision, setSharedRevision] = useState(0);
  /** Asking to change a project that was open in another window. */
  const [claiming, setClaiming] = useState(false);
  /** The recovery dialog is on screen. */
  const [recovering, setRecovering] = useState(false);
  /** What the recovery dialog shows while its choices are being carried out: what was chosen from. */
  const [restoring, setRestoring] = useState<Recovery | null>(null);
  /** The recovery dialog's choices being carried out: quitting and switching wait for it. */
  const recoveryRun = useRef<Promise<ReadonlyMap<string, string>> | null>(null);
  const treeRef = useRef<TreeHandle>(null);
  /** Counts finished renames, moves and trashes, so reads that straddle one can be dropped. */
  const moves = useRef(0);
  /**
   * The open project's session, for work to compare with after each wait: replies about a project
   * that was left are dropped. `null` from the moment a project is left until the next is open.
   */
  const session = useRef<ProjectSession | null>(null);
  /** The last session opened, for what is rendered from it. */
  const [openSession, setOpenSession] = useState<ProjectSession | null>(null);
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
  /** Saves and keeps the open files' changes. `null` while loading, and in measurement runs. */
  const autosave = useRef<Autosave | null>(null);
  // The latest load, PDF progress and active file, for code outside React's render (QA).
  const live = useRef<{ load: LoadState; pdf: PdfProgress; activePath: string | null }>({
    load: state,
    pdf: NO_PDF_YET,
    activePath: null,
  });
  const storage = useLayoutStorage();
  const layout = useDefaultLayout({ id: "pendulum.workspace.v2", panelIds: ["files", "editor", "preview"], storage });
  const tree = useProjectTree(openSession);
  const { refresh: refreshTree } = tree;
  // Its problems depend on the project's settings, so changing those checks it again.
  const { recheck: recheckToolchain, ...toolchain } = useToolchain(openSession);
  const [autoCompile, setAutoCompile] = useState(() => readAutoCompile(storage));
  /** Counts reads of the PDF, so an older one never replaces a newer one. */
  const pdfLoads = useRef(0);
  /** Counts jumps between source and PDF, so only the latest one goes anywhere. */
  const jumps = useRef(0);
  /** What the last jump had to say, until the next one. */
  const jumpNotice = useRef<Notice | null>(null);
  /** The same, for QA commands and builds, which run outside of rendering. */
  const latestToolchain = useRef(toolchain);
  const latestAutoCompile = useRef(autoCompile);
  useEffect(() => {
    latestToolchain.current = toolchain;
    latestAutoCompile.current = autoCompile;
  });

  const commands = useRef<FileCommands>({ modal: false, save() {}, saveAll() {}, compile() {}, jump() {}, closeTab() {}, cycleTab() {} });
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
    let opened: ProjectSession | null = null;
    const begin = (info: WorkspaceInfo) => {
      const next = new ProjectSession(platform, info.session);
      if (cancelled) next.end();
      else {
        opened = session.current = next;
        setOpenSession(next);
      }
      return next;
    };
    const settle = (next: LoadState) => {
      if (cancelled || session.current !== opened) return;
      setSwitching(false);
      live.current.load = next;
      if (next.status === "ready") {
        const { pdf, source, info } = next.loaded;
        live.current.pdf = progressOf(info, pdf);
        live.current.activePath = source?.path ?? null;
        setActivePath(source?.path ?? null);
        setSelected(source?.path ?? null);
        const { sourceError } = next.loaded;
        setNotice(sourceError ? { tone: "error", text: sourceError } : null);
        setRecovering(countRecovery(next.loaded.recovery) > 0);
      } else if (next.status === "error") {
        live.current.pdf = { ...NO_PDF_YET, status: "error", message: next.message };
      }
      setState(next);
    };
    live.current = { load: { status: "loading" }, pdf: NO_PDF_YET, activePath: null };
    loadWorkspace(platform, begin).then(
      (loaded) => settle({ status: "ready", loaded }),
      (error: unknown) => settle({ status: "error", message: message(error) }),
    );
    return () => {
      cancelled = true;
      opened?.end();
      if (session.current === opened) session.current = null;
    };
  }, [platform, generation]);

  const loaded = state.status === "ready" ? state.loaded : null;

  /** Counts how often a file was shown, for noticing that the user went elsewhere. */
  const activations = useRef(0);
  const activate = useCallback((path: string | null) => {
    activations.current++;
    live.current.activePath = path;
    setActivePath(path);
  }, []);

  /** Replace the loaded workspace in place (same documents), keeping QA's view in step. */
  const patchLoaded = useCallback((patch: (loaded: Loaded) => Loaded) => {
    const current = live.current.load;
    if (current.status !== "ready") return;
    const next: LoadState = { status: "ready", loaded: patch(current.loaded) };
    live.current.load = next;
    setState((prev) => (prev.status === "ready" ? next : prev));
  }, []);

  /** Read the PDF again, or what it is now. If it can't be read, the one on screen stays. */
  const loadPdf = useCallback(
    async (at: ProjectSession) => {
      if (live.current.load.status !== "ready") return;
      const ticket = ++pdfLoads.current;
      const { info } = live.current.load.loaded;
      const pdf = await readPdf(at.core, info);
      if (session.current !== at || pdfLoads.current !== ticket) return;
      live.current.pdf = progressOf(info, pdf);
      patchLoaded((l) => {
        const keep = pdf.status !== "loaded" && l.pdf.status === "loaded" && l.pdf.document === documentOf(info);
        return { ...l, pdf: keep ? { ...l.pdf, problem: pdf.message } : pdf };
      });
    },
    [patchLoaded],
  );

  /** Tell the builds what they depend on now. It stays the same function, or a build under way would be lost. */
  const configureBuilds = useCallback(() => {
    if (live.current.load.status !== "ready") return;
    const { info, builds } = live.current.load.loaded;
    const { mainFile, engine, bibliography } = info.settings;
    const { result } = latestToolchain.current;
    const { enabled, idleMs } = latestAutoCompile.current;
    // Without LaTeX every one of them would fail. Compiling by hand says what is missing.
    const ready = result !== null && result !== "error" && result.issues.every(({ severity }) => severity !== "error");
    // Building saves the open files, so where they aren't saved by themselves it waits to be asked.
    const mayWrite = info.autosave && !info.readOnly;
    builds.configure({
      automatic: enabled && info.buildTrusted && mayWrite && ready && mainFile !== null,
      idleMs,
      settings: JSON.stringify([mainFile, engine, bibliography, info.buildTrusted]),
    });
  }, []);

  /**
   * Take in what the core says the workspace is now. Load the PDF if it is another one now, and
   * check the toolchain again if what the project needs from it did.
   */
  const applyInfo = useCallback(
    (info: WorkspaceInfo) => {
      infos.current++;
      const current = live.current.load.status === "ready" ? live.current.load.loaded : null;
      const built = current?.info.builtPdf;
      // It was on its way since before the last build ended.
      if (built && current.info.mainFile === info.mainFile && built.build > (info.builtPdf?.build ?? 0)) info = { ...info, builtPdf: built };
      patchLoaded((l) => ({ ...l, info }));
      const before = current?.info.settings;
      if (before && (before.engine !== info.settings.engine || before.bibliography !== info.settings.bibliography)) {
        recheckToolchain();
      }
      configureBuilds();
      const at = session.current;
      if (at && current && (documentOf(current.info) !== documentOf(info) || current.info.pdfFile !== info.pdfFile || built?.build !== info.builtPdf?.build)) {
        live.current.pdf = progressOf(info);
        void loadPdf(at);
      }
    },
    [patchLoaded, loadPdf, recheckToolchain, configureBuilds],
  );
  const loadedInfo = loaded?.info;
  useEffect(configureBuilds, [configureBuilds, loadedInfo, toolchain.result, autoCompile]);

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
    const at = session.current;
    if (!at || !documents?.has(path)) return;
    const gone = () => session.current !== at || !documents.has(path);
    const unlock = lockSettingsTab();
    try {
      const { text, version } = await at.core.readText(path);
      if (gone()) return;
      const known = documents.files().conflicts.has(path);
      if (!documents.reload(path, text, version) && !known) {
        const text = `${SETTINGS_FILE} changed on disk while its tab has unsaved changes. Choose which version to keep before saving it.`;
        setNotice({ tone: "error", text });
      }
    } catch (error) {
      if (gone()) return;
      if (settingsUnsaved()) {
        if (fileProblem(error) === "missing") documents.lost(path, "missing");
        return;
      }
      dropTab(path);
      setNotice({ tone: "error", text: `${SETTINGS_FILE} was closed because it could not be read again: ${message(error)}` });
    } finally {
      unlock();
    }
  }, [openDocuments, settingsPath, settingsUnsaved, lockSettingsTab, dropTab]);

  /** Read the settings again, e.g. after their file was edited, into the workspace and its tab. */
  const refreshInfo = useCallback(() => {
    const at = session.current;
    if (!at) return Promise.resolve();
    const gone = () => session.current !== at;
    return inSettingsTurn(async () => {
      try {
        for (;;) {
          if (gone()) return;
          const seen = infos.current;
          const info = await at.core.readInfo();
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
  }, [applyInfo, inSettingsTurn, syncSettingsTab]);

  /**
   * Something may have changed on disk: look, and bring what is on screen in step. An open file is told
   * by its version, so what this window wrote itself, and what was looked at before, is no news.
   */
  const reconcile = useCallback(
    async (changes: ProjectChanges) => {
      const at = session.current;
      const documents = openDocuments();
      if (!at || !documents) return;
      setDiskRevision((n) => n + 1);
      if (changes.shared) setSharedRevision((n) => n + 1);
      const touches = (path: string) => changes.all || changes.paths.some((changed) => isWithin(path, changed));

      const renamed: [string, string][] = [];
      const read = async (path: string): Promise<OnDisk> => {
        try {
          const file = await at.core.readText(path);
          if (file.path === path) return file;
          if (!sameName(file.path, path)) return "missing"; // a link to another file has its name now
          renamed.push([path, file.path]);
          return file;
        } catch (error) {
          const problem = fileProblem(error);
          if (problem === "missing") return "missing";
          if (problem === "notText" || problem === "tooLarge") return "changed";
          throw error;
        }
      };
      // The settings file takes turns with the core, and is read again with the settings.
      const open = documents.paths().filter((path) => path !== settingsPath() && touches(path));
      const known = new Set<string>();
      await Promise.all(
        open.map((path) =>
          documents.check(path, read).then(
            (news) => !news && known.add(path),
            (error: unknown) => console.error(`${path} couldn't be compared with the disk:`, error),
          ),
        ),
      );
      if (session.current !== at) return;
      for (const [from, to] of renamed) {
        if (!documents.has(from) || documents.has(to)) continue;
        documents.rename(from, to, relabelEditorState);
        if (live.current.activePath === from) activate(to);
      }

      const news = changes.paths.filter((path) => !known.has(path));
      if (changes.all) void refreshTree();
      else if (news.length > 0) void refreshTree(news);
      const { info, pdf, builds } = live.current.load.status === "ready" ? live.current.load.loaded : {};
      if (!info) return;
      // The settings count once they are read. A PDF next to the source is what builds make, not what they use.
      builds?.changed(news.filter((path) => ![info.settings.file, SETTINGS_FILE, info.pdfFile].includes(path)));
      const { mainFile, file, issues } = info.settings;
      /** Whether the settings, or which file is the main one, can depend on `path`. */
      const matters = (path: string) =>
        path === file || path === SETTINGS_FILE || (mainFile !== null && isWithin(mainFile, path)) || /\.tex$/i.test(path);
      const unsettled = mainFile === null || issues.length > 0;
      if (changes.all || changes.shared || news.some((path) => unsettled || matters(path))) await refreshInfo();
      // A PDF on screen stays as it is, and so does the place in it; one that wasn't there may be now.
      const none = info.builtPdf === null && pdf?.status !== "loaded";
      if (session.current === at && info.pdfFile !== null && none && touches(info.pdfFile)) await loadPdf(at);
    },
    [openDocuments, settingsPath, activate, refreshTree, refreshInfo, loadPdf],
  );
  const reconcileLatest = useRef(reconcile);
  useLayoutEffect(() => {
    reconcileLatest.current = reconcile;
  });
  // Measurements are about the app itself, and nothing changes their files.
  const watched = platform.diagnostics === "off" ? openSession : null;
  const look = useDiskChanges(watched, loaded !== null && loaded.session === watched, reconcileLatest);

  /** Save one open file through `write`. Saving the settings file puts its settings into effect. */
  const saveDocument = useCallback(
    async (documents: Documents, path: string, write: WriteText) => {
      if (path !== settingsPath()) return documents.save(path, write);
      const at = session.current;
      const saved = await documents.save(path, write, inSettingsTurn);
      if (session.current === at) void refreshInfo();
      return saved;
    },
    [inSettingsTurn, refreshInfo, settingsPath],
  );

  /**
   * A write for `Documents.save`. Saves wait their turn per file; one whose turn comes after a
   * project switch began must not write, since the same relative path may now name a file in the
   * other project. (The core would refuse it too, but only once that project is open.)
   */
  const projectWriter = useCallback((): WriteText => {
    const at = session.current;
    return (path, text, version) =>
      !at || session.current !== at || switchingRef.current
        ? Promise.reject(new Error(SWITCHING))
        : at.core.writeText(path, text, version);
  }, []);

  const openedDocuments = state.status === "ready" ? state.loaded.documents : null;
  const loadedSession = state.status === "ready" ? state.loaded.session : null;
  useEffect(() => {
    // Measurement runs type into the sample, which must stay as it is.
    if (!openedDocuments || !loadedSession || platform.diagnostics !== "off") return;
    const documents = openedDocuments;
    const at = loadedSession;
    const current = new Autosave(
      documents,
      {
        save: async (path) => {
          const { load } = live.current;
          if (session.current !== at || load.status !== "ready" || !load.loaded.info.autosave) return;
          try {
            await saveDocument(documents, path, projectWriter());
          } catch (error) {
            // A file in conflict with the disk is listed above the workspace instead.
            if (session.current !== at || !documents.has(path) || documents.files().conflicts.has(path)) return;
            const text = `${path} wasn't saved: ${message(error)}. Your changes are still in the editor.`;
            setNotice({ tone: "error", text });
          }
        },
        keep: (entry) => at.core.writeRecovery(entry),
        drop: (id) => platform.discardRecovery(id),
        keepFailed: (path, error) => {
          if (session.current !== at) return;
          const text = `Unsaved changes in ${path} would be lost in a crash: ${message(error)}.`;
          setNotice({ tone: "error", text });
        },
      },
      timings,
    );
    autosave.current = current;
    const stop = current.start();
    return () => {
      stop();
      if (autosave.current === current) autosave.current = null;
    };
  }, [platform, openedDocuments, loadedSession, saveDocument, projectWriter, timings]);

  /** Save all that is unsaved in the project open in `at` before a build. Resolves why there can't be one, or `null`. */
  const saveForBuild = useCallback(
    async (documents: Documents, at: ProjectSession) => {
      const left = () => session.current !== at || switchingRef.current;
      if (left()) return `Not compiled, because ${SWITCHING}.`;
      const write = projectWriter(); // to this project, however long the wait
      // A file can look unchanged while an older text of it is still being written.
      await documents.settling();
      if (left()) return `Not compiled, because ${SWITCHING}.`;
      const { dirty, conflicts } = documents.files();
      const blocked = [...dirty].filter((path) => conflicts.has(path));
      if (blocked.length > 0) {
        return `Not compiled, because something else changed ${blocked.join(", ")} on disk. Choose which version to keep first.`;
      }
      const paths = [...dirty];
      const results = await Promise.allSettled(paths.map((path) => saveDocument(documents, path, write)));
      const problems = results.flatMap((result, i) => {
        if (result.status === "rejected") return `${paths[i]} couldn't be saved: ${message(result.reason)}`;
        return result.value ? [] : `${paths[i]} was closed before it was saved`;
      });
      if (problems.length > 0) return `Not compiled, because ${problems.join("; ")}.`;
      if (paths.includes(settingsPath())) await refreshInfo(); // so this build is known to be made with them
      return null;
    },
    [projectWriter, saveDocument, settingsPath, refreshInfo],
  );

  const openedBuilds = state.status === "ready" ? state.loaded.builds : null;
  useEffect(() => {
    if (!openedBuilds || !openedDocuments || !loadedSession || platform.diagnostics !== "off") return;
    const at = loadedSession;
    const unlisten = at.listen((event) => openedBuilds.heard(event));
    const stop = openedBuilds.start(openedDocuments, {
      save: () => saveForBuild(openedDocuments, at),
      start: (task, trigger) => at.core.startBuild(task, trigger),
      cancel: (task) => at.core.cancelBuild(task),
      finished: ({ mainFile, built }) => {
        const info = live.current.load.status === "ready" ? live.current.load.loaded.info : null;
        if (session.current !== at || !built || info?.mainFile !== mainFile) return;
        const same = info.builtPdf?.build === built.build;
        applyInfo({ ...info, builtPdf: built });
        // It came to the PDF there was already. If that couldn't be shown, it may be possible now.
        if (same && ["error", "missing"].includes(live.current.pdf.status)) {
          live.current.pdf = progressOf(info);
          void loadPdf(at);
        }
      },
    });
    return () => {
      unlisten();
      stop();
    };
  }, [platform, openedBuilds, openedDocuments, loadedSession, saveForBuild, applyInfo, loadPdf]);

  /** Look again at what there is to recover, after some of it was settled. Resolves to how much. */
  const refreshRecovery = useCallback(async () => {
    const documents = openDocuments();
    const at = session.current;
    if (!documents || !at) return 0;
    const recovery = await readRecovery(platform, at.core, documents);
    if (openDocuments() !== documents) return 0;
    patchLoaded((l) => ({ ...l, recovery }));
    const count = countRecovery(recovery);
    if (count === 0) setRecovering(false);
    return count;
  }, [platform, openDocuments, patchLoaded]);

  /**
   * Change the project here from now on, if no other window has it open any more. Until what that window
   * wrote last is on screen, nothing can be changed: edits to older text would be in conflict with it.
   */
  const claim = async () => {
    const at = session.current;
    if (!at) return;
    setClaiming(true);
    try {
      const info = await at.core.claimProject();
      if (session.current !== at) return;
      applyInfo(info);
      await reconcile(EVERYTHING);
      if (session.current !== at) return;
      setNotice({ tone: "info", text: "You can edit this project here now." });
      try {
        // If that window crashed, there may be something to recover.
        if ((await refreshRecovery()) > 0) setRecovering(true);
      } catch (error) {
        if (session.current !== at) return;
        const text = `You can edit this project here now, but unsaved work the other window may have left can't be listed: ${message(error)}`;
        setNotice({ tone: "error", text });
      }
    } catch (error) {
      if (session.current !== at) return;
      const open = error instanceof PlatformError && error.code === "readOnly";
      const text = open
        ? "This project is still open in another Pendulum window. Close it there, then try again."
        : `The project can't be edited here: ${message(error)}`;
      setNotice({ tone: "error", text });
    } finally {
      if (session.current === at) setClaiming(false);
    }
  };

  const closeDialog = useCallback(() => {
    dialogs.current++;
    setDialog(null);
    setDialogError(null);
    setBusy(false);
  }, []);

  /**
   * The project is being left: end its session, so whatever is still under way for it stops at its
   * next step and nothing it finds out is shown. What there was to recover goes with it, and so does
   * an open dialog: what was chosen in it is about this project.
   */
  const leaveSession = useCallback(() => {
    session.current?.end();
    session.current = null;
    closeDialog();
    recoveryRun.current = null;
    setClaiming(false);
    setRestoring(null);
    setRecovering(false);
  }, [closeDialog]);

  const recoverLatest = useRef<(id: string, action: QaRecoverAction) => Promise<unknown>>(async () => {});

  /** The preview got somewhere with the PDF of `build`. If another one is to be shown by now, that is no news. */
  const onPdfProgress = useCallback((data: Uint8Array, status: "ready" | "error", message: string | null) => {
    if (live.current.pdf.status === "loading" && live.current.pdf.data === data) live.current.pdf = { ...live.current.pdf, status, message };
  }, []);
  const onPdfReady = useCallback(
    (data: Uint8Array, pdf: PdfTimings) => {
      onPdfProgress(data, "ready", null);
      if (platform.diagnostics === "off" || !loaded?.source) return;
      const source = loaded.source;
      void import("../diagnostics/run").then(({ runDiagnostics }) =>
        runDiagnostics(platform, { core: loaded.session.core, load: loaded.timings, pdf, source, info: loaded.info, editorRef, pdfRef }),
      );
    },
    [platform, loaded, onPdfProgress],
  );
  const onPdfError = useCallback((data: Uint8Array, message: string) => onPdfProgress(data, "error", message), [onPdfProgress]);
  /** The PDF on screen, if it is one of the document that the open project is about now. */
  const shownPdf = useCallback(() => {
    const { load } = live.current;
    const shown = pdfRef.current?.shown() ?? null;
    return shown && load.status === "ready" && load.loaded.session === session.current && shown.document === documentOf(load.loaded.info) ? shown : null;
  }, []);
  const jumpLatest = useRef<JumpCommands>({ toPdf: async () => null, toSource: async () => null });
  const onPdfPick = useCallback((point: PdfPoint) => void jumpLatest.current.toSource(point), []);

  const qaTarget = useCallback(
    () =>
      workspaceQaTarget({
        live,
        toolchain: latestToolchain,
        editor: editorRef,
        shownPdf,
        activate,
        save: async (path) => {
          const documents = openDocuments();
          return !!documents && saveDocument(documents, path, projectWriter());
        },
        recover: async (id, action) => void (await recoverLatest.current(id, action)),
        jump: jumpLatest,
        reload: () => {
          leaveSession();
          live.current = { load: { status: "loading" }, pdf: NO_PDF_YET, activePath: null };
          // Edits that aren't saved are dropped, so they aren't offered for recovery either.
          autosave.current?.hold("all");
          void Promise.resolve(autosave.current?.dropAll()).then(() => setGeneration((g) => g + 1));
        },
      }),
    [openDocuments, saveDocument, projectWriter, activate, leaveSession, shownPdf],
  );
  useQaBridge(platform, qaTarget);

  const documents = loaded?.documents ?? null;
  const readOnly = (loaded?.info.readOnly ?? false) || claiming;
  const { paths: openPaths, dirty, conflicts } = useOpenFiles(documents);
  /** Open files with unsaved changes, optionally only those at or under `within`. */
  const unsaved = (within?: string) =>
    documents ? documents.paths().filter((p) => documents.isDirty(p) && (within === undefined || isWithin(p, within))) : [];

  /**
   * Change the shared settings through the core, keeping an open tab of the file in step. Refused
   * while that tab has unsaved changes, since saving either one would undo the other. Says `saved`
   * once written. Resolves `false` if another project was opened meanwhile.
   */
  const writeSettings = (update: SettingsUpdate, saved: string): Promise<boolean> => {
    const at = session.current;
    return inSettingsTurn(async () => {
      if (!at || session.current !== at) return false;
      if (switchingRef.current) throw new Error(SWITCHING);
      if (settingsUnsaved()) throw new Error(SETTINGS_UNSAVED);
      const unlock = lockSettingsTab();
      try {
        const info = await at.core.updateSettings(update);
        if (session.current !== at) return false;
        applyInfo(info);
        setNotice({ tone: "info", text: saved });
        await syncSettingsTab();
        return session.current === at;
      } finally {
        unlock();
      }
    });
  };

  /** Open a file and show it, unless it is no longer `wanted` then. Resolves its canonical path, or `null` if it isn't shown. */
  const openFile = async (path: string, wanted = () => true): Promise<string | null> => {
    const at = session.current;
    if (!documents || !at) return null;
    const ticket = ++opening.current;
    if (!documents.has(path)) {
      const before = { moves: moves.current };
      // Another file was chosen since (only the latest choice shows), the project changed, or a
      // rename, move or trash finished while reading, so `path` may name something else now.
      const stale = () => opening.current !== ticket || session.current !== at || !wanted();
      /**
       * Read the file and open it under its canonical path, the same for every alias of it (a link,
       * say), so it only ever has one buffer. Resolves that path, or `null` when out of date.
       */
      const load = async (inTurn: boolean) => {
        const file = await at.core.readText(path);
        if (stale() || moves.current !== before.moves || openDocuments() !== documents) return null;
        // An alias of the settings file, read out of turn: its text may be about to change.
        if (file.path === settingsPath() && !inTurn) return file.path;
        if (!documents.has(file.path)) documents.open(file.path, createEditorState(file.path, file.text), file.version);
        return file.path;
      };
      const loadInTurn = () => inSettingsTurn(() => load(true));
      try {
        const known = path === SETTINGS_FILE || path === settingsPath();
        let opened = await (known ? loadInTurn() : load(false));
        if (opened !== null && !documents.has(opened)) opened = await loadInTurn();
        if (opened === null) return null;
        path = opened;
      } catch (error) {
        if (stale()) return null;
        const problem = fileProblem(error);
        const why =
          problem === "notText"
            ? "it isn't a text file"
            : problem === "tooLarge"
              ? "it is too large for the editor"
              : message(error);
        setNotice({ tone: "error", text: `${nameOf(path)} can't be opened in the editor: ${why}.` });
        return null;
      }
    }
    activate(path);
    return path;
  };

  /** Say how a jump went, or with `null` that there is nothing to say about it. Resolves `null`, as jumps that go nowhere do. */
  const tellJump = (next: Notice | null): null => {
    const before = jumpNotice.current;
    jumpNotice.current = next;
    setNotice((now) => next ?? (now === before ? null : now));
    return null;
  };

  /**
   * Ask the core about the PDF on screen, again if another version takes its place meanwhile. Resolves
   * `undefined` if there is nothing to go on with: no such PDF, or a later jump.
   */
  const askAboutPdf = async <T,>(ask: (core: ProjectPlatform, build: number) => Promise<T>): Promise<T | undefined> => {
    const at = session.current;
    const ticket = ++jumps.current;
    const none = (text: string) => void tellJump({ tone: "info", text });
    /** Wait a moment for the preview. Resolves whether to go on. */
    const soon = async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
      return session.current === at && jumps.current === ticket;
    };
    for (;;) {
      const shown = shownPdf();
      if (!at) return undefined;
      if (!shown && live.current.pdf.status === "loading") {
        if (!(await soon())) return undefined;
        continue;
      }
      if (!shown) return none("There is no PDF on screen yet. Compile the project first.");
      const { build } = shown;
      if (build === null) return none("This PDF wasn't made here, so its source isn't known. Compile the project first.");
      const answer = await ask(at.core, build).then(
        (value) => ({ value }),
        (error: unknown) => ({ error }),
      );
      if (session.current !== at || jumps.current !== ticket) return undefined;
      if (shownPdf()?.build !== build) continue;
      if ("value" in answer) return answer.value;
      if (live.current.pdf.status === "loading") {
        // Its data went with it, since a newer one is on its way here.
        if (!(await soon())) return undefined;
        continue;
      }
      return none(`The place could not be looked up: ${message(answer.error)}.`);
    }
  };

  /** Show in the PDF what is on a line of a source file, or closest to it. Resolves where that is. */
  const jumpToPdf = async (path: string, line: number): Promise<PdfPlace | null> => {
    const place = await askAboutPdf((core, build) => core.findInPdf(build, path, line));
    if (place === undefined) return null;
    if (place === null) return tellJump({ tone: "info", text: `Nothing in the PDF comes from ${path}.` });
    if (!shownPdf()?.viewer.reveal(place)) return tellJump({ tone: "info", text: `The PDF has no page ${place.page}. Compile again.` });
    tellJump(null);
    return place;
  };

  /** Put the cursor on the source line that made what is at `point` in the PDF. Resolves which one that is. */
  const jumpToSource = async (point: PdfPoint): Promise<SourcePlace | null> => {
    const before = { activations: activations.current, opening: opening.current };
    const place = await askAboutPdf((core, build) => core.findInSource(build, point.page, point.x, point.y));
    if (place === undefined) return null;
    if (place === null) return tellJump({ tone: "info", text: "That part of the PDF doesn't come from a file of the project." });
    const ticket = jumps.current;
    /** Whether the user hasn't jumped or gone to another file since. */
    const wanted = () => jumps.current === ticket && activations.current === before.activations;
    if (!wanted() || opening.current !== before.opening) return null;
    const path = await openFile(place.path, wanted);
    if (path === null || !documents?.has(path) || jumps.current !== ticket || live.current.activePath !== path) return null;
    tellJump(null);
    const { doc } = documents.state(path);
    const { number, from, text } = doc.line(Math.min(place.line, doc.lines)); // it can have become shorter
    const selection = { anchor: from + text.search(/\S|$/) };
    flushSync(() => activate(path));
    const view = editorRef.current?.view();
    if (view && view.state === documents.state(path)) view.dispatch({ selection });
    else documents.replace(path, documents.state(path).update({ selection }).state);
    editorRef.current?.focusCursor();
    return { path, line: number };
  };
  useLayoutEffect(() => {
    jumpLatest.current = { toPdf: jumpToPdf, toSource: jumpToSource };
  });

  /**
   * Run a structure change. On success, take in the new workspace info and close the dialog. On
   * failure, show why in the dialog (so the name can be corrected), or through `failed`. Either way
   * the tree is read again, so it shows what is on disk.
   */
  const change = async (
    work: (core: ProjectPlatform) => Promise<WorkspaceInfo>,
    done: (info: WorkspaceInfo) => void,
    failed?: (text: string) => void,
  ) => {
    const at = session.current;
    if (!at) return;
    setBusy(true);
    try {
      const info = await work(at.core);
      if (session.current !== at) return; // about the previous project
      applyInfo(info);
      done(info);
      closeDialog();
    } catch (error) {
      if (session.current !== at) return;
      if (failed) {
        closeDialog();
        failed(message(error));
      } else {
        setBusy(false);
        setDialogError(message(error));
      }
    } finally {
      if (session.current === at) void tree.refresh();
    }
  };

  /** `change` for work that may write, move or remove the settings file. */
  const changeInSettingsTurn: typeof change = (work, done, failed) => {
    const at = session.current;
    setBusy(true);
    return inSettingsTurn(async () => {
      if (session.current !== at) return;
      const unlock = lockSettingsTab();
      try {
        await change(
          async (core) => {
            if (switchingRef.current) throw new Error(SWITCHING);
            return work(core);
          },
          done,
          failed,
        );
        if (session.current === at) await syncSettingsTab();
      } finally {
        unlock();
      }
    });
  };

  /** `changeInSettingsTurn` for work that moves or removes `path`: no save of a file in it is under way meanwhile. */
  const changePlace = (path: string, ...[work, done, failed]: Parameters<typeof change>) => {
    const at = session.current;
    setBusy(true);
    // `path` is one in this project, whichever is open once the saves are done.
    const run = async () => {
      if (session.current === at) await changeInSettingsTurn(work, done, failed);
    };
    return documents ? documents.exclusive(path, run) : run();
  };

  const create = (type: "file" | "folder", folder: string, name: string) => {
    const path = joinPath(folder, name);
    void change(
      (core) => (type === "file" ? core.createFile(path) : core.createFolder(path)),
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
    void changePlace(
      from,
      (core) => {
        // Moving the main file updates its name in the settings file.
        const main = live.current.load.status === "ready" ? live.current.load.loaded.info.settings.mainFile : null;
        if (main && isWithin(main, from) && settingsUnsaved()) throw new Error(SETTINGS_UNSAVED);
        return core.moveEntry(from, to);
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

  const trash = async (path: string) => {
    setBusy(true);
    const at = session.current;
    const dialogAt = dialogs.current;
    const gone = () => session.current !== at || dialogs.current !== dialogAt; // cancelled, or another project
    // Unsaved changes go to the Trash with the file. Any that can't be saved are left for recovery.
    if (documents) await Promise.allSettled(unsaved(path).map((p) => saveDocument(documents, p, projectWriter())));
    if (gone()) return;
    const kept = await Promise.all(unsaved(path).map(async (p) => [p, await autosave.current?.keepNow(p)] as const));
    if (gone()) return;
    const lost = kept.filter(([p, safe]) => !safe && documents?.has(p) && documents.isDirty(p)).map(([p]) => p);
    if (lost.length > 0) {
      closeDialog();
      const text = `${path} wasn't moved to the Trash, because changes to ${lost.join(", ")} can't be saved or kept for recovery. Close without saving first if you don't need them.`;
      setNotice({ tone: "error", text });
      return;
    }
    void changePlace(
      path,
      (core) => core.trashEntry(path),
      () => {
        moves.current++;
        const left = unsaved(path);
        for (const p of left) autosave.current?.leave(p);
        documents?.close(path);
        const active = live.current.activePath;
        if (active !== null && isWithin(active, path)) activate(null);
        setSelected(parentOf(path) || null);
        const note = left.length === 0 ? "" : ` Changes to ${left.join(", ")} that couldn't be saved are kept for recovery.`;
        setNotice({ tone: "info", text: `Moved ${path} to the Trash. You can restore it from there.${note}` });
        if (left.length > 0) void refreshRecovery().catch(() => {});
      },
      (text) => {
        setNotice({ tone: "error", text });
        void refreshRecovery().catch(() => {}); // it may be stuck halfway
      },
    );
  };

  const setMain = (path: string) => {
    const at = session.current;
    writeSettings({ mainFile: path, engine: null, bibliography: null }, `${path} is now the main file.`).catch(
      (error: unknown) =>
        session.current === at &&
        setNotice({ tone: "error", text: `The main file could not be set: ${message(error)}` }),
    );
  };

  const saveCompileSettings = (update: SettingsUpdate) => {
    const at = session.current;
    setBusy(true);
    setDialogError(null);
    writeSettings(update, "Compile settings saved.").then(
      (done) => done && closeDialog(),
      (error: unknown) => {
        if (session.current !== at) return;
        setBusy(false);
        setDialogError(`The settings could not be saved: ${message(error)}`);
      },
    );
  };

  const setBuildTrust = (trusted: boolean) => {
    const at = session.current;
    if (!at) return;
    const from = dialogs.current;
    // The dialog this was chosen in is still the one open.
    const here = () => session.current === at && dialogs.current === from;
    setBusy(true);
    setDialogError(null);
    at.core.setBuildTrust(trusted).then(
      (info) => {
        if (session.current === at) applyInfo(info);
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

  const chooseAutoCompile = (choice: AutoCompile) => {
    keepAutoCompile(storage, choice);
    setAutoCompile(choice);
  };

  const showLog = () => {
    setDialogError(null);
    setDialog({ kind: "log" });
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

  /** Saves, recovery entries being written and recovering itself. `null` when there are none. */
  const settling = (): Promise<void> | null => {
    const work = [documents?.settling(), autosave.current?.settling(), recoveryRun.current].filter((promise) => promise != null);
    return work.length === 0 ? null : Promise.all(work).then(() => {});
  };

  /** Ask before a project switch drops unsaved changes, once saves to this project are done. */
  const confirmSwitch = async (run: () => void) => {
    const at = session.current;
    for (let writes = settling(); writes; writes = settling()) {
      setNotice({ tone: "info", text: "Finishing saving before opening another project…" });
      await writes;
      if (session.current !== at) return;
      setNotice(null);
    }
    const changed = unsaved();
    if (changed.length === 0) run();
    else setDialog({ kind: "discard", unsaved: changed, run });
  };
  /** A switch started or ended without one: nothing of this project may be written meanwhile. */
  const onSwitching = useCallback((on: boolean) => {
    switchingRef.current = on;
    autosave.current?.hold(on ? "all" : "none");
    setSwitching(on);
  }, []);
  const onProjectOpened = useCallback(() => {
    leaveSession();
    setNotice(null);
    live.current = { load: { status: "loading" }, pdf: NO_PDF_YET, activePath: null };
    const load = () => setGeneration((g) => g + 1);
    // The user chose to lose these changes, so they aren't kept for recovery.
    const dropping = autosave.current?.dropAll();
    if (dropping) void dropping.then(load);
    else load();
  }, [leaveSession]);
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
    const at = session.current;
    const write = projectWriter();
    const results = await Promise.allSettled(paths.map((path) => saveDocument(documents, path, write)));
    if (session.current !== at) return false;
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
    const at = session.current;
    const dialogAt = dialogs.current;
    const saved = await saveFiles([path]);
    if (session.current !== at || dialogs.current !== dialogAt) return; // cancelled while saving: the file stays open
    closeDialog();
    // Changes made while it was being written are only in the editor.
    if (saved && documents?.has(path) && !documents.isDirty(path)) dropTab(path);
  };

  /** Settle one thing an interrupted session left behind. Resolves to what was done, for the status bar. */
  const recover = async (id: string, action: QaRecoverAction): Promise<Recovered | null> => {
    const tell = (done: Recovered) => {
      setNotice({ tone: "info", text: done.text });
      return done;
    };
    const at = session.current;
    if (!at) throw new Error(SWITCHING);
    /** After every wait: nothing of this project may be written into another one. */
    const check = () => {
      if (session.current !== at || switchingRef.current) throw new Error(SWITCHING);
    };
    check();
    const { edits, stranded } = loaded?.recovery ?? NOTHING_TO_RECOVER;
    const edit = edits.find((e) => e.id === id);
    if (!documents || (!edit && !stranded.some((e) => e.id === id))) {
      throw new PlatformError("notFound", "That is no longer waiting to be recovered.");
    }
    try {
      if (!edit) {
        const path = await at.core.putBack(id);
        check();
        void refreshInfo(); // it may have been the main file
        tree.reveal(path);
        void tree.refresh();
        return tell({ inPlace: false, text: `Put back ${path}.` });
      }
      if (action === "discard") {
        await platform.discardRecovery(id);
        return null;
      }
      const { path, text } = await at.core.readRecovery(id);
      check();
      let done: Recovered;
      if (action === "keepBoth" || edit.disk === "missing") {
        const copy = await at.core.writeCopy(path, text);
        check();
        tree.reveal(copy.path);
        void tree.refresh();
        done = tell(
          copy.path === path
            ? { inPlace: true, text: `Put back ${path}, with your unsaved edits.` }
            : { inPlace: false, text: `Your unsaved edits to ${path} are in ${copy.path}.` },
        );
        const opened = await openFile(copy.path);
        // To go on from where the edits end: what differs from the file they were for, if it is text.
        const disk = edit.disk === "changed" ? await at.core.readText(path).catch(() => null) : null;
        check();
        if (opened !== null && documents.has(opened) && !documents.isDirty(opened)) {
          documents.reload(opened, text, copy.version); // it can have been open from before it was gone
          const state = documents.state(opened);
          const now = state.doc.toString();
          const anchor = disk ? endOfChange(state.toText(disk.text).toString(), now) : now.length;
          documents.replace(opened, state.update({ selection: { anchor } }).state);
        }
      } else {
        const opened = await openFile(path);
        if (opened === null) throw new Error(`${path} could not be opened`);
        // The text replaces what the user was told is on disk, and nothing newer: the next save
        // will take whatever version the buffer is based on as seen.
        const disk = await at.core.readText(opened);
        check();
        if (disk.version !== edit.diskVersion) {
          throw new Error(`${opened} was changed on disk just now. Look at the versions again`);
        }
        if (!documents.has(opened) || documents.isDirty(opened)) {
          throw new Error(`${opened} has other unsaved changes in the editor. Save or close it first`);
        }
        documents.reload(opened, disk.text, disk.version);
        const before = documents.state(opened);
        const insert = before.toText(text);
        const { state } = before.update({
          changes: { from: 0, to: before.doc.length, insert },
          selection: { anchor: endOfChange(before.doc.toString(), insert.toString()) }, // to go on from
          userEvent: "recover", // a step of its own to undo
        });
        documents.replace(opened, state);
        done = tell({ inPlace: true, text: `Restored your unsaved edits to ${opened}. Undo goes back to the file on disk, until you close it.` });
        // The old entry goes only once this session keeps the text itself, or it is on disk.
        if (documents.isDirty(opened) && !(await autosave.current?.keepNow(opened)) && documents.isDirty(opened)) return done;
      }
      check();
      await platform.discardRecovery(id);
      return done;
    } finally {
      if (session.current === at) await refreshRecovery().catch(() => {});
    }
  };
  useLayoutEffect(() => {
    recoverLatest.current = recover;
  });

  /**
   * Do what the user chose in the recovery dialog, one step after another; one that fails doesn't
   * stop the rest. Every step is about the versions they were shown (this render's), even if the
   * list has been read again since. Resolves to why steps failed, by id.
   */
  const recoverSteps = async (steps: RecoverStep[]) => {
    const at = session.current;
    const failed = new Map<string, string>();
    const done: Recovered[] = [];
    setRestoring(loaded?.recovery ?? null);
    for (const { id, action } of steps) {
      if (session.current !== at) break;
      try {
        const result = await recover(id, action);
        if (result) done.push(result);
      } catch (error) {
        failed.set(id, message(error));
      }
    }
    if (session.current !== at) return failed;
    if (done.length > 1) {
      // Files that are as the user left them only need counting; where a copy went doesn't show.
      const inPlace = done.filter((result) => result.inPlace);
      const rest = done.filter((result) => !result.inPlace);
      const counted = inPlace.length > 1 ? [`Restored your unsaved edits to ${inPlace.length} files.`] : inPlace.map((r) => r.text);
      setNotice({ tone: "info", text: [...counted, ...rest.map((r) => r.text)].join(" ") });
    }
    if (failed.size === 0) setRecovering(false); // what is left, the user wants to leave for later
    setRestoring(null);
    return failed;
  };
  const recoverAll = (steps: RecoverStep[]) => {
    if (recoveryRun.current) return recoveryRun.current; // once, however often it is pressed
    const run = recoverSteps(steps).finally(() => {
      if (recoveryRun.current === run) recoveryRun.current = null; // else it is another project's by now
    });
    recoveryRun.current = run;
    return run;
  };

  // A dialog about an open file follows it when something else renames it, and goes away with it:
  // else it would hold up saving and the shortcuts from where nobody sees it.
  const about = dialog?.kind === "conflict" || dialog?.kind === "close" ? dialog.path : null;
  useEffect(() => {
    if (about === null || !openedDocuments?.has(about)) return;
    const id = openedDocuments.id(about);
    return openedDocuments.subscribe(() => {
      const path = openedDocuments.find(id)?.path;
      if (path === undefined) closeDialog();
      else if (path !== about) setDialog((open) => (open?.kind === "conflict" || open?.kind === "close" ? { ...open, path } : open));
    });
  }, [about, openedDocuments, closeDialog]);

  /** Settle a file that something else changed (`disk`) or removed (`null`) under unsaved edits. */
  const resolveConflict = (path: string, resolution: Resolution, disk: TextFile | null) => {
    const at = session.current;
    if (!at || !documents?.has(path)) return closeDialog();
    const mine = documents.state(path).doc.toString();
    const id = documents.id(path);
    const pathNow = () => documents.find(id)?.path; // something else can rename it at any time
    const dialogAt = dialogs.current;
    const settle = async () => {
      if (resolution === "keepBoth") {
        const copy = await at.core.writeCopy(path, mine);
        if (session.current !== at) return;
        void tree.refresh();
        const restored = disk === null && copy.path === path;
        setNotice({ tone: "info", text: restored ? `Restored ${path}.` : `Your version of ${path} is in ${copy.path}.` });
        const now = pathNow();
        // Cancelled, or the file was closed meanwhile: what the editor has stays as it is.
        if (dialogs.current !== dialogAt || now === undefined) return;
        if (disk !== null) documents.takeDisk(now, disk.text, disk.version);
        else if (restored) documents.keepMine(now, mine, copy.version);
        else {
          dropTab(now);
          void openFile(copy.path);
        }
      } else if (disk === null) dropTab(path);
      else if (resolution === "disk") documents.takeDisk(path, disk.text, disk.version);
      else {
        documents.keepMine(path, disk.text, disk.version);
        const saved = await saveDocument(documents, path, projectWriter());
        if (session.current !== at) return;
        if (saved) setNotice({ tone: "info", text: `Saved ${nameOf(path)}.` });
      }
      if (path === settingsPath()) void refreshInfo();
      if (dialogs.current === dialogAt) closeDialog();
    };
    setBusy(true);
    setDialogError(null);
    settle()
      .catch((error: unknown) => {
        if (session.current !== at) return;
        const text = `Your version could not be written: ${message(error)}.`;
        if (dialogs.current !== dialogAt) return setNotice({ tone: "error", text });
        setBusy(false);
        setDialogError(text);
      })
      // The file can have changed again since it was read for the dialog, and that was looked at already.
      .finally(() => session.current === at && look({ paths: [pathNow() ?? path], all: false, shared: false }));
  };

  // Quitting the app or closing its window. What is open now, not when this was rendered.
  const closingWork = useRef<ClosingWork>({ settling: () => null, unsaved: () => [], save: async () => true, discard: () => null, failed() {} });
  useLayoutEffect(() => {
    closingWork.current = {
      settling: () => {
        const saves = settling();
        if (settingsTurns.current === 0) return saves;
        return Promise.all([saves, settingsQueue.current]).then(() => {});
      },
      unsaved: () => unsaved(),
      save: saveFiles,
      discard: () => {
        autosave.current?.hold("all");
        return autosave.current?.dropAll() ?? null;
      },
      failed: (error) => setNotice({ tone: "error", text: `Pendulum could not be closed: ${message(error)}` }),
    };
  });
  const quit = useClosing(platform, closingWork);
  const recovery = loaded?.recovery ?? NOTHING_TO_RECOVER;
  // It stays while the app asks about quitting: how recovering went is only told there.
  const showRecovery = loaded !== null && dialog === null && !switching && (restoring !== null || (recovering && countRecovery(recovery) > 0));
  // While the user is asked what to do with unsaved changes, or about versions of files, nothing is saved by itself.
  const asking = dialog?.kind === "close" || dialog?.kind === "discard" || dialog?.kind === "conflict" || quit.closing !== null || showRecovery;
  useEffect(() => {
    autosave.current?.hold(switching ? "all" : asking ? "saves" : "none");
    openedBuilds?.hold(switching || asking);
  }, [switching, asking, openedDocuments, openedBuilds, timings]); // those: every new `Autosave` has to be told

  // Once recovery is out of the way, the user can go on writing where the edits end.
  const recoveryShown = useRef(false);
  useEffect(() => {
    if (recoveryShown.current && !showRecovery && dialog === null && quit.closing === null) editorRef.current?.focusCursor();
    recoveryShown.current = showRecovery;
  }, [showRecovery, dialog, quit.closing]);

  const shownPath = loaded && activePath && loaded.documents.has(activePath) ? activePath : null;
  /** Show the line the cursor is on in the PDF. */
  const showInPdf = () => {
    if (!shownPath || !documents) return;
    const { doc, selection } = documents.state(shownPath);
    void jumpToPdf(shownPath, doc.lineAt(selection.main.head).number);
  };
  const showInSource = () => {
    const middle = shownPdf()?.viewer.middle;
    if (middle) void jumpToSource(middle);
  };
  // The shortcuts act on what is shown now.
  useLayoutEffect(() => {
    commands.current = {
      modal: dialog !== null || quit.closing !== null || showRecovery,
      save: () => void (shownPath && documents?.isDirty(shownPath) && saveFiles([shownPath])),
      saveAll: () => void saveFiles(unsaved()),
      compile: () => {
        if (openedBuilds && !readOnly && !switching) void openedBuilds.compile();
      },
      jump: () => {
        if (switching) return;
        if (pdfRef.current?.hasFocus()) showInSource();
        else showInPdf();
      },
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
            revision={sharedRevision}
            switching={switching}
            confirmSwitch={(run) => void confirmSwitch(run)}
            onSwitching={onSwitching}
            onOpened={onProjectOpened}
            onError={onProjectError}
          />
          {/* Without a project there is nothing to check for. */}
          {state.status !== "error" && (
            <ToolchainBadge status={toolchain.checking ? null : toolchain.result} disabled={switching} onOpen={openCompileSettings} />
          )}
          {loaded && <BuildControls builds={loaded.builds} disabled={switching || readOnly} onShowLog={showLog} />}
        </div>
      </header>
      {readOnly && <ReadOnlyNotice busy={claiming || switching} onClaim={() => void claim()} />}
      {loaded && <SettingsIssues info={loaded.info} disabled={switching} onOpen={openCompileSettings} />}
      <Conflicts
        conflicts={conflicts}
        dirty={dirty}
        disabled={switching}
        onResolve={readOnly ? null : (path) => setDialog({ kind: "conflict", path })}
      />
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
                readOnly={readOnly}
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
                  readOnly={switching || readOnly}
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
                      <button
                        type="button"
                        className="icon-button"
                        title={`Show the cursor's line in the PDF (${modLabel}${isMac ? "" : "+"}J)`}
                        disabled={switching || loaded.pdf.status !== "loaded"}
                        onClick={showInPdf}
                      >
                        Show in PDF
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
                  key={loaded.pdf.document}
                  document={loaded.pdf.document}
                  ref={pdfRef}
                  name={loaded.pdf.file}
                  // The sample's came with the app.
                  note={loaded.pdf.build === null && loaded.info.autosave ? "From your project folder" : undefined}
                  data={loaded.pdf.data}
                  build={loaded.pdf.build}
                  problem={loaded.pdf.problem}
                  onReady={onPdfReady}
                  onError={onPdfError}
                  onPick={onPdfPick}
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
        {countRecovery(recovery) > 0 && !recovering && (
          <p className="notice">
            <span>
              {recovery.edits.length > 0
                ? "Unsaved work is waiting to be recovered."
                : `${countOf(recovery.stranded)} didn't reach the Trash, and ${recovery.stranded.length === 1 ? "is" : "are"} hidden.`}
            </span>
            <button
              type="button"
              className="link-button"
              onClick={() => {
                setRecovering(true);
                void refreshRecovery().catch(() => {}); // the files may have changed since
              }}
            >
              Recover…
            </button>
          </p>
        )}
        {loaded && <BuildMessage builds={loaded.builds} onShowLog={showLog} />}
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
          onConfirm={() => void trash(dialog.path)}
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
              Unsaved changes in {dialog.unsaved.join(", ")} are saved first, so they go to the Trash too.
            </p>
          )}
        </ConfirmDialog>
      )}
      {dialog?.kind === "conflict" && loaded && documents?.has(dialog.path) && (
        <ConflictDialog
          key={loaded.session.id}
          core={loaded.session.core}
          path={dialog.path}
          mine={documents.state(dialog.path).doc.toString()}
          dirty={dirty.has(dialog.path)}
          revision={diskRevision}
          busy={busy}
          error={dialogError}
          onResolve={(resolution, disk) => resolveConflict(dialog.path, resolution, disk)}
          onCancel={closeDialog}
        />
      )}
      {showRecovery && (
        <RecoveryDialog
          core={loaded.session.core}
          key={generation}
          recovery={restoring ?? recovery}
          busy={restoring !== null}
          onRecover={recoverAll}
          onLater={() => setRecovering(false)}
        />
      )}
      {dialog?.kind === "compile" && loaded && (
        <CompileSettingsDialog
          key={loaded.session.id}
          info={loaded.info}
          toolchain={toolchain.result}
          checking={toolchain.checking}
          progress={toolchain.progress}
          autoCompile={autoCompile}
          busy={busy}
          error={dialogError}
          onSave={saveCompileSettings}
          onTrust={setBuildTrust}
          onAutoCompile={chooseAutoCompile}
          onRecheck={checkAgain}
          onCancel={closeDialog}
        />
      )}
      {dialog?.kind === "log" && loaded && <BuildLogDialog key={loaded.session.id} core={loaded.session.core} onClose={closeDialog} />}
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
