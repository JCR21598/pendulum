import { useCallback, useEffect, useRef, useState } from "react";
import type { Platform } from "../platform";

/** What the app needs from the workspace to close without losing anything. */
export interface ClosingWork {
  /** Resolves once every write under way is done; `null` when there is none. */
  settling(): Promise<void> | null;
  /** Open files with unsaved changes. */
  unsaved(): string[];
  /** Save `paths` and tell the user how it went. Resolves whether everything was written. */
  save(paths: string[]): Promise<boolean>;
  /** The user chose to lose the unsaved changes: don't offer to recover them. */
  discard(): Promise<void> | null;
  /** The app could not be closed. */
  failed(error: unknown): void;
}

/**
 * - `finishing`: waiting for writes that were already under way;
 * - `asking`: these files have unsaved changes, and the user decides;
 * - `saving`: the user chose to save them.
 */
export type Closing = { phase: "finishing" } | { phase: "asking" | "saving"; unsaved: string[] };

/**
 * Handles requests to quit the app or close its window. The app closes only once nothing is being
 * written and nothing is unsaved, or the user chose to lose it. Cancelling, or a save that fails,
 * leaves everything as it was.
 */
export function useClosing(platform: Platform, work: { readonly current: ClosingWork }) {
  const [closing, setClosing] = useState<Closing | null>(null);
  /** The request being handled, or `null`. A step of an earlier request does nothing any more. */
  const current = useRef<symbol | null>(null);

  const stop = useCallback(() => {
    current.current = null;
    setClosing(null);
  }, []);

  const close = useCallback(async () => {
    try {
      await platform.confirmClose();
    } catch (error) {
      work.current.failed(error);
    }
    stop();
  }, [platform, work, stop]);

  /** Close if nothing is left to save, else ask. Waits for writes under way: one may still fail. */
  const proceed = useCallback(async () => {
    const request = current.current;
    for (let settling = work.current.settling(); settling; settling = work.current.settling()) {
      setClosing({ phase: "finishing" });
      await settling;
      if (current.current !== request) return;
    }
    const unsaved = work.current.unsaved();
    if (unsaved.length > 0) setClosing({ phase: "asking", unsaved });
    else await close();
  }, [work, close]);

  useEffect(
    () =>
      platform.onCloseRequested(() => {
        if (current.current) return; // already asking
        current.current = Symbol("close request");
        void proceed();
      }),
    [platform, proceed],
  );

  const save = useCallback(async () => {
    const request = current.current;
    const unsaved = work.current.unsaved();
    setClosing({ phase: "saving", unsaved });
    const saved = await work.current.save(unsaved);
    if (current.current !== request) return; // cancelled meanwhile
    if (saved) await proceed();
    else stop();
  }, [work, proceed, stop]);

  /** Close without saving, or without waiting for writes under way. */
  const discard = useCallback(async () => {
    // What is still being written may fail, so then its recovery copy stays.
    if (closing?.phase === "asking") await work.current.discard();
    await close();
  }, [closing, work, close]);

  return { closing, save, discard, cancel: stop };
}
