import { type FormEvent, type KeyboardEvent, type MouseEvent, type ReactNode, useEffect, useId, useRef, useState } from "react";
import { nameOf } from "./tree/paths";
import type { Closing } from "./useClosing";

const FOCUSABLE =
  "button:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex='-1'])";

/**
 * A modal dialog: focus moves into it (to the element marked `data-autofocus`, else the first
 * control), stays inside it, and returns where it was when the dialog closes. Escape cancels.
 */
export function Modal({
  title,
  wide,
  className,
  icon,
  detail,
  onCancel,
  children,
}: {
  title: string;
  /** Room for a table, e.g. compile settings. */
  wide?: boolean;
  /** Instead of the usual box: the dialog lays out its own parts. */
  className?: string;
  /** Shown before the title. */
  icon?: ReactNode;
  /** A line under the title. */
  detail?: ReactNode;
  onCancel(): void;
  children: ReactNode;
}) {
  const titleId = useId();
  const detailId = useId();
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    const box = ref.current;
    const first =
      box?.querySelector<HTMLElement>("[data-autofocus]:not([disabled])") ?? box?.querySelector<HTMLElement>(FOCUSABLE);
    first?.focus();
    return () => {
      // Another dialog in front of this one keeps the focus.
      const front = document.activeElement?.closest("[role=dialog]");
      if (before?.isConnected && (!front || front === box)) before.focus();
    };
  }, []);

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onCancel();
    } else if (event.key === "Tab") {
      // Tab stops at a radio group once, at the one that is chosen, so the others don't count.
      const all = [...(ref.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? [])];
      const chosen = (name: string) => all.some((c) => c instanceof HTMLInputElement && c.type === "radio" && c.name === name && c.checked);
      const controls = all.filter(
        (c) => !(c instanceof HTMLInputElement && c.type === "radio" && !c.checked && chosen(c.name)),
      );
      const [first, last] = [controls[0], controls.at(-1)];
      if (!first || !last) return;
      if (event.shiftKey && (document.activeElement === first || document.activeElement === ref.current)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
  };

  /** A click beside the dialog leaves its controls, but not the dialog, where Escape and Tab are handled. */
  const onMouseDown = (event: MouseEvent<HTMLDivElement>) => {
    if (event.target !== event.currentTarget) return;
    event.preventDefault();
    ref.current?.focus();
  };

  return (
    <div className="overlay" onMouseDown={onMouseDown}>
      <div
        ref={ref}
        role="dialog"
        tabIndex={-1}
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={detail === undefined ? undefined : detailId}
        className={`dialog ${className ?? (wide ? "dialog-wide" : "")}`.trim()}
        onKeyDown={onKeyDown}
      >
        {detail === undefined ? (
          <h2 id={titleId} className="dialog-title">
            {title}
          </h2>
        ) : (
          <header className="dialog-header">
            {icon}
            <div>
              <h2 id={titleId} className="dialog-title">
                {title}
              </h2>
              <p id={detailId}>{detail}</p>
            </div>
          </header>
        )}
        {children}
      </div>
    </div>
  );
}

/**
 * Ask for a name or a project-relative path. Failures from the core (a name that is taken, a
 * read-only folder, ...) are shown in the dialog, which stays open so the value can be corrected.
 */
