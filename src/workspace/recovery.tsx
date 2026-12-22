// Choosing between versions of a file: unsaved text an interrupted session left behind, and files
// that something else changed while they have unsaved changes here.
import { type ReactNode, useEffect, useState } from "react";
import { type Platform, PlatformError, type QaRecoverAction, type Recovery, type RecoveryEdit, type TextFile } from "../platform";
import { compareTexts, type Excerpt } from "./compare";
import { Modal } from "./dialogs";
import type { Conflict } from "./documents";
import { nameOf, parentOf } from "./tree/paths";

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

const when = (time: number) =>
  new Date(time).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

function Version({ title, excerpt }: { title: string; excerpt: Excerpt }) {
  return (
    <section className="version" aria-label={title}>
      <h4 className="version-title">{title}</h4>
      <pre tabIndex={0}>
        {excerpt.lines.map((line, i) => (
          <div key={i}>
            <span className="version-line" aria-hidden="true">
              {excerpt.firstLine + i}
            </span>
            {line}
          </div>
        ))}
        {excerpt.omitted > 0 && <div className="version-omitted">… {excerpt.omitted} more lines</div>}
      </pre>
    </section>
  );
}

/** The two versions where they differ, side by side. */
function Versions({ mine, mineTitle, disk, diskTitle }: { mine: string; mineTitle: string; disk: string; diskTitle: string }) {
  const [left, right] = compareTexts(mine, disk);
  return (
    <div className="versions">
      <Version title={mineTitle} excerpt={left} />
      <Version title={diskTitle} excerpt={right} />
    </div>
  );
}

/** Loads both versions of an entry's file when shown. */
function EntryVersions({ platform, edit }: { platform: Platform; edit: RecoveryEdit }) {
  const [texts, setTexts] = useState<{ mine: string; disk: string } | { error: string } | null>(null);
  useEffect(() => {
    let cancelled = false;
    Promise.all([platform.readRecovery(edit.id), platform.readText(edit.path)]).then(
      ([mine, disk]) => !cancelled && setTexts({ mine: mine.text, disk: disk.text }),
      (error: unknown) => !cancelled && setTexts({ error: message(error) }),
    );
    return () => {
      cancelled = true;
    };
  }, [platform, edit]);
  if (texts === null) return <p role="status">Loading both versions…</p>;
  if ("error" in texts) return <p className="dialog-error">The versions can't be shown: {texts.error}</p>;
  return <Versions mine={texts.mine} mineTitle="Unsaved edits" disk={texts.disk} diskTitle="On disk now" />;
}

const DISK_NOTES: Record<RecoveryEdit["disk"], (edit: RecoveryEdit) => string> = {
  unchanged: () => "The file on disk hasn't changed since.",
  changed: ({ diskSavedAt }) =>
    `The file on disk was changed by something else since${diskSavedAt === null ? "" : `, last on ${when(diskSavedAt)}`}. Both versions are still here.`,
  missing: () => "The file is no longer in the project.",
  unreadable: () => "The file on disk can't be read as text now.",
};

function EditItem({
  platform,
  edit,
  busy,
  onRecover,
}: {
  platform: Platform;
  edit: RecoveryEdit;
  busy: boolean;
  onRecover(id: string, action: QaRecoverAction): void;
}) {
  const [comparing, setComparing] = useState(false);
  const [discarding, setDiscarding] = useState(false);
  const button = (text: string, action: QaRecoverAction, className?: string) => (
    <button
      type="button"
      className={className}
      disabled={busy}
      aria-label={`${text}: ${edit.path}`}
      onClick={() => onRecover(edit.id, action)}
    >
      {text}
    </button>
  );
  return (
    <li className="recovery-item">
      <h3>{edit.path}</h3>
      <p>
        Unsaved edits from {when(edit.savedAt)}. {DISK_NOTES[edit.disk](edit)}
      </p>
      {comparing && <EntryVersions platform={platform} edit={edit} />}
      {discarding ? (
        <div className="recovery-actions">
          <span>Delete these edits for good?</span>
          <button type="button" onClick={() => setDiscarding(false)}>
            Keep Them
          </button>
          {button("Delete Edits", "discard", "danger")}
        </div>
      ) : (
        <div className="recovery-actions">
          {edit.disk === "unchanged" && button("Restore", "restore", "primary")}
          {edit.disk === "missing" && button("Restore File", "restore", "primary")}
          {(edit.disk === "changed" || edit.disk === "unreadable") && button("Keep Both", "keepBoth", "primary")}
          {edit.disk === "changed" && button("Use Unsaved Edits", "restore")}
          {edit.disk === "changed" && (
            <button type="button" aria-expanded={comparing} onClick={() => setComparing((on) => !on)}>
              {comparing ? "Hide Versions" : "Compare"}
            </button>
          )}
          <button type="button" disabled={busy} aria-label={`Discard: ${edit.path}`} onClick={() => setDiscarding(true)}>
            Discard…
          </button>
        </div>
      )}
    </li>
  );
}

/**
 * What the last session couldn't finish. Every item is settled on its own; the others, and items
 * left for later, stay as they are.
 */
