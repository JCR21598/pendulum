import { type FormEvent, useId, useState } from "react";
import type {
  Bibliography,
  Distribution,
  Engine,
  Program,
  SettingsUpdate,
  ToolchainStatus,
  ToolStatus,
  WorkspaceInfo,
} from "../platform";
import { Modal } from "./dialogs";

/** The toolchain as the workspace knows it: not checked yet, the check failed, or its result. */
export type ToolchainState = ToolchainStatus | "error" | null;

const ENGINES: { value: Engine; label: string }[] = [
  { value: "pdflatex", label: "pdfLaTeX" },
  { value: "xelatex", label: "XeLaTeX" },
  { value: "lualatex", label: "LuaLaTeX" },
];

const BIBLIOGRAPHIES: { value: Bibliography; label: string; program?: Program }[] = [
  { value: "auto", label: "Automatic (as the document needs)" },
  { value: "bibtex", label: "BibTeX", program: "bibtex" },
  { value: "biber", label: "Biber", program: "biber" },
  { value: "none", label: "None" },
];

const PROGRAM_LABELS: Record<Program, string> = {
  latexmk: "latexmk",
  pdflatex: "pdfLaTeX",
  xelatex: "XeLaTeX",
  lualatex: "LuaLaTeX",
  bibtex: "BibTeX",
  biber: "Biber",
  synctex: "SyncTeX",
};

export function distributionLabel(distribution: Distribution): string {
  const name = { texLive: "TeX Live", macTex: "MacTeX", miktex: "MiKTeX" }[distribution.kind];
  return distribution.version ? `${name} ${distribution.version}` : name;
}

function missing(toolchain: ToolchainState, program: Program | undefined): boolean {
  if (!program || toolchain === null || toolchain === "error") return false;
  return toolchain.tools.find((t) => t.program === program)?.state !== "ready";
}

/** The header badge: what was found, or that something needs attention. Opens compile settings. */
export function ToolchainBadge({ status, onOpen }: { status: ToolchainState; onOpen(): void }) {
  let text: string;
  let tone = "";
  if (status === null) text = "Checking for LaTeX…";
  else if (status === "error") [text, tone] = ["LaTeX check failed", "badge-warn"];
  else {
    const errors = status.issues.filter((i) => i.severity === "error").length;
    if (errors > 0) [text, tone] = [errors === 1 ? "LaTeX: 1 problem" : `LaTeX: ${errors} problems`, "badge-warn"];
    else if (status.distribution) [text, tone] = [distributionLabel(status.distribution), "badge-ok"];
    else [text, tone] = ["LaTeX ready", "badge-ok"];
  }
  return (
    <button type="button" className={`badge ${tone}`} title="Compile settings" onClick={onOpen}>
      {text}
    </button>
  );
}

function ToolRow({ tool }: { tool: ToolStatus }) {
  const state =
    tool.state === "ready" ? (tool.version ?? "found") : tool.state === "failed" ? "doesn't run" : "not found";
  return (
    <tr>
      <th scope="row">{PROGRAM_LABELS[tool.program]}</th>
      <td className={tool.state === "ready" ? "tool-ok" : "tool-warn"}>{state}</td>
      <td className="tool-path" title={tool.problem ?? undefined}>
        {tool.path ?? "—"}
      </td>
    </tr>
  );
}

/**
 * The project's shared compile settings (main file, engine, bibliography), saved in `pendulum.json`,
 * and the local TeX installation they will run on, with what needs fixing before a build.
 */
