import { type KeyboardEvent, useEffect, useRef, useState } from "react";
import type { Platform, RecentProject, WorkspaceInfo } from "../platform";

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

/**
 * Open Folder… shows the native folder picker; Recent lists projects opened before, with folders
 * that no longer exist marked so they can be removed from the list. Both go through
 * `confirmSwitch`, which asks first when there are unsaved changes, and report the switch through
 * `onSwitching` so the workspace can stop taking edits until it is settled.
 */
export function ProjectMenu({
  platform,
  location,
  revision,
  switching,
  confirmSwitch,
  onSwitching,
  onOpened,
  onError,
}: {
  platform: Platform;
  /** The open project's folder, so it can be marked in the list. */
  location: string | null;
  /** Another number each time another running app may have changed the list, which is then read again. */
  revision: number;
  /** A project is opening: the menu is disabled until it is. */
  switching: boolean;
  confirmSwitch(run: () => void): void;
  /** A switch started (`true`), or ended without opening anything (`false`). */
  onSwitching(on: boolean): void;
  onOpened(info: WorkspaceInfo): void;
  onError(message: string): void;
}) {
  const [recent, setRecent] = useState<RecentProject[] | null>(null);
  const [open, setOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);

  const choose = () =>
    confirmSwitch(() => {
      onSwitching(true);
      platform.chooseProject().then(
        (info) => (info ? onOpened(info) : onSwitching(false)),
        (error: unknown) => {
          onSwitching(false);
          onError(`The folder could not be opened: ${message(error)}`);
        },
      );
    });

  const openRecent = (project: RecentProject) => {
    setOpen(false);
    confirmSwitch(() => {
      onSwitching(true);
      platform.openRecentProject(project.path).then(onOpened, (error: unknown) => {
        onSwitching(false);
        onError(`${project.name} could not be opened: ${message(error)}`);
        void platform.recentProjects().then(setRecent, () => {});
      });
    });
  };

  const forget = (project: RecentProject) => {
    platform.forgetRecentProject(project.path).then(setRecent, (error: unknown) => onError(message(error)));
  };

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    platform.recentProjects().then(
      (list) => !cancelled && setRecent(list),
      (error: unknown) => !cancelled && onError(`Recent projects could not be loaded: ${message(error)}`),
    );
    const onPointer = (event: MouseEvent) => {
      const target = event.target as Node;
      if (!menuRef.current?.contains(target) && !buttonRef.current?.contains(target)) setOpen(false);
    };
    document.addEventListener("mousedown", onPointer);
    return () => {
      cancelled = true;
      document.removeEventListener("mousedown", onPointer);
    };
  }, [open, platform, onError, revision]);

  // Focus the first item once the list has loaded, and when the focused one is gone from it.
  useEffect(() => {
    if (open && recent && !menuRef.current?.contains(document.activeElement)) {
      menuRef.current?.querySelector<HTMLButtonElement>("button:not([disabled])")?.focus();
    }
  }, [open, recent]);

  const onMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const buttons = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>("button:not([disabled])") ?? [])];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      buttons[(index + step + buttons.length) % buttons.length]?.focus();
    } else if (event.key === "Escape") {
      event.preventDefault();
      setOpen(false);
      buttonRef.current?.focus();
    }
  };

  return (
    <div className="project-menu">
      <button type="button" disabled={switching} onClick={choose}>
        Open Folder…
      </button>
      <button
        ref={buttonRef}
        type="button"
        disabled={switching}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        Recent <span aria-hidden="true">▾</span>
      </button>
      {open && (
        <div ref={menuRef} role="menu" aria-label="Recent projects" className="menu recent-menu" onKeyDown={onMenuKeyDown}>
          {recent === null && <p className="menu-note">Loading…</p>}
          {recent?.length === 0 && <p className="menu-note">No recent projects yet. Use Open Folder… to open one.</p>}
          {recent?.map((project) =>
            project.available ? (
              <button
                key={project.path}
                type="button"
                role="menuitem"
                tabIndex={-1}
                className="recent-item"
                disabled={project.path === location}
                onClick={() => openRecent(project)}
              >
                <span className="recent-name">
                  {project.name}
                  {project.path === location && <span className="recent-tag"> (open)</span>}
                </span>
                <span className="recent-path">{project.path}</span>
              </button>
            ) : (
              <div key={project.path} className="recent-item recent-missing" role="none">
                <span className="recent-name">
                  {project.name} <span className="recent-tag">(folder not found)</span>
                </span>
                <span className="recent-path">{project.path}</span>
                <button type="button" role="menuitem" tabIndex={-1} className="link-button" onClick={() => forget(project)}>
                  Remove {project.name} from the list
                </button>
              </div>
            ),
          )}
        </div>
      )}
    </div>
  );
}