export function RecoveryDialog({
  platform,
  recovery: { edits, stranded },
  busy,
  error,
  onRecover,
  onLater,
}: {
  platform: Platform;
  recovery: Recovery;
  busy: boolean;
  error: string | null;
  onRecover(id: string, action: QaRecoverAction): void;
  onLater(): void;
}) {
  return (
    <Modal title="Recover your work" wide onCancel={onLater}>
      <div className="dialog-body">
        {edits.length > 0 && <p>These edits were never saved.</p>}
        {edits.some((edit) => edit.disk === "changed") && (
          <p>
            <strong>Keep Both</strong> writes the unsaved edits to a new file next to the one on disk.
          </p>
        )}
        <ul className="recovery-items">
          {edits.map((edit) => (
            <EditItem key={edit.id} platform={platform} edit={edit} busy={busy} onRecover={onRecover} />
          ))}
          {stranded.map(({ id, name, path, kind }) => (
            <li key={id} className="recovery-item">
              <h3>{path ?? name}</h3>
              <p>
                Pendulum closed while moving this {kind === "folder" ? "folder" : "file"} to the Trash. It is safe, but it
                is hidden until you put it back.
              </p>
              <div className="recovery-actions">
                <button
                  type="button"
                  className="primary"
                  disabled={busy}
                  aria-label={`Put Back: ${path ?? name}`}
                  onClick={() => onRecover(id, "restore")}
                >
                  Put Back
                </button>
              </div>
            </li>
          ))}
        </ul>
        {error && (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        )}
      </div>
      <div className="dialog-actions">
        <button type="button" data-autofocus onClick={onLater}>
          Decide Later
        </button>
      </div>
    </Modal>
  );
}

/** Open files that can't be saved until the user chooses a version. */
export function Conflicts({ conflicts, onResolve }: { conflicts: ReadonlyMap<string, Conflict>; onResolve(path: string): void }) {
  if (conflicts.size === 0) return null;
  return (
    <section className="settings-issues" role="alert" aria-label="Files changed outside Pendulum">
      <ul>
        {[...conflicts].map(([path, conflict]) => (
          <li key={path}>
            {conflict === "missing" ? `${path} was deleted or moved` : `${path} was changed`} outside Pendulum. Your edits
            are in the editor, but not saved.{" "}
            <button type="button" className="link-button" onClick={() => onResolve(path)}>
              Resolve {nameOf(path)}…
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** What to do about a file changed on disk (`null`: gone, or unreadable) while it has unsaved changes. */
export type Resolution = "keepBoth" | "mine" | "disk";

export function ConflictDialog({
  platform,
  path,
  mine,
  busy,
  error,
  onResolve,
  onCancel,
}: {
  platform: Platform;
  path: string;
  /** The text in the editor. */
  mine: string;
  busy: boolean;
  error: string | null;
  onResolve(resolution: Resolution, disk: TextFile | null): void;
  onCancel(): void;
}) {
  const [disk, setDisk] = useState<{ file: TextFile | null } | { error: string } | null>(null);
  useEffect(() => {
    let cancelled = false;
    platform.readText(path).then(
      (file) => !cancelled && setDisk({ file }),
      (error: unknown) => {
        if (cancelled) return;
        const gone = error instanceof PlatformError && error.code === "notFound";
        setDisk(gone ? { file: null } : { error: message(error) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [platform, path]);

  const name = nameOf(path);
  const action = (text: string, resolution: Resolution, file: TextFile | null, className?: string) => (
    <button type="button" className={className} disabled={busy} onClick={() => onResolve(resolution, file)}>
      {text}
    </button>
  );
  let body: ReactNode;
  let actions: ReactNode = null;
  if (disk === null) body = <p role="status">Reading the version on disk…</p>;
  else if ("error" in disk) {
    body = (
      <>
        <p className="dialog-error">The version on disk can't be read: {disk.error}</p>
        <p>
          <strong>Keep Both</strong> writes your version to a new file and leaves the one on disk as it is.
        </p>
      </>
    );
    actions = action("Keep Both", "keepBoth", null, "primary");
  } else if (disk.file === null) {
    body = <p>{path} was deleted or moved outside Pendulum. Your version is only in the editor.</p>;
    actions = (
      <>
        {action("Discard Mine and Close", "disk", null, "dialog-action-start")}
        {action("Restore File", "keepBoth", null, "primary")}
      </>
    );
  } else {
    body = (
      <>
        <p>
          Something else changed {path} on disk while it had unsaved edits here. <strong>Keep Both</strong> writes your
          version to a new file {parentOf(path) === "" ? "next to it" : `in ${parentOf(path)}`} and shows the one on disk.
        </p>
        <Versions mine={mine} mineTitle="Your version" disk={disk.file.text} diskTitle="On disk now" />
      </>
    );
    actions = (
      <>
        {action("Use Version on Disk", "disk", disk.file, "dialog-action-start")}
        {action("Use My Version", "mine", disk.file)}
        {action("Keep Both", "keepBoth", disk.file, "primary")}
      </>
    );
  }
  return (
    <Modal title={`Which version of ${name}?`} wide onCancel={onCancel}>
      <div className="dialog-body">
        {body}
        {error && (
          <p className="dialog-error" role="alert">
            {error}
          </p>
        )}
      </div>
      <div className="dialog-actions">
        <button type="button" data-autofocus onClick={onCancel}>
          Cancel
        </button>
        {actions}
      </div>
    </Modal>
  );
}
