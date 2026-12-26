import { type KeyboardEvent, type Ref, useEffect, useImperativeHandle, useLayoutEffect, useRef, useState } from "react";
import type { EntryKind } from "../../platform";
import { hasMod, modLabel } from "../keys";
import { parentOf } from "./paths";
import type { ProjectTree, TreeRow } from "./useProjectTree";

/** What the tree asks the workspace to do. `path` is `null` for the project folder itself. */
export type TreeCommand = "open" | "newFile" | "newFolder" | "rename" | "trash" | "setMain" | "refresh";

export interface TreeHandle {
  focus(): void;
  hasFocus(): boolean;
}

type EntryRow = Extract<TreeRow, { type: "entry" }>;

interface MenuState {
  x: number;
  y: number;
  /** The entry the menu is for; `null` for the project folder. */
  row: EntryRow | null;
}

const LABELS: Record<TreeCommand, string> = {
  open: "Open",
  newFile: "New File…",
  newFolder: "New Folder…",
  rename: "Rename or Move…",
  trash: "Move to Trash",
  setMain: "Set as Main File",
  refresh: "Refresh",
};

/** What there is to do in a project that can only be read. */
const READING: ReadonlySet<TreeCommand> = new Set<TreeCommand>(["open", "refresh"]);

function commandsFor(row: EntryRow | null, mainFile: string | null): TreeCommand[] {
  if (!row) return ["newFile", "newFolder", "refresh"];
  if (row.kind === "folder") return ["newFile", "newFolder", "rename", "trash"];
  if (row.kind === "unavailable") return ["rename", "trash"];
  const tex = row.name.toLowerCase().endsWith(".tex");
  return ["open", ...(tex && row.path !== mainFile ? (["setMain"] as const) : []), "rename", "trash"];
}

const UNAVAILABLE_HINT: Record<EntryKind, string | undefined> = {
  file: undefined,
  folder: undefined,
  unavailable:
    "Pendulum can't open this: it is a link to a folder (open the folder itself instead), a link that leads outside the project or nowhere, or its name can't be used.",
};

/**
 * The project's files and folders as an accessible tree. Arrow keys move and open folders, Enter
 * opens, F2 renames, Delete moves to the Trash, and Shift+F10 or the context-menu key opens the same
 * menu as a right click.
 */