export function PathDialog({
  title,
  label,
  hint,
  initial,
  submitLabel,
  error,
  busy,
  onSubmit,
  onCancel,
}: {
  title: string;
  label: string;
  hint?: ReactNode;
  initial: string;
  submitLabel: string;
  error: string | null;
  busy: boolean;
  onSubmit(value: string): void;
  onCancel(): void;
}) {
  const [value, setValue] = useState(initial);
  const inputRef = useRef<HTMLInputElement>(null);
  const errorId = useId();
  const hintId = useId();

  // Select the name without its extension, as file managers do, so typing replaces just the name.
  useEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    const nameStart = initial.lastIndexOf("/") + 1;
    const dot = initial.lastIndexOf(".");
    input.setSelectionRange(nameStart, dot > nameStart ? dot : initial.length);
  }, [initial]);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const trimmed = value.trim();
    if (trimmed && !busy) onSubmit(trimmed);
  };

  return (
    <Modal title={title} onCancel={onCancel}>
      <form onSubmit={submit}>
        <label className="field">
          <span className="field-label">{label}</span>
          <input
            ref={inputRef}
            data-autofocus
            value={value}
            spellCheck={false}
            autoComplete="off"
            aria-invalid={error ? true : undefined}
            aria-describedby={[error ? errorId : null, hint ? hintId : null].filter(Boolean).join(" ") || undefined}
            onChange={(event) => setValue(event.target.value)}
          />
        </label>
        {hint && (
          <p id={hintId} className="dialog-hint">
            {hint}
          </p>
        )}
        {error && (
          <p id={errorId} className="dialog-error" role="alert">
            {error}
          </p>
        )}
        <div className="dialog-actions">
          <button type="button" onClick={onCancel}>
            Cancel
          </button>
          <button type="submit" className="primary" disabled={busy || value.trim() === ""}>
            {submitLabel}
          </button>
        </div>
      </form>
    </Modal>
  );
}

/** Ask before doing something that can't easily be undone. Cancel has focus, so Enter is safe. */
export function ConfirmDialog({
  title,
  children,
  confirmLabel,
  busy,
  onConfirm,
  onCancel,
}: {
  title: string;
  children: ReactNode;
  confirmLabel: string;
  busy?: boolean;
  onConfirm(): void;
  onCancel(): void;
}) {
  return (
    <Modal title={title} onCancel={onCancel}>
      <div className="dialog-body">{children}</div>
      <div className="dialog-actions">
        <button type="button" data-autofocus onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="danger" disabled={busy} onClick={onConfirm}>
          {confirmLabel}
        </button>
      </div>
    </Modal>
  );
}

/**
 * Ask what to do with unsaved changes before they would be lost: save them, discard them, or go
 * back. Cancel has focus, so Enter or Escape never loses work, and it works while saving too.
 */
export function SaveChangesDialog({
  title,
  children,
  saveLabel = "Save",
  busy,
  onSave,
  onDiscard,
  onCancel,
}: {
  title: string;
  children: ReactNode;
  saveLabel?: string;
  busy: boolean;
  onSave(): void;
  onDiscard(): void;
  onCancel(): void;
}) {
  return (
    <Modal title={title} onCancel={onCancel}>
      <div className="dialog-body">{children}</div>
      <div className="dialog-actions">
        <button type="button" className="dialog-action-start" disabled={busy} onClick={onDiscard}>
          Don't Save
        </button>
        <button type="button" data-autofocus onClick={onCancel}>
          Cancel
        </button>
        <button type="button" className="primary" disabled={busy} onClick={onSave}>
          {busy ? "Saving…" : saveLabel}
        </button>
      </div>
    </Modal>
  );
}

/** The user quit or closed the window: what happens to work that isn't on disk yet. */
export function ClosingDialog({
  closing,
  onSave,
  onDiscard,
  onCancel,
}: {
  closing: Closing;
  onSave(): void;
  onDiscard(): void;
  onCancel(): void;
}) {
  if (closing.phase === "finishing") {
    return (
      <ConfirmDialog
        key="finishing"
        title="Finishing saving…"
        confirmLabel="Close Without Waiting"
        onConfirm={onDiscard}
        onCancel={onCancel}
      >
        <p>Pendulum closes once your files are written. Changes still being saved may be lost if you don't wait.</p>
      </ConfirmDialog>
    );
  }
  const { unsaved } = closing;
  const [only] = unsaved;
  const one = unsaved.length === 1 && only !== undefined;
  return (
    <SaveChangesDialog
      key="asking"
      title={one ? `Save changes to ${nameOf(only)} before closing?` : `Save changes to ${unsaved.length} files before closing?`}
      saveLabel={one ? "Save" : "Save All"}
      busy={closing.phase === "saving"}
      onSave={onSave}
      onDiscard={onDiscard}
      onCancel={onCancel}
    >
      <p>Your changes will be lost if you close Pendulum without saving{one ? "." : ":"}</p>
      {!one && (
        <ul className="dialog-files">
          {unsaved.map((path) => (
            <li key={path}>{path}</li>
          ))}
        </ul>
      )}
    </SaveChangesDialog>
  );
}
