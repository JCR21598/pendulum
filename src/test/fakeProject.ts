import type { FolderEntry, RecentProject, RecoveryEdit, RecoveryWrite, StrandedEntry, WorkspaceInfo } from "../platform/bindings";
import { PlatformError } from "../platform/platform";
import { isWithin, nameOf, parentOf, rebase } from "../workspace/tree/paths";
import { type FakePlatform, fakePlatform, sampleWorkspace, versionOf } from "./fakePlatform";

/** File contents, or `null` for a folder. */
type Entries = Map<string, string | null>;

export interface FakeProject {
  platform: FakePlatform;
  entries: Entries;
  /** Paths moved to the Trash, in order. */
  trashed: string[];
  /** Folders whose contents can't be changed, to simulate permission failures. */
  readOnly: Set<string>;
  /** Links to files, by path: the canonical path each leads to. */
  links: Map<string, string>;
  /** What is kept for recovery, by id. Outlives the "app": hand it to another fake to restart. */
  journal: Map<string, RecoveryWrite>;
  /** Entries stuck on their way to the Trash. */
  stranded: StrandedEntry[];
}

/**
 * An in-memory project behind the platform: listing, create, move and trash behave like the core
 * (never replacing anything, refusing bad names), so components can be tested end to end.
 */
export function fakeProject(
  files: Record<string, string>,
  overrides: Partial<FakePlatform> = {},
  { journal = new Map(), stranded = [] }: Partial<Pick<FakeProject, "journal" | "stranded">> = {},
): FakeProject {
  const entries: Entries = new Map();
  for (const [path, text] of Object.entries(files)) {
    const parts = path.split("/");
    for (let i = 1; i < parts.length; i++) entries.set(parts.slice(0, i).join("/"), null);
    entries.set(path, text);
  }
  const trashed: string[] = [];
  const readOnly = new Set<string>();
  const links = new Map<string, string>();
  const canonical = (path: string) => links.get(path) ?? path;
  let mainFile: string | null = entries.has("main.tex") ? "main.tex" : null;
  let recent: RecentProject[] = [];

  const info = (): WorkspaceInfo =>
    sampleWorkspace({
      mainFile,
      pdfFile: mainFile ? `${nameOf(mainFile).replace(/\.tex$/, "")}.pdf` : null,
      settings: { ...sampleWorkspace().settings, mainFile, file: canonical("pendulum.json") },
    });
  const isFolder = (path: string) => path === "" || entries.get(path) === null;
  const fail = (code: ConstructorParameters<typeof PlatformError>[0], message: string): never => {
    throw new PlatformError(code, message);
  };
  const checkNew = (path: string) => {
    const parent = parentOf(path);
    if (!isFolder(parent)) fail("notFound", `${parent}'s folder does not exist`);
    if (readOnly.has(parent)) fail("permissionDenied", `${path} could not be changed: permission denied`);
    if (/[?*:<>|"\\]/.test(nameOf(path))) fail("invalidName", `"${nameOf(path)}" can't be used as a name`);
    if (entries.has(path)) fail("alreadyExists", `${path} already exists`);
  };

  const platform = fakePlatform({
    openWorkspace: async () => info(),
    readText: async (asked) => {
      const path = canonical(asked);
      const text = entries.get(path);
      if (typeof text !== "string") fail("notFound", `${path} does not exist`);
      if (path.endsWith(".png")) fail("notText", `${path} is not UTF-8 text`);
      return { path, text: text as string, version: versionOf(text as string) };
    },
    writeText: async (path, text, version) => {
      if (typeof entries.get(path) !== "string") fail("notFound", `${path} does not exist`);
      if (readOnly.has(parentOf(path))) fail("permissionDenied", `${path} could not be written: permission denied`);
      if (versionOf(entries.get(path)!) !== version) fail("changedOnDisk", `${path} was changed on disk by something else`);
      entries.set(path, text);
      return versionOf(text);
    },
    writeCopy: async (path, text) => {
      let folder = parentOf(path);
      while (!isFolder(folder)) folder = parentOf(folder);
      const wanted = folder === "" ? nameOf(path) : `${folder}/${nameOf(path)}`;
      const dot = wanted.lastIndexOf(".");
      const to = entries.has(wanted) ? `${wanted.slice(0, dot)}-recovered${wanted.slice(dot)}` : wanted;
      checkNew(to);
      entries.set(to, text);
      return { path: to, version: versionOf(text) };
    },
    putBack: async (id) => {
      const at = stranded.findIndex((entry) => entry.id === id);
      const [entry] = stranded.splice(at, 1);
      entries.set(entry!.path!, "put back");
      return entry!.path!;
    },
    listRecovery: async () => ({
      edits: [...journal.values()].map(({ id, path, version }): RecoveryEdit => {
        const text = entries.get(path);
        const disk = typeof text !== "string" ? "missing" : versionOf(text) === version ? "unchanged" : "changed";
        const diskVersion = typeof text === "string" ? versionOf(text) : null;
        return { id, path, savedAt: 0, disk, diskVersion, diskSavedAt: disk === "missing" ? null : 0 };
      }),
      stranded: [...stranded],
    }),
    readRecovery: async (id) => {
      const { path, text, version } = journal.get(id) ?? fail("notFound", "that recovery copy no longer exists");
      return { path, text, version };
    },
    writeRecovery: async (entry) => void journal.set(entry.id, entry),
    discardRecovery: async (id) => void journal.delete(id),
    listFolder: async (path) => {
      if (!isFolder(path)) fail("notFound", `${path} is not a folder`);
      const children: FolderEntry[] = [...entries]
        .filter(([p]) => p !== "" && parentOf(p) === path)
        .map(([p, text]) => ({ name: nameOf(p), path: p, kind: text === null ? "folder" : "file" }));
      for (const link of links.keys()) {
        if (parentOf(link) === path) children.push({ name: nameOf(link), path: link, kind: "file" });
      }
      children.sort((a, b) => (a.name < b.name ? -1 : 1));
      return { path, entries: children, truncated: false };
    },
    createFile: async (path) => {
      checkNew(path);
      entries.set(path, "");
      return info();
    },
    createFolder: async (path) => {
      checkNew(path);
      entries.set(path, null);
      return info();
    },
    moveEntry: async (from, to) => {
      if (!entries.has(from)) fail("notFound", `${from} does not exist`);
      if (from === to) return info();
      if (isWithin(to, from)) fail("invalidRequest", `${from} can't be moved into itself`);
      if (readOnly.has(parentOf(from))) fail("permissionDenied", `${from} could not be moved: permission denied`);
      checkNew(to);
      for (const [path, text] of [...entries]) {
        if (!isWithin(path, from)) continue;
        entries.delete(path);
        entries.set(rebase(path, from, to), text);
      }
      if (mainFile && isWithin(mainFile, from)) mainFile = rebase(mainFile, from, to);
      return info();
    },
    trashEntry: async (path) => {
      if (!entries.has(path)) fail("notFound", `${path} does not exist`);
      if (readOnly.has(parentOf(path))) fail("io", `${path} could not be moved to the Trash`);
      for (const p of [...entries.keys()]) if (isWithin(p, path)) entries.delete(p);
      trashed.push(path);
      if (mainFile && isWithin(mainFile, path)) mainFile = null;
      return info();
    },
    updateSettings: async (update) => {
      if (update.mainFile !== null) {
        if (typeof entries.get(update.mainFile) !== "string") fail("notFound", `${update.mainFile} does not exist`);
        mainFile = update.mainFile;
      }
      return info();
    },
    chooseProject: async () => null,
    recentProjects: async () => recent,
    openRecentProject: async () => info(),
    forgetRecentProject: async (path) => {
      recent = recent.filter((p) => p.path !== path);
      return recent;
    },
    ...overrides,
  });
  return { platform, entries, trashed, readOnly, links, journal, stranded };
}
