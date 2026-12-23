import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { EntryKind, FolderListing } from "../../platform";
import type { ProjectSession } from "../session";
import { ancestorsOf, isWithin, parentOf, rebase } from "./paths";

/** A folder's contents as last read from disk. A folder not listed yet is still loading. */
export type FolderState =
  | { status: "loaded"; listing: FolderListing }
  | { status: "error"; message: string };

/** One visible line of the tree. */
export type TreeRow =
  | { type: "entry"; path: string; name: string; kind: EntryKind; depth: number; expanded: boolean }
  | { type: "note"; path: string; text: string; depth: number; tone: "muted" | "error" };

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** Folders first, then files, each in natural order (`fig2` before `fig10`). */
function sorted(listing: FolderListing) {
  const rank = (kind: EntryKind) => (kind === "folder" ? 0 : 1);
  return [...listing.entries].sort((a, b) => rank(a.kind) - rank(b.kind) || collator.compare(a.name, b.name));
}

/** Whether two listings show the same. Entries are in the same order then, as the core sorts them. */
function same(a: FolderState | undefined, b: FolderState) {
  if (a?.status !== "loaded" || b.status !== "loaded") return false;
  const [one, two] = [a.listing, b.listing];
  return (
    one.truncated === two.truncated &&
    one.entries.length === two.entries.length &&
    one.entries.every((entry, i) => entry.path === two.entries[i]!.path && entry.kind === two.entries[i]!.kind)
  );
}

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

/**
 * The project tree's state: which folders are open and what each one held when last listed.
 * Folders are listed one at a time as they are opened, so a project of any depth loads quickly.
 * `refresh` lists open folders again, which the workspace does after each change, its own or not, so the
 * tree always shows what is on disk, whether the change worked or not. Until a project is open (`null`)
 * the tree is empty.
 */
export function useProjectTree(session: ProjectSession | null) {
  const [folders, setFolders] = useState<ReadonlyMap<string, FolderState>>(new Map());
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const expandedRef = useRef(expanded);
  // Each listing request gets a new number, never reused (not even for another project), and only
  // the latest request for a folder may store its reply: a slow reply never overwrites a newer one.
  const requests = useRef(new Map<string, number>());
  const nextRequest = useRef(0);

  const setExpandedBoth = useCallback((next: (prev: ReadonlySet<string>) => ReadonlySet<string>) => {
    setExpanded((prev) => {
      const value = next(prev);
      expandedRef.current = value;
      return value;
    });
  }, []);

  const load = useCallback(
    async (path: string): Promise<FolderState | null> => {
      if (!session) return null;
      const id = ++nextRequest.current;
      requests.current.set(path, id);
      let state: FolderState;
      try {
        state = { status: "loaded", listing: await session.core.listFolder(path) };
      } catch (error) {
        state = { status: "error", message: message(error) };
      }
      if (session.ended || requests.current.get(path) !== id) return state;
      setFolders((prev) => (same(prev.get(path), state) ? prev : new Map(prev).set(path, state)));
      return state;
    },
    [session],
  );

  // A new project starts with nothing open: reset while rendering, so no frame shows the old tree.
  const [shownFor, setShownFor] = useState(session);
  if (shownFor !== session) {
    setShownFor(session);
    setFolders(new Map());
    setExpanded(new Set());
  }
  useEffect(() => {
    expandedRef.current = new Set();
    requests.current = new Map();
    void load("");
  }, [load]);

  const expand = useCallback(
    (path: string) => {
      setExpandedBoth((prev) => new Set(prev).add(path));
      void load(path);
    },
    [load, setExpandedBoth],
  );

  const collapse = useCallback(
    (path: string) =>
      setExpandedBoth((prev) => {
        const next = new Set(prev);
        next.delete(path);
        return next;
      }),
    [setExpandedBoth],
  );

  /** Open every folder above `path`, so it is visible. */
  const reveal = useCallback(
    (path: string) => {
      for (const folder of ancestorsOf(path)) if (!expandedRef.current.has(folder)) expand(folder);
    },
    [expand],
  );

  /**
   * List the top folder and every open folder again, or only those that show one of `changed` or are in
   * it. Folders that are gone are closed.
   */
  const refresh = useCallback(async (changed?: readonly string[]) => {
    const shows = (folder: string) => !changed || changed.some((path) => parentOf(path) === folder || isWithin(folder, path));
    const open = ["", ...expandedRef.current].filter(shows);
    const results = await Promise.all(open.map(async (path) => [path, await load(path)] as const));
    if (!session || session.ended) return;
    const gone = results.filter(([path, state]) => path !== "" && state?.status === "error").map(([path]) => path);
    if (gone.length === 0) return;
    setExpandedBoth((prev) => new Set([...prev].filter((p) => !gone.some((g) => isWithin(p, g)))));
    setFolders((prev) => new Map([...prev].filter(([p]) => !gone.some((g) => isWithin(p, g)))));
  }, [session, load, setExpandedBoth]);

  /** Keep folders that moved open at their new place. */
  const moved = useCallback(
    (from: string, to: string) => {
      setExpandedBoth((prev) => new Set([...prev].map((p) => (isWithin(p, from) ? rebase(p, from, to) : p))));
      setFolders((prev) => new Map([...prev].filter(([p]) => !isWithin(p, from))));
    },
    [setExpandedBoth],
  );

  const rows = useMemo(() => {
    const out: TreeRow[] = [];
    const walk = (path: string, depth: number) => {
      const state = folders.get(path);
      if (!state) {
        if (path !== "") out.push({ type: "note", path: `${path}/…`, text: "Loading…", depth, tone: "muted" });
        return;
      }
      if (state.status === "error") {
        out.push({ type: "note", path: `${path}/!`, text: state.message, depth, tone: "error" });
        return;
      }
      const entries = sorted(state.listing);
      if (entries.length === 0 && path !== "") {
        out.push({ type: "note", path: `${path}/∅`, text: "Empty folder", depth, tone: "muted" });
      }
      for (const entry of entries) {
        const open = entry.kind === "folder" && expanded.has(entry.path);
        out.push({ type: "entry", path: entry.path, name: entry.name, kind: entry.kind, depth, expanded: open });
        if (open) walk(entry.path, depth + 1);
      }
      if (state.listing.truncated) {
        out.push({ type: "note", path: `${path}/+`, text: "More entries than can be shown", depth, tone: "muted" });
      }
    };
    walk("", 0);
    return out;
  }, [folders, expanded]);

  return { rows, root: folders.get(""), expanded, expand, collapse, reveal, refresh, moved };
}

export type ProjectTree = ReturnType<typeof useProjectTree>;
