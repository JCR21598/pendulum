import { type KeyboardEvent, type MouseEvent, type Ref, useImperativeHandle, useLayoutEffect, useRef } from "react";
import { EDITOR_PANEL_ID } from "./EditorPane";
import { modLabel } from "./keys";
import { nameOf, parentOf } from "./tree/paths";

export interface TabsHandle {
  focus(): void;
  hasFocus(): boolean;
}

export const tabId = (index: number) => `editor-tab-${index}`;

/**
 * Each tab's label: the file name, followed by its folder when another open file has the same
 * name (two `intro.tex` files in different chapters).
 */
export function tabLabels(paths: readonly string[]): Map<string, string> {
  const counts = new Map<string, number>();
  for (const path of paths) counts.set(nameOf(path), (counts.get(nameOf(path)) ?? 0) + 1);
  return new Map(
    paths.map((path) => {
      const name = nameOf(path);
      const folder = parentOf(path);
      return [path, (counts.get(name) ?? 0) > 1 && folder !== "" ? `${name} — ${folder}` : name];
    }),
  );
}

/**
 * The open files as tabs, in the order they were opened. Follows the ARIA tabs pattern: one tab
 * is in the tab order, arrow keys, Home and End move between tabs and show each as they go, and
 * Delete closes the focused tab. A middle click closes a tab too.
 */
export function EditorTabs({
  paths,
  active,
  dirty,
  onSelect,
  onClose,
  ref,
}: {
  paths: readonly string[];
  active: string | null;
  dirty: ReadonlySet<string>;
  onSelect(path: string): void;
  onClose(path: string): void;
  ref?: Ref<TabsHandle>;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  const tabs = useRef(new Map<string, HTMLButtonElement>());
  /** A tab that should take focus once it is the selected one (after an arrow key). */
  const focusNext = useRef<string | null>(null);
  /** A tab closed from the keyboard: once it is gone, focus moves to the tab shown instead. */
  const closedByKey = useRef<string | null>(null);

  useImperativeHandle(
    ref,
    () => ({
      focus: () => (active !== null ? tabs.current.get(active)?.focus() : undefined),
      hasFocus: () => !!listRef.current?.contains(document.activeElement),
    }),
    [active],
  );

  useLayoutEffect(() => {
    if (focusNext.current !== null && focusNext.current === active) {
      tabs.current.get(active)?.focus();
      focusNext.current = null;
    }
    if (closedByKey.current !== null && !paths.includes(closedByKey.current)) {
      if (active !== null) tabs.current.get(active)?.focus();
      closedByKey.current = null;
    }
  });

  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>, path: string) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const i = paths.indexOf(path);
    const n = paths.length;
    const next = {
      ArrowRight: paths[(i + 1) % n],
      ArrowLeft: paths[(i - 1 + n) % n],
      Home: paths[0],
      End: paths[n - 1],
    }[event.key];
    if (event.key === "Delete") {
      event.preventDefault();
      closedByKey.current = path;
      onClose(path);
    } else if (next !== undefined) {
      event.preventDefault();
      focusNext.current = next;
      onSelect(next);
    }
  };

  const onAuxClick = (event: MouseEvent, path: string) => {
    if (event.button !== 1) return;
    event.preventDefault();
    onClose(path);
  };

  const labels = tabLabels(paths);
  return (
    <div ref={listRef} role="tablist" aria-label="Open files" className="tabs">
      {paths.map((path, i) => {
        const selected = path === active;
        const label = labels.get(path) ?? path;
        const isDirty = dirty.has(path);
        return (
          <div key={path} className="tab" data-selected={selected || undefined}>
            <button
              ref={(el) => {
                if (el) tabs.current.set(path, el);
                return () => void tabs.current.delete(path);
              }}
              type="button"
              role="tab"
              id={tabId(i)}
              className="tab-button"
              aria-selected={selected}
              aria-controls={selected ? EDITOR_PANEL_ID : undefined}
              aria-label={isDirty ? `${label}, unsaved changes` : label}
              tabIndex={selected ? 0 : -1}
              title={path}
              onClick={() => onSelect(path)}
              onKeyDown={(event) => onKeyDown(event, path)}
              onMouseDown={(event) => event.button === 1 && event.preventDefault()}
              onAuxClick={(event) => onAuxClick(event, path)}
            >
              <span className="tab-name">{label}</span>
              {isDirty && (
                <span className="unsaved tab-dirty" aria-hidden="true">
                  ●
                </span>
              )}
            </button>
            <button
              type="button"
              className="tab-close"
              tabIndex={-1}
              aria-label={`Close ${label}`}
              title={`Close (${modLabel}W)`}
              onClick={() => onClose(path)}
            >
              ×
            </button>
          </div>
        );
      })}
    </div>
  );
}
