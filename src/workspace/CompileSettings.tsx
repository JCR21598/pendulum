import { type FormEvent, useId, useState } from "react";
import type {
  Bibliography,
  Distribution,
  Engine,
  Program,
  SettingsUpdate,
  ToolchainProgress,
  ToolchainStatus,
  ToolStatus,
  WorkspaceInfo,
} from "../platform";
import { type AutoCompile, IDLE_CHOICES_MS } from "./autoCompile";
import { Modal } from "./dialogs";
import { ManagedTexPanel } from "./ManagedTex";
import { Select } from "./Select";
import type { ManagedTex } from "./useManagedTex";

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

const PROGRAM_USES: Record<Program, string> = {
  latexmk: "Runs the other programs in the right order",
  pdflatex: "Engine: turns .tex into PDF",
  xelatex: "Engine: can use this computer's fonts",
  lualatex: "Engine: can use this computer's fonts and Lua",
  bibtex: "Formats the bibliography (classic)",
  biber: "Formats the bibliography (biblatex)",
  synctex: "Links places in the PDF to the source",
};

/** A program's own version: TeX engines put the TeX and e-TeX versions they extend before it. */
function shortVersion(version: string): string {
  return version.replace(/^3\.14\d*-2\.\d+-(?=\d)/, "");
}

/** The folder a program is in, from its path on any platform. */
function folderOf(path: string): string {
  return path.replace(/[\\/][^\\/]*$/, "");
}

export function distributionLabel(distribution: Distribution): string {
  const name = { texLive: "TeX Live", macTex: "MacTeX", miktex: "MiKTeX" }[distribution.kind];
  return distribution.version ? `${name} ${distribution.version}` : name;
}

function missing(toolchain: ToolchainState, program: Program | undefined): boolean {
  if (!program || toolchain === null || toolchain === "error") return false;
  return toolchain.tools.find((t) => t.program === program)?.state !== "ready";
}

/** The header badge: what was found, or that something needs attention. Opens compile settings. */
export function ToolchainBadge({
  status,
  tex,
  disabled,
  onOpen,
}: {
  status: ToolchainState;
  tex: ManagedTex;
  disabled: boolean;
  onOpen(): void;
}) {
  let text: string;
  let tone = "";
  if (tex.status?.work?.kind === "install") text = "Installing LaTeX…";
  else if (status === null) text = "Checking for LaTeX…";
  else if (status === "error") [text, tone] = ["LaTeX check failed", "badge-warn"];
  else if (status.managedHelps && tex.status?.available && !tex.status.installed) [text, tone] = ["Install LaTeX…", "badge-warn"];
  else {
    const errors = status.issues.filter((i) => i.severity === "error").length;
    if (errors > 0) [text, tone] = [errors === 1 ? "LaTeX: 1 problem" : `LaTeX: ${errors} problems`, "badge-warn"];
    else if (status.distribution) [text, tone] = [distributionLabel(status.distribution), "badge-ok"];
    else [text, tone] = ["LaTeX ready", "badge-ok"];
  }
  return (
    <button type="button" className={`badge ${tone}`} title="Compile settings" disabled={disabled} onClick={onOpen}>
      {text}
    </button>
  );
}

/** Every program Pendulum can use: what it is for, what was found, and where. */
function ToolDetails({ tools }: { tools: ToolStatus[] }) {
  const found = tools.filter((t) => t.path !== null);
  const home = found[0] && folderOf(found[0].path!);
  return (
    <details className="tool-details">
      <summary>Details</summary>
      <table className="tool-table">
        <thead>
          <tr>
            <th scope="col">Program</th>
            <th scope="col">What it does</th>
            <th scope="col">Version</th>
          </tr>
        </thead>
        <tbody>
          {tools.map(({ program, state, version, problem }) => (
            <tr key={program}>
              <th scope="row">{PROGRAM_LABELS[program]}</th>
              <td>{PROGRAM_USES[program]}</td>
              {state === "ready" ? (
                <td title={version ?? undefined}>{version ? shortVersion(version) : "found"}</td>
              ) : (
                <td className="tool-warn" title={problem ?? undefined}>
                  {state === "failed" ? "doesn't run" : "not found"}
                </td>
              )}
            </tr>
          ))}
        </tbody>
      </table>
      {home && (
        <p className="dialog-hint tool-location">
          Installed in <code>{home}</code>
        </p>
      )}
      {found
        .filter((t) => folderOf(t.path!) !== home)
        .map((t) => (
          <p key={t.program} className="dialog-hint tool-location">
            {PROGRAM_LABELS[t.program]} is in <code>{folderOf(t.path!)}</code>
          </p>
        ))}
    </details>
  );
}

