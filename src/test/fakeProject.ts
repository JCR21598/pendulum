import type { FolderEntry, RecentProject, WorkspaceInfo } from "../platform/bindings";
import { type Platform, PlatformError } from "../platform/platform";
import { isWithin, nameOf, parentOf, rebase } from "../workspace/tree/paths";
import { fakePlatform, sampleWorkspace } from "./fakePlatform";

/** File contents, or `null` for a folder. */
type Entries = Map<string, string | null>;

export interface FakeProject {
  platform: Platform;
  entries: Entries;
  /** Paths moved to the Trash, in order. */
  trashed: string[];
  /** Folders whose contents can't be changed, to simulate permission failures. */
  readOnly: Set<string>;
  /** Links to files, by path: the canonical path each leads to. */
  links: Map<string, string>;
}

/**
 * An in-memory project behind the platform: listing, create, move and trash behave like the core
 * (never replacing anything, refusing bad names), so components can be tested end to end.
 */
export function fakeProject(files: Record<string, string>, overrides: Partial<Platform> = {}): FakeProject {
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
      return { path, text: text as string };
    },
    writeText: async (path, text) => {
      if (typeof entries.get(path) !== "string") fail("notFound", `${path} does not exist`);
      if (readOnly.has(parentOf(path))) fail("permissionDenied", `${path} could not be written: permission denied`);
      entries.set(path, text);
    },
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
  return { platform, entries, trashed, readOnly, links };
}
