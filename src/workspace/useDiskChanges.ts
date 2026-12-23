import { type RefObject, useCallback, useEffect, useRef } from "react";
import type { ProjectChanges } from "../platform";
import type { ProjectSession } from "./session";

/** Everything may have changed. */
export const EVERYTHING: ProjectChanges = { paths: [], all: true, shared: true };

const NOTHING: ProjectChanges = { paths: [], all: false, shared: false };

const both = (a: ProjectChanges, b: ProjectChanges): ProjectChanges => {
  const all = a.all || b.all;
  return { paths: all ? [] : [...new Set([...a.paths, ...b.paths])], all, shared: a.shared || b.shared };
};

/** How long until watching is tried again after it failed. */
const RETRY_MS = 5_000;

let lastTask = 0;

/**
 * Has `reconcile` look at the disk wherever something may have changed while `session` is open: when the
 * core says so, and everywhere when the window is used again, since on some disks (a network drive,
 * say) nothing is noticed.
 *
 * It looks at one lot of changes at a time, and at what came in meanwhile right after, so the last
 * look is always newer than the last change. Changes from before the project is `ready` wait until it
 * is. Returns a function that asks for a look.
 */
export function useDiskChanges(
  session: ProjectSession | null,
  ready: boolean,
  reconcile: RefObject<(changes: ProjectChanges) => Promise<void>>,
): (changes: ProjectChanges) => void {
  const pending = useRef<{ session: ProjectSession; changes: ProjectChanges } | null>(null);
  /** The session whose changes are being looked at. */
  const looking = useRef<ProjectSession | null>(null);

  const look = useCallback(
    async (at: ProjectSession) => {
      if (looking.current === at) return; // it goes on by itself
      looking.current = at;
      while (!at.ended && pending.current?.session === at) {
        const { changes } = pending.current;
        pending.current = null;
        await reconcile.current(changes).catch((error: unknown) => {
          if (!at.ended) console.error("Changes on disk couldn't be taken in:", error);
        });
      }
      if (looking.current === at) looking.current = null;
    },
    [reconcile],
  );

  const changed = useCallback(
    (changes: ProjectChanges) => {
      if (!session || session.ended) return;
      const before = pending.current?.session === session ? pending.current.changes : NOTHING;
      pending.current = { session, changes: both(before, changes) };
      if (ready) void look(session);
    },
    [session, ready, look],
  );
  const latest = useRef(changed);
  useEffect(() => {
    latest.current = changed;
    if (ready && session) void look(session);
  }, [changed, ready, session, look]);

  useEffect(() => {
    if (!session) return;
    let task = 0;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const failed = (error: unknown) => {
      console.error("The project's files can't be watched:", error);
      latest.current(EVERYTHING);
      retry = setTimeout(watch, RETRY_MS);
    };
    const watch = () => {
      const mine = (task = ++lastTask);
      session.core.watchFiles(mine).catch((error: unknown) => {
        if (task === mine && !session.ended) failed(error);
      });
    };
    // Listening first, so nothing the task sends is missed. An earlier task's events may still come.
    const stop = session.listen(({ task: from, event }) => {
      if (from !== task) return;
      if (event.kind === "files.changed") latest.current(event.data);
      else if (event.kind === "files.watchFailed") failed(event.data);
    });
    watch();
    const onFocus = () => latest.current(EVERYTHING);
    window.addEventListener("focus", onFocus);
    return () => {
      task = 0;
      stop();
      clearTimeout(retry);
      window.removeEventListener("focus", onFocus);
    };
  }, [session]);

  return changed;
}
