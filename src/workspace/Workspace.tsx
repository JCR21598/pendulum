import { type RefObject, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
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
import { ConfirmDialog, PathDialog, SaveChangesDialog } from "./dialogs";
import { Documents, type TakeTurn, type WriteText } from "./documents";
import { createEditorState, EditorPane, type EditorHandle, relabelEditorState } from "./EditorPane";
import { EditorTabs, tabId, type TabsHandle } from "./EditorTabs";
import { hasMod, isMac, modLabel } from "./keys";
import { PdfPane, type PdfHandle, type PdfTimings } from "./PdfPane";
import { ProjectMenu } from "./ProjectMenu";
import { workspaceQaTarget } from "./qaTarget";
import { FileTree, type TreeCommand, type TreeHandle } from "./tree/FileTree";
import { isWithin, joinPath, nameOf, parentOf, rebase } from "./tree/paths";
import { useProjectTree } from "./tree/useProjectTree";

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

/** What the workspace's keyboard shortcuts do with files. */
interface FileCommands {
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
      let handled = true;
      if (plainMod && event.key === "0") tree.current?.focus();
      else if (plainMod && event.key === "1") editor.current?.focus();
      else if (plainMod && event.key === "2") pdf.current?.focus();
      else if (event.key === "F6" && !mod && !event.altKey) cycleFocus(event.shiftKey ? -1 : 1);
      else if (plainMod && letter === "s") commands.current.save();
      else if (mod && event.altKey && !event.shiftKey && letter === "s") commands.current.saveAll();
      else if (plainMod && letter === "w") commands.current.closeTab();
      else if (event.ctrlKey && !event.metaKey && !event.altKey && event.key === "Tab") {
        commands.current.cycleTab(event.shiftKey ? -1 : 1);
      } else handled = false;
      if (handled) event.preventDefault();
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
  const [, setEdits] = useState(0);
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

  const commands = useRef<FileCommands>({ save() {}, saveAll() {}, closeTab() {}, cycleTab() {} });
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

  const onDocChange = useCallback(() => setEdits((n) => n + 1), []);

  /** The open documents now, whatever was on screen when the caller was made. */
  const openDocuments = useCallback(
    () => (live.current.load.status === "ready" ? live.current.load.loaded.documents : null),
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
      onDocChange();
    },
    [openDocuments, activate, onDocChange],
  );

  /**
   * Run `work` once every earlier operation on the settings file is done. The editor and the core
   * both write that file, so opening it, saving it, changing settings, moving files and reloading
   * its tab all take turns: none can act on text another is replacing. `work` must not wait for
   * another turn.
   */
  const inSettingsTurn: TakeTurn = useCallback((work) => {
    const turn = settingsQueue.current.then(work);
    settingsQueue.current = turn.catch(() => {});
    return turn;
  }, []);

  const settingsUnsaved = useCallback(() => {
    const documents = openDocuments();
    return !!documents?.has(SETTINGS_FILE) && documents.isDirty(SETTINGS_FILE);
  }, [openDocuments]);

  /** Keep an open settings file from being edited while it is written elsewhere. Returns the unlock. */
  const lockSettingsTab = useCallback(() => {
    const documents = openDocuments();
    return documents?.has(SETTINGS_FILE) && !settingsUnsaved() ? documents.lock(SETTINGS_FILE) : () => {};
  }, [openDocuments, settingsUnsaved]);

  /**
   * Bring an open settings file in step with the disk, so saving its tab later can't put old
   * settings back. Unsaved changes are kept, with a warning if the file changed under them. A tab
   * that can't be read again closes rather than keep text that may be out of date. Runs in a
   * settings turn. It goes on while another project is being chosen: that can still be cancelled,
   * and if it isn't, these documents are dropped anyway.
   */
  const syncSettingsTab = useCallback(async () => {
    const documents = openDocuments();
    if (!documents?.has(SETTINGS_FILE)) return;
    const at = project.current;
    const gone = () => project.current !== at || !documents.has(SETTINGS_FILE);
    const unlock = lockSettingsTab();
    try {
      const { text } = await platform.readText(SETTINGS_FILE);
      if (gone()) return;
      if (documents.reload(SETTINGS_FILE, text)) onDocChange();
      else {
        const text = `${SETTINGS_FILE} changed on disk while its tab has unsaved changes. Saving the tab replaces what is on disk.`;
        setNotice({ tone: "error", text });
      }
    } catch (error) {
      if (gone() || settingsUnsaved()) return;
      dropTab(SETTINGS_FILE);
      setNotice({ tone: "error", text: `${SETTINGS_FILE} was closed because it could not be read again: ${message(error)}` });
    } finally {
      unlock();
    }
  }, [platform, openDocuments, settingsUnsaved, lockSettingsTab, dropTab, onDocChange]);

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
      if (path !== SETTINGS_FILE) return documents.save(path, write);
      const saved = await documents.save(path, write, inSettingsTurn);
      void refreshInfo();
      return saved;
    },
    [inSettingsTurn, refreshInfo],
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
        changed: onDocChange,
        save: async (path) => {
          const documents = openDocuments();
          if (documents) await saveDocument(documents, path, (at, text) => platform.writeText(at, text));
        },
        reload: () => {
          project.current++;
          live.current = { load: { status: "loading" }, pdf: { status: "loading" }, activePath: null };
          setGeneration((g) => g + 1);
        },
      }),
    [platform, onDocChange, openDocuments, saveDocument, activate],
  );
  useQaBridge(platform, qaTarget);

  const documents = loaded?.documents ?? null;
  /** Open files with unsaved changes, optionally only those at or under `within`. */
  const unsaved = (within?: string) =>
    documents ? documents.paths().filter((p) => documents.isDirty(p) && (within === undefined || isWithin(p, within))) : [];
  const dirty = new Set(unsaved());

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
      const load = async () => {
        const file = await platform.readText(path);
        if (stale() || moves.current !== before.moves || openDocuments() !== documents) return false;
        if (!documents.has(path)) documents.open(path, createEditorState(path, file.text));
        return true;
      };
      try {
        if (!(await (path === SETTINGS_FILE ? inSettingsTurn(load) : load()))) return;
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
   * Save `paths` and say how it went in the status bar. A file whose write fails keeps its text and
   * its unsaved mark. Resolves whether every file was written.
   */
  const saveFiles = async (paths: string[]): Promise<boolean> => {
    if (!documents || paths.length === 0 || switchingRef.current) return paths.length === 0;
    const at = project.current;
    // Saves wait their turn per file; one whose turn comes after a project switch began must not
    // write, since the same relative path may now name a file in the other project.
    const write = (path: string, text: string) =>
      project.current !== at || switchingRef.current
        ? Promise.reject(new Error(SWITCHING))
        : platform.writeText(path, text);
    const results = await Promise.allSettled(paths.map((path) => saveDocument(documents, path, write)));
    if (project.current !== at) return false;
    onDocChange();
    const failed = results.flatMap((result, i) => (result.status === "rejected" ? [[paths[i]!, message(result.reason)]] : []));
    if (failed.length === 0) {
      setNotice({ tone: "info", text: paths.length === 1 ? `Saved ${nameOf(paths[0]!)}.` : `Saved ${paths.length} files.` });
      return true;
    }
    const which = failed.map(([path, why]) => `${paths.length === 1 ? nameOf(path!) : path} wasn't saved: ${why}.`);
    setNotice({ tone: "error", text: `${which.join(" ")} Your changes are still in the editor.` });
    return false;
  };

  /** Close a tab, asking first when its file has unsaved changes. */
  const closeTab = (path: string) => {
    if (!documents?.has(path) || switchingRef.current) return;
    if (documents.isDirty(path)) setDialog({ kind: "close", path });
    else dropTab(path);
  };

  const saveAndClose = async (path: string) => {
    setBusy(true);
    const saved = await saveFiles([path]);
    closeDialog();
    if (saved) dropTab(path);
  };

  const shownPath = loaded && activePath && loaded.documents.has(activePath) ? activePath : null;
  const openPaths = documents?.paths() ?? [];
  // The shortcuts act on what is shown now.
  useLayoutEffect(() => {
    commands.current = {
      save: () => void (shownPath && dirty.has(shownPath) && saveFiles([shownPath])),
      saveAll: () => void saveFiles(unsaved()),
      closeTab: () => shownPath && !dialog && closeTab(shownPath),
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
                  onDocChange={onDocChange}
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
          onRecheck={checkAgain}
          onCancel={closeDialog}
        />
      )}
      {dialog?.kind === "close" && (
        <SaveChangesDialog
          name={nameOf(dialog.path)}
          busy={busy}
          onSave={() => void saveAndClose(dialog.path)}
          onDiscard={() => {
            closeDialog();
            dropTab(dialog.path);
          }}
          onCancel={closeDialog}
        />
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
    </div>
  );
}
