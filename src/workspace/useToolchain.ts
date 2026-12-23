import { useCallback, useEffect, useState } from "react";
import type { ProjectEvent, ToolchainProgress } from "../platform";
import type { ToolchainState } from "./CompileSettings";
import type { ProjectSession } from "./session";

interface Check {
  /** The last result. It stays while the toolchain is checked again. */
  result: ToolchainState;
  /** The round `result` is from. A later one is still under way. */
  round: number | null;
  /** How far the check under way is, once that is known. */
  progress: ToolchainProgress | null;
}

const NOT_CHECKED: Check = { result: null, round: null, progress: null };

/** The check after an event from its `round`. Doesn't compile until every kind of event has its answer. */
function afterEvent(check: Check, event: ProjectEvent, round: number): Check {
  switch (event.kind) {
    case "toolchain.progress":
      return { ...check, progress: event.data };
    case "toolchain.detected":
      return { result: event.data, round, progress: null };
    case "toolchain.failed":
      return { result: "error", round, progress: null };
    case "build.started":
    case "build.finished":
    case "build.failed":
    case "files.changed":
    case "files.watchFailed":
      return check; // another task's
  }
}

const report = (error: unknown) => console.error("The TeX installation couldn't be checked:", error);

let lastTask = 0;

/**
 * The TeX installation, checked against the project open in `session`: when it opens, and again
 * after each `recheck`. What was found for one project is never shown for another.
 */
export function useToolchain(session: ProjectSession | null) {
  const [check, setCheck] = useState(NOT_CHECKED);
  /** Counts the checks asked for. */
  const [round, setRound] = useState(0);

  // Reset while rendering, so no frame shows another project's result.
  const [shownFor, setShownFor] = useState(session);
  if (shownFor !== session) {
    setShownFor(session);
    setCheck(NOT_CHECKED);
  }

  useEffect(() => {
    if (!session) return;
    const task = ++lastTask;
    // Listening first, so nothing the task sends is missed. An earlier task's events may still come.
    let current = true;
    const stop = session.listen((event) => {
      if (event.task !== task) return;
      if (event.event.kind === "toolchain.failed") report(event.event.data);
      setCheck((check) => afterEvent(check, event.event, round));
    });
    session.core.detectToolchain(task).catch((error: unknown) => {
      if (!current || session.ended) return;
      report(error);
      setCheck({ result: "error", round, progress: null });
    });
    return () => {
      current = false;
      stop();
    };
  }, [session, round]);

  const recheck = useCallback(() => setRound((n) => n + 1), []);
  return { result: check.result, progress: check.progress, checking: check.round !== round, recheck };
}
