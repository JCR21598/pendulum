import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { BuildReport, ProjectPlatform } from "../platform";
import type { Builds, BuildState } from "./builds";
import { Modal } from "./dialogs";
import { isMac, modLabel } from "./keys";

export const useBuildState = (builds: Builds) => useSyncExternalStore(builds.subscribe, builds.state);

export const isRunning = ({ status }: BuildState) => status === "saving" || status === "building";

export const count = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`;

/** How much there is to correct. Like in the list, a failure that no diagnostic is about is an error too. */
export function tally({ outcome, message, diagnostics }: BuildReport): { errors: number; warnings: number } {
  const errors = diagnostics.filter((d) => d.severity === "error").length;
  const unexplained = outcome !== "succeeded" && message !== null ? 1 : 0;
  return { errors: errors + unexplained, warnings: diagnostics.length - errors };
}

/** How a build went, and whether that needs attention. */
export function describeReport(report: BuildReport): [text: string, tone: string] {
  const { errors, warnings } = tally(report);
  switch (report.outcome) {
    case "succeeded":
      return [`Compiled in ${(report.elapsedMs / 1000).toFixed(1)} s${warnings > 0 ? ` · ${count(warnings, "warning")}` : ""}`, "badge-ok"];
    case "failed":
      return [errors > 0 ? `Compile failed: ${count(errors, "error")}` : "Compile failed", "badge-warn"];
    case "timedOut":
      return ["Compile took too long", "badge-warn"];
  }
}

/** How the last build went, or how far the one under way is, and whether that needs attention. */
function describe({ status, again, report }: BuildState): [text: string, tone: string] {
  switch (status) {
    case "idle":
      return ["", ""];
    case "saving":
      return ["Saving…", ""];
    case "building":
      return [again ? "Compiling… then again with your latest changes" : "Compiling…", ""];
    case "succeeded":
    case "failed":
    case "timedOut":
      return report ? describeReport(report) : ["", ""];
    case "cancelled":
      return ["Compile cancelled", ""];
    case "notRun":
      return ["Not compiled", "badge-warn"];
  }
}

/** The Compile and Cancel buttons, and how it goes. */
export function BuildControls({ builds, disabled, onShowProblems }: { builds: Builds; disabled: boolean; onShowProblems(): void }) {
  const state = useBuildState(builds);
  const running = isRunning(state);
  const [text, tone] = describe(state);
  return (
    <div className="build-controls">
      {/* Builds the user didn't ask for aren't announced. */}
      <div className="build-status" aria-live={state.trigger === "manual" ? "polite" : "off"}>
        {text !== "" &&
          (state.report && !running ? (
            <button type="button" className={`badge ${tone}`} title={`Show problems (${modLabel}3)`} onClick={onShowProblems}>
              {text}
            </button>
          ) : (
            <span className={`badge ${tone}`}>{text}</span>
          ))}
      </div>
      {running && (
        <button type="button" onClick={() => builds.cancel()}>
          Cancel
        </button>
      )}
      <button
        type="button"
        className="primary"
        title={`Compile (${modLabel}${isMac ? "↩" : "+Enter"})`}
        disabled={disabled}
        onClick={() => void builds.compile()}
      >
        Compile
      </button>
    </div>
  );
}

/** Why the last build didn't work out, for the status bar. */
export function BuildMessage({
  builds,
  problemsShown,
  onShowProblems,
  onShowLog,
}: {
  builds: Builds;
  /** The problems are on screen, and say it already. */
  problemsShown: boolean;
  onShowProblems(): void;
  onShowLog(): void;
}) {
  const state = useBuildState(builds);
  if (state.message === null || (problemsShown && state.status !== "notRun")) return null;
  return (
    <p className="notice notice-error" role={state.trigger === "manual" ? "alert" : undefined}>
      <span>{state.message}</span>
      <span>
        {state.status !== "notRun" && (
          <>
            <button type="button" className="link-button" onClick={onShowProblems}>
              Show Problems
            </button>
            <button type="button" className="link-button" onClick={onShowLog}>
              Show Log
            </button>
          </>
        )}
        <button type="button" className="link-button" aria-label="Dismiss compile message" onClick={() => builds.dismiss()}>
          ×
        </button>
      </span>
    </p>
  );
}

/** Everything a build printed: the one with this log, or the latest. It can be very long, so it comes in parts. */
export function BuildLogDialog({ core, log, onClose }: { core: ProjectPlatform; log: number | null; onClose(): void }) {
  const [text, setText] = useState("");
  /** Where the next part starts; `null` at the end. */
  const [next, setNext] = useState<number | null>(0);
  const [error, setError] = useState<string | null>(null);
  const [asked, setAsked] = useState(0);
  const from = useRef<{ log: number | null; offset: number }>({ log, offset: 0 });

  useEffect(() => {
    let current = true;
    const { log, offset } = from.current;
    core.readBuildLog(log, offset).then(
      (part) => {
        if (!current) return;
        // Another one when the project was compiled again meanwhile.
        setText((before) => (part.log === log ? before + part.text : part.text));
        setNext(part.next);
        from.current = { log: part.log, offset: part.next ?? offset };
      },
      (error: unknown) => current && setError(error instanceof Error ? error.message : String(error)),
    );
    return () => {
      current = false;
    };
  }, [core, asked]);

  return (
    <Modal title="Build Log" wide onCancel={onClose}>
      {error !== null && (
        <p className="dialog-error" role="alert">
          The log could not be read: {error}
        </p>
      )}
      <pre className="build-log" tabIndex={0} role="region" aria-label="Build log" data-autofocus>
        {text}
      </pre>
      <div className="dialog-actions">
        {next !== null && error === null && (
          <button type="button" disabled={text === ""} onClick={() => setAsked((n) => n + 1)}>
            Show More
          </button>
        )}
        <button type="button" className="primary" onClick={onClose}>
          Close
        </button>
      </div>
    </Modal>
  );
}