export function FileTree({
  tree,
  projectName,
  selected,
  onSelect,
  activePath,
  mainFile,
  dirty,
  readOnly,
  onCommand,
  ref,
}: {
  tree: ProjectTree;
  projectName: string;
  selected: string | null;
  onSelect(path: string): void;
  activePath: string | null;
  mainFile: string | null;
  dirty: ReadonlySet<string>;
  /** Nothing in the project can be changed here. */
  readOnly: boolean;
  onCommand(command: TreeCommand, path: string | null, kind?: EntryKind): void;
  ref?: Ref<TreeHandle>;
}) {
  const items = useRef(new Map<string, HTMLLIElement>());
  const listRef = useRef<HTMLUListElement>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const entries = tree.rows.filter((row): row is EntryRow => row.type === "entry");
  const current = entries.find((row) => row.path === selected) ?? null;
  const focusTarget = current?.path ?? entries[0]?.path ?? null;
  const wantsFocus = useRef(false);

  useImperativeHandle(ref, () => ({
    focus: () => (focusTarget !== null ? items.current.get(focusTarget)?.focus() : listRef.current?.focus()),
    hasFocus: () => !!listRef.current?.contains(document.activeElement),
  }));

  // Keyboard moves change the selection; focus follows once the row is rendered.
  useLayoutEffect(() => {
    if (wantsFocus.current && selected !== null) {
      items.current.get(selected)?.focus();
      wantsFocus.current = false;
    }
  });

  const select = (path: string) => {
    wantsFocus.current = true;
    onSelect(path);
  };

  const activate = (row: EntryRow) => {
    if (row.kind === "folder") (row.expanded ? tree.collapse : tree.expand)(row.path);
    else if (row.kind === "file") onCommand("open", row.path, row.kind);
  };

  const menuCommands = (row: EntryRow | null) => commandsFor(row, mainFile).filter((command) => !readOnly || READING.has(command));
  const openMenu = (row: EntryRow | null, x: number, y: number) => {
    if (menuCommands(row).length > 0) setMenu({ row, x, y });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLUListElement>) => {
    if (!current) {
      if (event.key === "ArrowDown" && entries[0]) {
        event.preventDefault();
        select(entries[0].path);
      }
      return;
    }
    const index = entries.indexOf(current);
    const mod = hasMod(event);
    const go = (row: EntryRow | undefined) => {
      event.preventDefault();
      if (row) select(row.path);
    };
    switch (event.key) {
      case "ArrowDown":
        return go(entries[index + 1]);
      case "ArrowUp":
        return go(entries[index - 1]);
      case "Home":
        return go(entries[0]);
      case "End":
        return go(entries[entries.length - 1]);
      case "ArrowRight": {
        event.preventDefault();
        const next = entries[index + 1];
        if (current.kind === "folder" && !current.expanded) tree.expand(current.path);
        else if (current.kind === "folder" && next?.depth === current.depth + 1) select(next.path);
        return;
      }
      case "ArrowLeft":
        event.preventDefault();
        if (current.kind === "folder" && current.expanded) tree.collapse(current.path);
        else if (current.depth > 0) select(parentOf(current.path));
        return;
      case "Enter":
        event.preventDefault();
        return activate(current);
      case "F2":
        event.preventDefault();
        if (!readOnly) onCommand("rename", current.path, current.kind);
        return;
      case "Delete":
        event.preventDefault();
        if (!readOnly) onCommand("trash", current.path, current.kind);
        return;
      case "Backspace":
        if (mod) {
          event.preventDefault();
          if (!readOnly) onCommand("trash", current.path, current.kind);
        }
        return;
      case "ContextMenu":
      case "F10":
        if (event.key === "F10" && !event.shiftKey) return;
        event.preventDefault();
        {
          const box = items.current.get(current.path)?.getBoundingClientRect();
          openMenu(current, (box?.left ?? 0) + 24, (box?.bottom ?? 0) + 2);
        }
        return;
    }
  };

  return (
    <section className="pane tree-pane" aria-labelledby="files-title">
      <header className="pane-header">
        <h2 id="files-title" className="pane-title">
          Files
        </h2>
        <div className="tree-toolbar">
          <button type="button" className="icon-button" title="New file" aria-label="New file" disabled={readOnly} onClick={() => onCommand("newFile", folderFor(current))}>
            <span aria-hidden="true">＋</span>
          </button>
          <button type="button" className="icon-button" title="New folder" aria-label="New folder" disabled={readOnly} onClick={() => onCommand("newFolder", folderFor(current))}>
            <span aria-hidden="true">⊞</span>
          </button>
          <button type="button" className="icon-button" title="Refresh" aria-label="Refresh files" onClick={() => onCommand("refresh", null)}>
            <span aria-hidden="true">↻</span>
          </button>
        </div>
      </header>
      {tree.root?.status === "error" ? (
        <p className="pane-message" role="alert">
          The project folder could not be listed: {tree.root.message}
        </p>
      ) : (
        <ul
          ref={listRef}
          role="tree"
          aria-label={`Files in ${projectName}`}
          aria-busy={tree.root?.status !== "loaded"}
          className="tree"
          tabIndex={focusTarget === null ? 0 : -1}
          onKeyDown={onKeyDown}
          onContextMenu={(event) => {
            if (event.target !== event.currentTarget) return;
            event.preventDefault();
            openMenu(null, event.clientX, event.clientY);
          }}
        >
          {tree.rows.map((row) =>
            row.type === "note" ? (
              <li key={row.path} role="none" className={`tree-note tree-note-${row.tone}`} style={{ paddingLeft: indent(row.depth) }}>
                {row.text}
              </li>
            ) : (
              <li
                key={row.path}
                ref={(el) => {
                  if (el) items.current.set(row.path, el);
                  else items.current.delete(row.path);
                }}
                role="treeitem"
                aria-level={row.depth + 1}
                aria-expanded={row.kind === "folder" ? row.expanded : undefined}
                aria-selected={row.path === selected}
                aria-current={row.path === activePath ? "page" : undefined}
                tabIndex={row.path === focusTarget ? 0 : -1}
                title={UNAVAILABLE_HINT[row.kind]}
                className={`tree-item tree-${row.kind}${row.path === activePath ? " tree-active" : ""}`}
                style={{ paddingLeft: indent(row.depth) }}
                onClick={(event) => {
                  event.currentTarget.focus();
                  onSelect(row.path);
                  activate(row);
                }}
                onContextMenu={(event) => {
                  event.preventDefault();
                  event.stopPropagation();
                  onSelect(row.path);
                  openMenu(row, event.clientX, event.clientY);
                }}
              >
                <span className="tree-icon" aria-hidden="true">
                  {row.kind === "folder" ? (row.expanded ? "▾" : "▸") : row.kind === "file" ? "·" : "⤳"}
                </span>
                <span className="tree-name">{row.name}</span>
                {row.path === mainFile && <span className="tree-badge">main</span>}
                {dirty.has(row.path) && (
                  <span className="unsaved">
                    <span aria-hidden="true"> ●</span>
                    <span className="visually-hidden">, unsaved changes</span>
                  </span>
                )}
              </li>
            ),
          )}
        </ul>
      )}
      {menu && (
        <ContextMenu
          menu={menu}
          commands={menuCommands(menu.row)}
          onClose={() => {
            setMenu(null);
            if (menu.row) items.current.get(menu.row.path)?.focus();
          }}
          onCommand={(command) => {
            setMenu(null);
            onCommand(command, menu.row?.path ?? null, menu.row?.kind);
          }}
        />
      )}
      <p className="pane-footer" aria-hidden="true">
        <kbd>{modLabel}</kbd>
        <kbd>0</kbd> files
        {!readOnly && (
          <>
            {" "}
            · <kbd>F2</kbd> rename · <kbd>Del</kbd> trash
          </>
        )}
      </p>
    </section>
  );
}

