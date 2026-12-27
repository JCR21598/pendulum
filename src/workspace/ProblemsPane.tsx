import { type FocusEvent, type KeyboardEvent, type Ref, useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";
import { describeReport, isRunning, useBuildState } from "./BuildControls";
import { type Builds, type BuildState, placeOf } from "./builds";
import { modLabel } from "./keys";
import { type Place, type Problem, problemsOf } from "./problems";

export interface ProblemsHandle {
  /** Focus the problem last chosen, or the first one. */
  focus(): void;
  hasFocus(): boolean;
}

/** Which build the problems are of, and `old` when that isn't the project as it is now. */
function headline(state: BuildState): { text: string; old: boolean } {
  const { status, report, outdated } = state;
  const now = isRunning(state)
    ? `Compiling ${state.mainFile ?? "the project"}…`
    : status === "cancelled"
      ? "Compile cancelled."
      : status === "notRun"
        ? "Not compiled."
        : null;
  if (!report) return { text: now ?? "", old: false };
  const time = new Date(state.reportedAt).toLocaleTimeString();
  if (now !== null) return { text: `${now} Showing the build of ${report.mainFile} from ${time}.`, old: true };
  const text = `${report.mainFile} · ${describeReport(report)[0]} · ${time}`;
  return outdated ? { text: `${text} · The project has changed since, so lines may have moved.`, old: true } : { text, old: false };
}

function nothing({ status, report }: BuildState): string {
  if (report) return "No problems found.";
  if (status === "idle") return "Compile the project to see its errors and warnings here.";
  return status === "saving" || status === "building" ? "Compiling…" : "There is no finished build to show yet.";
}

/** Every place is a button, and so is a problem without one. `starts`: how many come before each problem's. */
function numbered(problems: Problem[]) {
  const starts: number[] = [];
  let count = 0;
  for (const { places } of problems) {
    starts.push(count);
    count += Math.max(places.length, 1);
  }
  return { problems, starts, count };
}

const buttonsIn = (body: HTMLElement | null) => [...(body?.querySelectorAll<HTMLButtonElement>("button") ?? [])];

/** Focus the button Tab stops at, or the pane itself when it lists nothing. */
const focusIn = (body: HTMLElement | null) => (buttonsIn(body).find((b) => b.tabIndex === 0) ?? body)?.focus();

/**
 * What the last finished build found, each problem leading to its place in the source. The arrow
 * keys move between problems, and Enter goes to the one with the focus.
 */
export function ProblemsPane({
  builds,
  onGoTo,
  onShowLog,
  onClose,
  ref,
}: {
  builds: Builds;
  onGoTo(place: Place): void;
  onShowLog(): void;
  onClose(): void;
  ref?: Ref<ProblemsHandle>;
}) {
  const state = useBuildState(builds);
  const { report, status } = state;
  const { problems, starts, count } = useMemo(() => numbered(report ? problemsOf(report) : []), [report]);
  /** Which button Tab stops at, counting all of the list's. */
  const [at, setAt] = useState(0);
  const stop = Math.min(at, Math.max(count - 1, 0));
  const bodyRef = useRef<HTMLDivElement>(null);
  /** The focus was here last, so it comes back when what had it goes away. */
  const focused = useRef(false);
  const buttons = () => buttonsIn(bodyRef.current);

  useImperativeHandle(ref, () => ({
    focus: () => focusIn(bodyRef.current),
    hasFocus: () => !!bodyRef.current?.closest("section")?.contains(document.activeElement),
  }));

  // A newer build can have fewer problems than the one whose list had the focus, or the first ones.
  useEffect(() => {
    const now = document.activeElement;
    if (focused.current && (now === document.body || now === bodyRef.current)) focusIn(bodyRef.current);
  }, [problems]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const all = buttons();
    const from = all.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: from + 1, ArrowUp: from - 1, Home: 0, End: all.length - 1 }[event.key];
    if (to === undefined || all.length === 0) return;
    event.preventDefault();
    all[Math.min(Math.max(to, 0), all.length - 1)]!.focus();
  };
  const onFocus = (event: FocusEvent) => {
    focused.current = true;
    const i = buttons().indexOf(event.target as HTMLButtonElement);
    if (i !== -1) setAt(i);
  };
  const onBlur = ({ relatedTarget }: FocusEvent) => {
    if (relatedTarget !== null && !bodyRef.current?.contains(relatedTarget)) focused.current = false;
  };

  const { text, old } = headline(state);
  return (
    <section className="pane" aria-labelledby="problems-title">
      <header className="pane-header">
        <h2 id="problems-title" className="pane-title problems-title">
          Problems
        </h2>
        <span id="problems-build" className="pane-note problems-build" title={text}>
          {text}
        </span>
        <div className="pane-actions">
          {(report !== null || (status !== "idle" && status !== "notRun")) && (
            <button type="button" className="icon-button" title="Everything the build printed" onClick={onShowLog}>
              Show Log
            </button>
          )}
          <button type="button" className="icon-button" title="Close" aria-label="Close problems" onClick={onClose}>
            <span aria-hidden="true">×</span>
          </button>
        </div>
        <span className="pane-hint" aria-hidden="true">
          <kbd>{modLabel}</kbd>
          <kbd>3</kbd>
        </span>
      </header>
      <div ref={bodyRef} className="problems" data-old={old || undefined} tabIndex={-1} onFocus={onFocus} onBlur={onBlur}>
        {count === 0 ? (
          <p className="pane-message">{nothing(state)}</p>
        ) : (
          <ul aria-label="Errors and warnings" aria-describedby="problems-build" onKeyDown={onKeyDown}>
            {/* By number, so the focus stays in the list when a newer build replaces it. */}
            {problems.map((problem, i) => (
              <ProblemItem key={i} problem={problem} stop={stop - starts[i]!} onGoTo={onGoTo} onShowLog={onShowLog} />
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}

function ProblemItem({
  problem: { severity, message, places },
  stop,
  onGoTo,
  onShowLog,
}: {
  problem: Problem;
  /** Which of its buttons Tab stops at, if it is one of these. */
  stop: number;
  onGoTo(place: Place): void;
  onShowLog(): void;
}) {
  const [first, ...others] = places;
  const kind = severity === "error" ? "Error:" : "Warning:";
  return (
    <li className={`problem problem-${severity}`}>
      <button type="button" className="problem-main" tabIndex={stop === 0 ? 0 : -1} onClick={() => (first ? onGoTo(first) : onShowLog())}>
        <span className="problem-icon" aria-hidden="true">
          {severity === "error" ? "✕" : "!"}
        </span>
        <span className="visually-hidden">{kind}</span>{" "}
        <span className="problem-message">{message}</span>{" "}
        <span className="problem-place">{first ? placeOf(first) : "Show Log"}</span>
      </button>
      {others.length > 0 && (
        <div className="problem-others">
          <span>Also in</span>
          {others.map((place, i) => (
            <button key={i} type="button" className="link-button" tabIndex={stop === i + 1 ? 0 : -1} onClick={() => onGoTo(place)}>
              <span className="visually-hidden">
                {kind} {message} Also in
              </span>{" "}
              {placeOf(place)}
            </button>
          ))}
        </div>
      )}
    </li>
  );
}