/**
 * The project's shared compile settings (main file, engine, bibliography), saved in `pendulum.json`,
 * whether this user trusts the project's own build settings, and the local TeX installation they will
 * run on, with what needs fixing before a build.
 */
export function CompileSettingsDialog({
  info,
  toolchain,
  tex,
  checking,
  progress,
  autoCompile,
  busy,
  error,
  onSave,
  onTrust,
  onAutoCompile,
  onRecheck,
  onCancel,
}: {
  info: WorkspaceInfo;
  toolchain: ToolchainState;
  tex: ManagedTex;
  /** The installation is being checked again; `toolchain` is the result before that. */
  checking: boolean;
  /** How far the check under way is, if that is known. */
  progress: ToolchainProgress | null;
  autoCompile: AutoCompile;
  busy: boolean;
  error: string | null;
  onSave(update: SettingsUpdate): void;
  /** Trust the project's own build settings, or stop. Takes effect at once. */
  onTrust(trusted: boolean): void;
  /** Choose when trusted projects compile by themselves. Takes effect at once. */
  onAutoCompile(choice: AutoCompile): void;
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
  const ids = { main: useId(), engine: useId(), bib: useId(), hint: useId(), tools: useId(), trust: useId(), trustHint: useId(), auto: useId(), autoHint: useId() };

  // The files offered as main: the current one and, when a choice is needed, every candidate.
  const mains = [...new Set([settings.mainFile, ...settings.mainCandidates, mainFile].filter((m): m is string => !!m))];
  const update: SettingsUpdate = {
    mainFile: mainFile !== "" && mainFile !== settings.mainFile ? mainFile : null,
    engine: engine !== settings.engine ? engine : null,
    bibliography: bibliography !== settings.bibliography ? bibliography : null,
  };
  const writable = settings.writable && !info.readOnly;
  const changed = update.mainFile !== null || update.engine !== null || update.bibliography !== null;

  const waiting = checking || toolchain === null;

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (changed && !busy && writable) onSave(update);
  };

  return (
    <Modal title="Compile Settings" wide onCancel={onCancel}>
      <form onSubmit={submit}>
        <p className="dialog-hint">Saved in pendulum.json, so everyone who opens this project builds it the same way.</p>
        {info.readOnly && <p className="dialog-warning">This project is open in another Pendulum window. Change its settings there.</p>}
        {!settings.writable && (
          <p className="dialog-warning" role="alert">
            pendulum.json can&apos;t be changed until it is fixed. Fix it, then choose Check Again.
          </p>
        )}
        <div className="settings-grid">
          <span id={ids.main} className="field-label">
            Main file
          </span>
          <Select
            labelledBy={ids.main}
            describedBy={ids.hint}
            autoFocus
            value={mainFile}
            options={mains.map((m) => ({ value: m, label: m }))}
            placeholder="Choose the main file…"
            disabled={!writable}
            onChange={(value) => edit({ mainFile: value })}
          />
          <span id={ids.engine} className="field-label">
            Engine
          </span>
          <Select
            labelledBy={ids.engine}
            value={engine}
            options={ENGINES.map(({ value, label }) => ({
              value,
              label: missing(toolchain, value) ? `${label} (not installed)` : label,
            }))}
            disabled={!writable}
            onChange={(value) => edit({ engine: value })}
          />
          <span id={ids.bib} className="field-label">
            Bibliography
          </span>
          <Select
            labelledBy={ids.bib}
            value={bibliography}
            options={BIBLIOGRAPHIES.map(({ value, label, program }) => ({
              value,
              label: missing(toolchain, program) ? `${label} (not installed)` : label,
            }))}
            disabled={!writable}
            onChange={(value) => edit({ bibliography: value })}
          />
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

        <section className="dialog-section" aria-labelledby={ids.trust}>
          <h3 id={ids.trust} className="section-title">
            Build trust<span className="section-detail"> · only on this computer</span>
          </h3>
          <label className="check-field">
            <input
              type="checkbox"
              checked={info.buildTrusted}
              disabled={busy || info.readOnly}
              aria-describedby={ids.trustHint}
              onChange={(event) => onTrust(event.target.checked)}
            />
            Trust this project&apos;s own build settings
          </label>
          <p id={ids.trustHint} className="dialog-hint">
            Runs its .latexmkrc and lets LaTeX start other programs (shell escape). Turn this on only if you trust
            whoever wrote the project. Either way, builds run in a sandbox: they can&apos;t change your files, use the
            network, or read outside the project, your TeX packages and fonts.
          </p>
        </section>

        <section className="dialog-section" aria-labelledby={ids.auto}>
          <h3 id={ids.auto} className="section-title">
            Automatic compiling<span className="section-detail"> · all trusted projects on this computer</span>
          </h3>
          <div className="auto-compile">
            <label className="check-field">
              <input
                type="checkbox"
                checked={autoCompile.enabled && info.buildTrusted}
                disabled={!info.buildTrusted}
                aria-describedby={ids.autoHint}
                onChange={(event) => onAutoCompile({ ...autoCompile, enabled: event.target.checked })}
              />
              Compile when I stop typing for
            </label>
            <Select
              labelledBy={ids.auto}
              value={String(autoCompile.idleMs)}
              options={IDLE_CHOICES_MS.map((ms) => ({ value: String(ms), label: ms === 1000 ? "1 second" : `${ms / 1000} seconds` }))}
              disabled={!info.buildTrusted || !autoCompile.enabled}
              onChange={(ms) => onAutoCompile({ ...autoCompile, idleMs: Number(ms) })}
            />
          </div>
          <p id={ids.autoHint} className="dialog-hint">
            {info.buildTrusted
              ? "Also compiles when the project opens, and when its files change outside Pendulum."
              : "Only for projects you trust, so turn that on first. The Compile button works for every project."}
          </p>
        </section>

        <section className="dialog-section" aria-labelledby={ids.tools}>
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
            {/* Stays enabled for focus, and keeps its size: the spinner takes the label's place. */}
            <button
              type="button"
              className={waiting ? "check-again check-again-busy" : "check-again"}
              aria-disabled={waiting}
              onClick={() => !waiting && onRecheck()}
            >
              <span>Check Again</span>
            </button>
          </div>
          <p className="visually-hidden" role="status">
            {waiting ? "Checking the TeX installation…" : ""}
          </p>
          {toolchain === null && (
            <p className="dialog-hint">
              Looking for LaTeX on this computer…
              {progress && progress.total > 0 && ` ${progress.checked} of ${progress.total} programs checked.`}
            </p>
          )}
          {toolchain === "error" && (
            <p className="dialog-warning" role="alert">
              The TeX installation couldn&apos;t be checked.
            </p>
          )}
          {toolchain !== null && toolchain !== "error" && (
            <>
              {toolchain.issues.length > 0 ? (
                <ul className="issue-list" aria-label="Build problems">
                  {toolchain.issues.map((issue) => (
                    <li key={issue.message} className={issue.severity === "error" ? "issue-error" : "issue-warning"}>
                      {issue.message}
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="dialog-hint">
                  <span className="tool-ok" aria-hidden="true">
                    ✓
                  </span>{" "}
                  Everything this project needs is installed.
                </p>
              )}
              <ToolDetails tools={toolchain.tools} />
            </>
          )}
          <ManagedTexPanel tex={tex} helps={toolchain !== null && toolchain !== "error" && toolchain.managedHelps} />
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
          <button type="submit" className="primary" disabled={busy || !changed || !writable}>
            Save
          </button>
        </div>
      </form>
    </Modal>
  );
}