/** Where a new file goes: inside the selected folder, or next to the selected file. */
function folderFor(row: EntryRow | null): string | null {
  if (!row) return null;
  const folder = row.kind === "folder" ? row.path : parentOf(row.path);
  return folder === "" ? null : folder;
}

const indent = (depth: number) => `${8 + depth * 14}px`;

function ContextMenu({
  menu,
  commands,
  onClose,
  onCommand,
}: {
  menu: MenuState;
  commands: TreeCommand[];
  onClose(): void;
  onCommand(command: TreeCommand): void;
}) {
  const ref = useRef<HTMLUListElement>(null);
  const close = useRef(onClose);
  useEffect(() => {
    close.current = onClose;
  });

  // Focus the first item once, and close on a click anywhere else.
  useEffect(() => {
    ref.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const onPointer = (event: MouseEvent) => {
      if (!ref.current?.contains(event.target as Node)) close.current();
    };
    document.addEventListener("mousedown", onPointer);
    return () => document.removeEventListener("mousedown", onPointer);
  }, []);

  const onKeyDown = (event: KeyboardEvent<HTMLUListElement>) => {
    const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      buttons[(index + step + buttons.length) % buttons.length]?.focus();
    } else if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      onClose();
    }
  };

  return (
    <ul
      ref={ref}
      role="menu"
      aria-label={menu.row ? `Actions for ${menu.row.name}` : "Project actions"}
      className="menu"
      style={{ left: menu.x, top: menu.y }}
      onKeyDown={onKeyDown}
    >
      {commands.map((command) => (
        <li key={command} role="none">
          <button
            type="button"
            role="menuitem"
            tabIndex={-1}
            className={command === "trash" ? "menu-danger" : undefined}
            onClick={() => onCommand(command)}
          >
            {LABELS[command]}
          </button>
        </li>
      ))}
    </ul>
  );
}
