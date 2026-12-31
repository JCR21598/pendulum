import { type KeyboardEvent, type ReactNode, type Ref, type RefObject, useImperativeHandle, useLayoutEffect, useRef } from "react";
import type { BuildReport } from "../platform";
import { count, tally, useBuildState } from "./BuildControls";
import type { Builds, BuildState } from "./builds";
import { nextTab } from "./keys";
import type { Place } from "./problems";
import { type ProblemsHandle, ProblemsPane } from "./ProblemsPane";

export type PreviewTab = "pdf" | "problems";

const TABS: readonly PreviewTab[] = ["pdf", "problems"];
const buttonId = (tab: PreviewTab) => `preview-tab-${tab}`;
const panelId = (tab: PreviewTab) => `preview-panel-${tab}`;

export interface PreviewHandle {
  /** Focus what is shown: the PDF or the problems. */
  focus(): void;
  hasFocus(): boolean;
}

/**
 * The tab a finished build brings up, or `null` to leave it. `before` is how things were until then. The
 * problems take the place of the PDF when a build the user asked for fails, or when there is no PDF to
 * look at, and the PDF is back once the project compiles again. A build that started by itself doesn't
 * take the PDF away: while typing, every other one can fail.
 */
export function tabAfter({ outcome }: BuildReport, { trigger, report }: BuildState, hasPdf: boolean): PreviewTab | null {
  if (outcome !== "succeeded") return trigger === "manual" || !hasPdf ? "problems" : null;
  return report !== null && report.outcome !== "succeeded" ? "pdf" : null;
}

/** What came of the source: the PDF, and what the last build found, as two tabs. */
export function PreviewPane({
  tab,
  onSelect,
  builds,
  pdf,
  pdfRef,
  onGoTo,
  onShowLog,
  ref,
}: {
  tab: PreviewTab;
  onSelect(tab: PreviewTab): void;
  builds: Builds;
  pdf: ReactNode;
  /** `null` inside while there is no PDF to focus. */
  pdfRef: RefObject<{ focus(): void } | null>;
  onGoTo(place: Place): void;
  onShowLog(): void;
  ref?: Ref<PreviewHandle>;
}) {
  const paneRef = useRef<HTMLElement>(null);
  const tabsRef = useRef<HTMLDivElement>(null);
  const problemsRef = useRef<ProblemsHandle>(null);
  const { report } = useBuildState(builds);

  const focusTab = (to: PreviewTab) => tabsRef.current?.querySelector<HTMLElement>(`#${buttonId(to)}`)?.focus();
  const focusShown = () => {
    const shown = tab === "pdf" ? pdfRef.current : problemsRef.current;
    if (shown) shown.focus();
    else focusTab(tab);
  };

  useImperativeHandle(ref, () => ({
    focus: focusShown,
    hasFocus: () => !!paneRef.current?.contains(document.activeElement),
  }));

  // The focus goes along when a build brings up the other tab.
  useLayoutEffect(() => {
    const at = document.activeElement;
    if (tabsRef.current?.contains(at)) focusTab(tab);
    else if (paneRef.current?.contains(at) && !at?.closest(`#${panelId(tab)}`)) focusShown();
  });

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const to = nextTab(event.key, TABS, tab);
    if (!to) return;
    event.preventDefault();
    focusTab(to);
    onSelect(to);
  };

  const labels = { pdf: "PDF", problems: <>Problems{report && <Found report={report} />}</> };
  const panels = { pdf, problems: <ProblemsPane ref={problemsRef} builds={builds} onGoTo={onGoTo} onShowLog={onShowLog} /> };
  return (
    <section ref={paneRef} className="pane" aria-label="Preview">
      <div ref={tabsRef} role="tablist" aria-label="Preview" className="tabs" onKeyDown={onKeyDown}>
        {TABS.map((name) => (
          <div key={name} className="tab" data-selected={name === tab || undefined}>
            <button
              type="button"
              role="tab"
              id={buttonId(name)}
              className="tab-button"
              aria-selected={name === tab}
              aria-controls={panelId(name)}
              tabIndex={name === tab ? 0 : -1}
              onClick={() => onSelect(name)}
            >
              {labels[name]}
            </button>
          </div>
        ))}
      </div>
      <div className="preview-panels">
        {TABS.map((name) => (
          // Hidden but still laid out, so the PDF keeps its place, and a new one is fitted to the pane's width.
          <div
            key={name}
            role="tabpanel"
            id={panelId(name)}
            aria-labelledby={buttonId(name)}
            style={{ visibility: name === tab ? "visible" : "hidden" }}
          >
            {panels[name]}
          </div>
        ))}
      </div>
    </section>
  );
}

/** How many errors the last build found or, without any, warnings. */
function Found({ report }: { report: BuildReport }) {
  const { errors, warnings } = tally(report);
  const [n, what] = errors > 0 ? [errors, "error"] : [warnings, "warning"];
  if (n === 0) return null;
  return (
    <span className={`tab-count tab-count-${what}`}>
      <span aria-hidden="true">{n}</span>
      <span className="visually-hidden">, {count(n, what)}</span>
    </span>
  );
}
