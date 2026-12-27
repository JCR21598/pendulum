import { useCallback, useEffect, useRef, useState } from "react";
import { type ManagedTexStatus, type ManagedTexWork, type Platform } from "../platform";

/** How often to look while something is being done. Nothing says when it changes. */
const WORKING_MS = 400;
/** The same while another window does it. */
const ELSEWHERE_MS = 2000;

/** What became of something that was asked for. */
export type TexOutcome = "done" | "failed" | "cancelled";

export interface ManagedTex {
  /** `null` until it is known, and where there is no such thing. */
  readonly status: ManagedTexStatus | null;
  /** Why the last request was refused. */
  readonly error: string | null;
  install(): void;
  /** Resolves once they were added, or not. */
  add(packages: string[]): Promise<TexOutcome>;
  cancel(): void;
  remove(): void;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * The TeX Live that Pendulum installs itself, for all projects. `onChange` is called each time it may be
 * another one than before.
 */
export function useManagedTex(platform: Platform, onChange: () => void): ManagedTex {
  const [status, setStatus] = useState<ManagedTexStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** Counts answers, so that each one leads to the next look. */
  const [looks, setLooks] = useState(0);
  /** Counts requests, so that what was asked before one doesn't count after it. */
  const asked = useRef(0);
  /** What was being done the last time anyone looked. */
  const before = useRef<{ work: ManagedTexWork | null; elsewhere: boolean }>({ work: null, elsewhere: false });
  const waiting = useRef<((outcome: TexOutcome) => void) | null>(null);
  const changed = useRef(onChange);
  useEffect(() => {
    changed.current = onChange;
  });

  const take = useCallback((next: ManagedTexStatus) => {
    const { work, elsewhere } = before.current;
    before.current = { work: next.work, elsewhere: next.busyElsewhere };
    setStatus(next);
    setLooks((n) => n + 1);
    if ((work && !next.work) || (elsewhere && !next.busyElsewhere)) changed.current();
    if (work && !next.work) {
      waiting.current?.(next.problem ? "failed" : work.cancelling ? "cancelled" : "done");
      waiting.current = null;
    }
  }, []);

  /** Ask for something. Resolves whether it was taken on. */
  const ask = useCallback(
    async (request: () => Promise<ManagedTexStatus>) => {
      asked.current++;
      setError(null);
      try {
        const next = await request();
        // It is under way now, even if it was over before anyone looked.
        if (next.work === null && before.current.work === null) changed.current();
        take(next);
        return true;
      } catch (error) {
        setError(message(error));
        setLooks((n) => n + 1);
        return false;
      }
    },
    [take],
  );

  const pace = status?.work ? WORKING_MS : status?.busyElsewhere ? ELSEWHERE_MS : null;
  useEffect(() => {
    if (looks > 0 && pace === null) return;
    let current = true;
    const look = () => {
      const at = asked.current;
      platform.readTex().then(
        (next) => current && at === asked.current && take(next),
        // Without one, the UI just doesn't mention it.
        (error: unknown) => current && console.error("Pendulum's own TeX Live couldn't be looked at:", error),
      );
    };
    if (pace === null) look();
    const timer = pace === null ? undefined : setTimeout(look, pace);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [platform, looks, pace, take]);

  const install = useCallback(() => void ask(() => platform.installTex()), [ask, platform]);
  const cancel = useCallback(() => void ask(() => platform.cancelTex()), [ask, platform]);
  const remove = useCallback(() => void ask(() => platform.removeTex()), [ask, platform]);
  const add = useCallback(
    async (packages: string[]): Promise<TexOutcome> => {
      const outcome = new Promise<TexOutcome>((resolve) => (waiting.current = resolve));
      return (await ask(() => platform.addTexPackages(packages))) ? outcome : "failed";
    },
    [ask, platform],
  );
  return { status, error, install, add, cancel, remove };
}
