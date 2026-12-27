import { useCallback, useEffect, useRef, useState } from "react";
import { type ManagedTexStatus, type Platform, PlatformError } from "../platform";

/** How often to look while something is being done. Nothing says when it changes. */
const WORKING_MS = 400;
/** The same while another window does it, and before trying again when looking failed. */
const ELSEWHERE_MS = 2000;

/** What became of something that was asked for. */
export type TexOutcome = NonNullable<ManagedTexStatus["finished"]>["outcome"];

export interface ManagedTex {
  /** `null` until it is known, and where there is no such thing. */
  readonly status: ManagedTexStatus | null;
  /** Why the last request was refused. */
  readonly error: string | null;
  /** Look how it is now. Another window may have changed it. */
  refresh(): void;
  install(): void;
  /** Resolves once they were added, or not. */
  add(packages: string[]): Promise<TexOutcome>;
  cancel(): void;
  remove(): void;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Whether what is installed may be something else in one status than in the other. */
const differs = (a: ManagedTexStatus, b: ManagedTexStatus) => JSON.stringify(a.installed) !== JSON.stringify(b.installed);

/**
 * The TeX Live that Pendulum installs itself, for all projects. `onChange` is called each time it may be
 * another one than before.
 */
export function useManagedTex(platform: Platform, onChange: () => void): ManagedTex {
  const [status, setStatus] = useState<ManagedTexStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** Counts answers and failures, so that each one leads to the next look. */
  const [looks, setLooks] = useState(0);
  const [failing, setFailing] = useState(false);
  /** Someone waits for the end of an addition, which may have come already. */
  const [awaiting, setAwaiting] = useState(false);
  /** Numbers what is asked and what a request is answered. An older answer says nothing after a newer one. */
  const order = useRef({ last: 0, taken: 0 });
  /** The last answer. */
  const latest = useRef<ManagedTexStatus | null>(null);
  /** Who wants to know how the work with this id ends. */
  const waiting = useRef<{ id: number; resolve(outcome: TexOutcome): void } | null>(null);
  const changed = useRef(onChange);
  useEffect(() => {
    changed.current = onChange;
  });

  const settle = useCallback(() => {
    const finished = latest.current?.finished;
    const waits = waiting.current;
    if (!waits || !finished || finished.id < waits.id) return;
    waiting.current = null;
    setAwaiting(false);
    // If something else was done since, nobody knows any more. Then nothing should follow from it.
    waits.resolve(finished.id === waits.id ? finished.outcome : "cancelled");
  }, []);

  const take = useCallback(
    (next: ManagedTexStatus) => {
      const before = latest.current;
      latest.current = next;
      setStatus(next);
      setFailing(false);
      setLooks((n) => n + 1);
      const ended =
        (before?.work && !next.work) ||
        (before?.busyElsewhere && !next.busyElsewhere) ||
        // Also on the first look: what an interrupted app left may have been put in order since the app started.
        (before?.finished?.id ?? null) !== (next.finished?.id ?? null);
      if (ended || (before && differs(before, next))) changed.current();
      settle();
    },
    [settle],
  );

  /** Ask for something. Resolves to the answer, or `null` if it was refused. */
  const ask = useCallback(
    async (request: () => Promise<ManagedTexStatus>) => {
      setError(null);
      try {
        const next = await request();
        // It is how things are now. What a look under way finds may be from before.
        order.current.taken = ++order.current.last;
        take(next);
        return next;
      } catch (error) {
        setError(message(error));
        setLooks((n) => n + 1);
        return null;
      }
    },
    [take],
  );

  const look = useCallback(() => {
    const at = ++order.current.last;
    platform.readTex().then(
      (next) => {
        if (at > order.current.taken) {
          order.current.taken = at;
          take(next);
        } else {
          setLooks((n) => n + 1); // the next one is still due
        }
      },
      (error: unknown) => {
        // Without one, the UI just doesn't mention it.
        if (error instanceof PlatformError && error.code === "forbidden") return;
        console.error("Pendulum's own TeX Live couldn't be looked at:", error);
        setFailing(true);
        setLooks((n) => n + 1);
      },
    );
  }, [platform, take]);

  useEffect(look, [look]);

  // What was left unfinished may be finished at any moment, by this app or another window.
  const elsewhere = status?.busyElsewhere || failing || (status?.installed?.unfinished.length ?? 0) > 0;
  const pace = status?.work || awaiting ? WORKING_MS : elsewhere ? ELSEWHERE_MS : null;
  useEffect(() => {
    if (pace === null) return;
    const timer = setTimeout(look, pace);
    return () => clearTimeout(timer);
  }, [looks, pace, look]);

  // While nothing is being done, another window can change it too. It had the focus then.
  useEffect(() => {
    window.addEventListener("focus", look);
    return () => window.removeEventListener("focus", look);
  }, [look]);

  const install = useCallback(() => void ask(() => platform.installTex()), [ask, platform]);
  const cancel = useCallback(() => void ask(() => platform.cancelTex()), [ask, platform]);
  const remove = useCallback(() => void ask(() => platform.removeTex()), [ask, platform]);
  const add = useCallback(
    async (packages: string[]): Promise<TexOutcome> => {
      const taken = await ask(() => platform.addTexPackages(packages));
      // It can be over by now.
      const id = taken?.work?.id ?? taken?.finished?.id;
      if (id === undefined) return "failed";
      return new Promise((resolve) => {
        waiting.current?.resolve("cancelled");
        waiting.current = { id, resolve };
        setAwaiting(true);
        settle();
      });
    },
    [ask, platform, settle],
  );
  return { status, error, refresh: look, install, add, cancel, remove };
}
