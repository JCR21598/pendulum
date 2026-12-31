import { useEffect, useState, useSyncExternalStore } from "react";
import { type ManagedTexWork, type Platform, type TexPackage } from "../platform";
import type { Builds } from "./builds";
import type { ManagedTex } from "./useManagedTex";

/** "3.2 MB", or "227 MB" from ten on. */
function size(bytes: number): string {
  const mb = bytes / 1e6;
  if (mb < 0.1) return `${Math.max(1, Math.round(bytes / 1e3))} KB`;
  return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
}

/** "a", "a and b" or "a, b and c". */
function list(names: string[]): string {
  return names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** What is being done, and how far it is. */
function describe({ kind, step, done, total, cancelling }: ManagedTexWork): string {
  if (cancelling) return "Stopping…";
  if (kind === "remove") return "Removing LaTeX…";
  switch (step) {
    case "downloading":
      return total > 0 ? `Downloading: ${size(done)} of ${size(total)}` : "Downloading…";
    case "waiting":
      return "Waiting for a document that is being compiled…";
    case "installing":
      return kind === "install" && total > 0 ? `Installing: ${done} of ${total} packages` : "Installing…";
    case "finishing":
      return kind === "install" ? "Preparing LaTeX. This can take a few minutes…" : "Finishing…";
  }
}

/** Work under way, with a way to stop it. */
function Progress({ work, onCancel }: { work: ManagedTexWork; onCancel(): void }) {
  const text = describe(work);
  // Only counts while they mean something. Without a value, the bar just moves.
  const known = !work.cancelling && work.total > 0 && work.step !== "finishing";
  // Read out once for each step, not for each megabyte.
  const step = describe({ ...work, total: 0 });
  return (
    <div className="tex-progress">
      <span aria-hidden="true">{text}</span>
      <span className="visually-hidden" role="status">
        {step}
      </span>
      <progress aria-label={text} {...(known ? { value: work.done, max: work.total } : {})} />
      {(work.cancellable || work.cancelling) && (
        <button type="button" disabled={work.cancelling} onClick={onCancel}>
          Cancel
        </button>
      )}
    </div>
  );
}

/**
 * The TeX Live that Pendulum installs itself: an offer where there is none that works (`helps`), and what can
 * be done with it once it is there. Nothing is downloaded before the user presses a button that says so.
 */
export function ManagedTexPanel({ tex, helps }: { tex: ManagedTex; helps: boolean }) {
  const [removing, setRemoving] = useState(false);
  const { status, refresh } = tex;
  // Compile Settings was just opened.
  useEffect(refresh, [refresh]);
  if (!status) return null;
  const { installed, offer, work, busyElsewhere, problem } = status;
  const idle = work === null && !busyElsewhere;
  const offered = installed === null && (helps || problem !== null) && status.available;
  if (idle && installed === null && !offered) return null;
  const why = tex.error ?? problem?.message;
  const resumes = offer.keptBytes > 0;
  const halfAdded = installed !== null && installed.unfinished.length > 0 && !installed.damaged;

  return (
    <div className="managed-tex" role="group" aria-label="Pendulum's LaTeX">
      {installed ? (
        <p>
          <strong>Installed by Pendulum</strong>: TeX Live {installed.release}, {installed.packages} packages, {size(installed.diskBytes)}
          <br />
          <code>{installed.location}</code>
        </p>
      ) : (
        offered && (
          <p>
            <strong>Pendulum can install LaTeX for you.</strong> It downloads TeX Live {offer.release} from public TeX archives (about{" "}
            {size(offer.downloadBytes)}) and keeps it in your user folder (about {size(offer.diskBytes)}). It needs no administrator
            password, and leaves other TeX installations and your projects alone.
          </p>
        )
      )}
      {why && idle && (
        <p className="dialog-warning" role="alert">
          {why}
        </p>
      )}
      {work && <Progress work={work} onCancel={tex.cancel} />}
      {busyElsewhere && <p role="status">Another Pendulum window is working on it…</p>}
      {idle && offered && (
        <div className="managed-tex-actions">
          <button type="button" className="primary" onClick={tex.install}>
            {resumes ? "Resume Installation" : "Install LaTeX"}
          </button>
          {resumes && <span>{size(offer.keptBytes)} downloaded already</span>}
        </div>
      )}
      {idle && installed && (
        <>
          {halfAdded && (
            <p>
              Adding {list(installed.unfinished)} was interrupted. This LaTeX can&apos;t be used until{" "}
              {installed.outdated ? "it is updated" : "that is finished"}.
            </p>
          )}
          {installed.damaged && <p className="dialog-warning">Some of its files are missing. Install it again to repair it.</p>}
          {installed.outdated && !installed.damaged && (
            <p>
              TeX Live {offer.release} for this version of Pendulum is available: about {size(offer.downloadBytes)} to download.
              {!halfAdded && " This one stays in use until the new one works."}
            </p>
          )}
          {removing ? (
            <div className="managed-tex-actions">
              <span>
                Remove it and free {size(installed.diskBytes)}? Projects and other TeX installations stay.
              </span>
              <button
                type="button"
                autoFocus
                onClick={() => {
                  setRemoving(false);
                  tex.remove();
                }}
              >
                Remove LaTeX
              </button>
              <button type="button" onClick={() => setRemoving(false)}>
                Keep It
              </button>
            </div>
          ) : (
            <div className="managed-tex-actions">
              {installed.damaged || installed.outdated ? (
                <button type="button" className="primary" onClick={tex.install}>
                  {installed.damaged ? "Install Again" : "Update LaTeX"}
                </button>
              ) : (
                installed.unfinished.length > 0 && (
                  <button type="button" className="primary" onClick={() => void tex.add(installed.unfinished)}>
                    Finish Adding
                  </button>
                )
              )}
              <button type="button" onClick={() => setRemoving(true)}>
                Remove…
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}

/**
 * For a document that failed because files are missing which Pendulum's own TeX Live can get: which packages
 * bring them, and a button that adds them and compiles again.
 */
export function MissingPackages({ platform, builds, tex }: { platform: Platform; builds: Builds; tex: ManagedTex }) {
  const { report, status } = useSyncExternalStore(builds.subscribe, builds.state);
  const files = status === "failed" ? report?.missingFiles : undefined;
  /** What was found for which report. */
  const [found, setFound] = useState<{ files: string[]; packages: TexPackage[]; error?: string } | null>(null);
  /** The packages the user had added here, until it is clear how that went. */
  const [adding, setAdding] = useState<string[] | null>(null);
  const [dismissed, setDismissed] = useState<string[] | null>(null);

  const { refresh } = tex;
  // Installing LaTeX again can bring back what is needed to look.
  const installation = tex.status?.installed;
  const which = installation && `${installation.location} ${installation.damaged}`;
  useEffect(() => {
    if (!files || files.length === 0) return;
    let current = true;
    platform.findTexPackages(files).then(
      (packages) => current && setFound({ files, packages }),
      (error: unknown) => {
        if (!current) return;
        setFound({ files, packages: [], error: error instanceof Error ? error.message : String(error) });
        refresh(); // Compile Settings then says what is wrong
      },
    );
    return () => {
      current = false;
    };
  }, [platform, files, which, refresh]);

  const work = tex.status?.work ?? null;
  if (adding && work?.kind === "addPackages") {
    return (
      <div className="notice" role="group" aria-label="Adding packages">
        <span>Adding {list(adding)}</span>
        <Progress work={work} onCancel={tex.cancel} />
      </div>
    );
  }
  if (!found || found.files !== files || files === dismissed) return null;
  const { packages } = found;
  const dismiss = (
    <button type="button" className="link-button" aria-label="Dismiss missing packages" onClick={() => setDismissed(files)}>
      ×
    </button>
  );
  if (found.error !== undefined) {
    return (
      <div className="notice" role="status">
        <span>
          This document needs {list(files)}, which {files.length === 1 ? "isn't" : "aren't"} installed. {found.error}
        </span>
        {dismiss}
      </div>
    );
  }
  if (packages.length === 0) return null;
  const names = packages.map(({ name }) => name);
  const bytes = packages.reduce((sum, { downloadBytes }) => sum + downloadBytes, 0);
  const why = tex.error ?? tex.status?.problem?.message;

  const add = async () => {
    setAdding(names);
    const outcome = await tex.add(names);
    setAdding(null);
    if (outcome !== "done") return;
    builds.changed(); // what is installed counts too
    void builds.compile();
  };
  return (
    <div className="notice" role="status">
      <span title={packages.map(({ name, summary }) => `${name}: ${summary}`).join("\n")}>
        This document needs {list(names)}, which {names.length === 1 ? "isn't" : "aren't"} installed.
        {why && ` ${why}`}
      </span>
      <span>
        <button type="button" className="link-button" disabled={work !== null || tex.status?.busyElsewhere} onClick={() => void add()}>
          Install and Compile ({size(bytes)})
        </button>
        {dismiss}
      </span>
    </div>
  );
}