export function CompileSettingsDialog({
  info,
  toolchain,
  busy,
  error,
  onSave,
  onRecheck,
  onCancel,
}: {
  info: WorkspaceInfo;
  toolchain: ToolchainState;
  busy: boolean;
  error: string | null;
  onSave(update: SettingsUpdate): void;
  onRecheck(): void;
  onCancel(): void;
}) {
  const { settings } = info;
  // Only what was changed here is kept, so the rest follows the file when it is read again.
  const [edits, setEdits] = useState<Partial<SettingsUpdate>>({});
  const mainFile = edits.mainFile ?? settings.mainFile ?? "";
  const engine = edits.engine ?? settings.engine;
  const bibliography = edits.bibliography ?? settings.bibliography;
  const edit = (change: Partial<SettingsUpdate>) => setEdits((prev) => ({ ...prev, ...change }));
  const ids = { main: useId(), engine: useId(), bib: useId(), hint: useId(), tools: useId() };

  // The files offered as main: the current one and, when a choice is needed, every candidate.
  const mains = [...new Set([settings.mainFile, ...settings.mainCandidates, mainFile].filter((m): m is string => !!m))];
  const update: SettingsUpdate = {
    mainFile: mainFile !== "" && mainFile !== settings.mainFile ? mainFile : null,
    engine: engine !== settings.engine ? engine : null,
    bibliography: bibliography !== settings.bibliography ? bibliography : null,
  };
  const changed = update.mainFile !== null || update.engine !== null || update.bibliography !== null;

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (changed && !busy && settings.writable) onSave(update);
  };

  return (
    <Modal title="Compile Settings" wide onCancel={onCancel}>
      <form onSubmit={submit}>
        <p className="dialog-hint">Saved in pendulum.json, so everyone who opens this project builds it the same way.</p>
        {!settings.writable && (
          <p className="dialog-warning" role="alert">
            pendulum.json can&apos;t be changed until it is fixed. Fix it, then choose Check Again.
          </p>
        )}
        <div className="settings-grid">
          <label htmlFor={ids.main} className="field-label">
            Main file
          </label>
          <select
            id={ids.main}
            data-autofocus
            value={mainFile}
            aria-describedby={ids.hint}
            disabled={!settings.writable}
            onChange={(e) => edit({ mainFile: e.target.value })}
          >
            {mainFile === "" && (
              <option value="" disabled>
                Choose the main file…
              </option>
            )}
            {mains.map((m) => (
              <option key={m} value={m}>
                {m}
              </option>
            ))}
          </select>
          <label htmlFor={ids.engine} className="field-label">
            Engine
          </label>
          <select
            id={ids.engine}
            value={engine}
            disabled={!settings.writable}
            onChange={(e) => edit({ engine: e.target.value as Engine })}
          >
            {ENGINES.map(({ value, label }) => (
              <option key={value} value={value}>
                {missing(toolchain, value) ? `${label} (not installed)` : label}
              </option>
            ))}
          </select>
          <label htmlFor={ids.bib} className="field-label">
            Bibliography
          </label>
          <select
            id={ids.bib}
            value={bibliography}
            disabled={!settings.writable}
            onChange={(e) => edit({ bibliography: e.target.value as Bibliography })}
          >
            {BIBLIOGRAPHIES.map(({ value, label, program }) => (
              <option key={value} value={value}>
                {missing(toolchain, program) ? `${label} (not installed)` : label}
              </option>
            ))}
          </select>
        </div>
        <p id={ids.hint} className="dialog-hint">
          {settings.mainCandidates.length > 0 && settings.mainFile === null
            ? "Choose the file Pendulum builds. Any other .tex file can be chosen from Files (right-click it)."
            : "Any .tex file can be made the main file from Files (right-click it)."}
        </p>
        {settings.issues.length > 0 && (
          <ul className="issue-list" aria-label="Settings problems">
            {settings.issues.map((issue) => (
              <li key={`${issue.field ?? ""}:${issue.message}`}>{issue.message}</li>
            ))}
          </ul>
        )}

        <section className="toolchain" aria-labelledby={ids.tools}>
          <div className="toolchain-header">
            <h3 id={ids.tools} className="section-title">
              TeX installation
              {toolchain !== null && toolchain !== "error" && toolchain.distribution && (
                <span className="section-detail">
                  {" "}
                  · {distributionLabel(toolchain.distribution)}
                  {!toolchain.distribution.supported && " (unsupported)"}
                </span>
              )}
            </h3>
            <button type="button" disabled={toolchain === null} onClick={onRecheck}>
              {toolchain === null ? "Checking…" : "Check Again"}
            </button>
          </div>
          {toolchain === "error" && (
            <p className="dialog-warning" role="alert">
              The TeX installation couldn&apos;t be checked.
            </p>
          )}
          {toolchain !== null && toolchain !== "error" && (
            <>
              <table className="tool-table">
                <thead>
                  <tr>
                    <th scope="col">Program</th>
                    <th scope="col">Version</th>
                    <th scope="col">Location</th>
                  </tr>
                </thead>
                <tbody>
                  {toolchain.tools.map((tool) => (
                    <ToolRow key={tool.program} tool={tool} />
                  ))}
                </tbody>
              </table>
              {toolchain.issues.length > 0 ? (
                <ul className="issue-list" aria-label="Build problems">
                  {toolchain.issues.map((issue) => (
                    <li key={issue.message} className={issue.severity === "error" ? "issue-error" : "issue-warning"}>
                      {issue.message}
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="dialog-hint">Everything this project needs is installed.</p>
              )}
            </>
          )}
        </section>

        {error && (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        )}
        <div className="dialog-actions">
          <button type="button" onClick={onCancel}>
            {changed ? "Cancel" : "Close"}
          </button>
          <button type="submit" className="primary" disabled={busy || !changed || !settings.writable}>
            Save
          </button>
        </div>
      </form>
    </Modal>
  );
}
