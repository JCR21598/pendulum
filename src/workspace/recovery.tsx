// Choosing between versions of a file: unsaved text an interrupted session left behind, and files
// that something else changed while they have unsaved changes here.
import { type KeyboardEvent, type ReactNode, useEffect, useId, useRef, useState } from "react";
import { flushSync } from "react-dom";
import {
  fileProblem,
  type ProjectPlatform,
  type QaRecoverAction,
  type Recovery,
  type RecoveryEdit,
  type StrandedEntry,
  type TextFile,
} from "../platform";
import { compareTexts, type Diff, type DiffLine, firstLines, wholeText } from "./compare";
import { Modal } from "./dialogs";
import type { Conflict } from "./documents";
import { nameOf, parentOf } from "./tree/paths";

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

const UNITS = [
  ["day", 86_400_000],
  ["hour", 3_600_000],
  ["minute", 60_000],
] as const;

/** "2 minutes ago", or the date once that says more. */
function ago(time: number, now: number) {
  const age = now - time;
  if (age >= 7 * 86_400_000) return `on ${new Date(time).toLocaleDateString(undefined, { dateStyle: "medium" })}`;
  const [unit, length] = UNITS.find(([, ms]) => age >= ms) ?? [null, 1];
  if (unit === null) return "just now";
  return new Intl.RelativeTimeFormat(undefined, { numeric: "auto" }).format(-Math.floor(age / length), unit);
}

const exactly = (time: number) => new Date(time).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

/** Which lines the chosen outcome does away with. */
type Losing = "mine" | "disk" | null;

/** Lines of a comparison shown at first, and with every "Show More". */
const LINES = 400;

/** What the lines of a comparison are called: shown beside those on disk, and read out before each. */
type Names = { gutter: string; mine: string; disk: string };

function Line({ line: { in: whose, number, text, mark }, names }: { line: DiffLine; names: Names | null }) {
  return (
    <div className="diff-line" data-in={whose}>
      <span className="diff-number" aria-hidden="true">
        {whose === "disk" ? names?.gutter : number}
      </span>
      <span className="diff-text">
        {names && whose !== "both" && <span className="visually-hidden">{names[whose]}: </span>}
        {mark && mark[0] < mark[1] ? (
          <>
            {text.slice(0, mark[0])}
            <mark>{text.slice(...mark)}</mark>
            {text.slice(mark[1])}
          </>
        ) : (
          text
        )}
      </span>
    </div>
  );
}

/** The user's text where it differs from the one on disk, or all of it when there is none to compare with. */
function Versions({
  name,
  mine,
  disk,
  rival = false,
  losing,
  note,
}: {
  /** The file's name. */
  name: string;
  mine: string;
  disk: string | null;
  /** The version on disk is somebody else's work, not just what the user started from. */
  rival?: boolean;
  losing: Losing;
  note?: ReactNode;
}) {
  const [diff, setDiff] = useState<{ mine: string; disk: string | null; diff: Diff } | null>(null);
  const [most, setMost] = useState(LINES);
  const box = useRef<HTMLDivElement>(null);
  const showMore = () => {
    flushSync(() => setMost(most + LINES));
    // The button may be gone now, and what it brought is what to read next.
    const next = box.current?.querySelectorAll<HTMLElement>(".diff-line")[most];
    next?.setAttribute("tabindex", "-1");
    next?.focus();
  };
  let shown = diff;
  if (shown?.mine !== mine || shown.disk !== disk) {
    shown = { mine, disk, diff: disk === null ? wholeText(mine) : compareTexts(mine, disk) };
    setDiff(shown);
    setMost(LINES);
  }
  const { hunks, omitted } = firstLines(shown.diff, most);
  const names = { mine: "Your edits", ...(rival ? { gutter: "disk", disk: "On disk" } : { gutter: "was", disk: "Before" }) };
  const label = `Your edits to ${name}${disk === null ? "" : `, compared with the file ${rival ? "on disk" : "before"}`}`;
  const has = (whose: DiffLine["in"]) => disk !== null && shown.diff.some((hunk) => hunk.some((line) => line.in === whose));
  return (
    <section className="versions" data-rival={rival || undefined} aria-label="Your edits">
      <div className="versions-bar">
        <span>{note}</span>
        <span className="versions-key" data-losing={losing ?? undefined}>
          {has("mine") && <span data-in="mine">{names.mine}</span>}
          {has("disk") && <span data-in="disk">{names.disk}</span>}
        </span>
      </div>
      <div ref={box} className="diff" data-whole={disk === null || undefined} data-losing={losing ?? undefined} tabIndex={0} role="group" aria-label={label}>
        {hunks.map((hunk, i) => (
          <div key={i} className="diff-hunk">
            {hunk.map((line, j) => (
              <Line key={j} line={line} names={disk === null ? null : names} />
            ))}
          </div>
        ))}
        {hunks.length === 0 && <p className="diff-note">The file on disk already has these edits.</p>}
        {omitted > 0 && (
          <p className="diff-note">
            <button type="button" onClick={showMore}>
              Show {Math.min(omitted, LINES)} More {omitted === 1 ? "Line" : "Lines"}
            </button>
          </p>
        )}
      </div>
    </section>
  );
}

/** What the user can have done with one item. */
type Outcome = QaRecoverAction | "later";

/** Something to settle: a file with unsaved edits, or an entry that never got to the Trash. */
type Item = { id: string; path: string } & (
  | {
      edit: RecoveryEdit;
      /** There are other edits to the same file, from another session. Only the newest can go back into it. */
      among: "newest" | "older" | null;
    }
  | { edit: null; entry: StrandedEntry }
);

/** What there is to settle. Edits to one file stand together, the newest first. */
function itemsOf({ edits, stranded }: Recovery): Item[] {
  const byPath = new Map<string, RecoveryEdit[]>();
  for (const edit of edits) byPath.set(edit.path, [...(byPath.get(edit.path) ?? []), edit]);
  return [
    ...[...byPath.values()].flatMap((same) =>
      same
        .sort((a, b) => b.savedAt - a.savedAt)
        .map((edit, i): Item => ({ id: edit.id, path: edit.path, edit, among: same.length === 1 ? null : i === 0 ? "newest" : "older" })),
    ),
    ...stranded.map((entry): Item => ({ id: entry.id, path: entry.path ?? entry.name, edit: null, entry })),
  ];
}

const isOlder = (item: Item) => item.edit !== null && item.among === "older";

const isTorn = (item: Item) => item.edit?.disk === "changed" || item.edit?.disk === "unreadable";

/** What happens to an item unless the user says otherwise. It never loses anything. */
const usual = (item: Item): Outcome => (isTorn(item) || isOlder(item) ? "keepBoth" : "restore");

/** Names the outcomes there are for an item, the usual one first. */
function outcomes(item: Item): [Outcome, string][] {
  if (!item.edit) return [["restore", "Put Back"], ["later", "Later"]];
  const rest: [Outcome, string][] = [["later", "Later"], ["discard", "Discard"]];
  if (isOlder(item)) return [["keepBoth", "Keep Both"], ...rest];
  if (item.edit.disk === "changed") return [["keepBoth", "Keep Both"], ["restore", "Use My Edits"], ...rest];
  if (item.edit.disk === "unreadable") return [["keepBoth", "Keep Both"], ...rest];
  return [["restore", "Restore"], ...rest];
}

/** The outcomes to pick from, if that takes more than the dialog's own buttons. */
function choicesFor(item: Item, alone: boolean) {
  if (!alone) return outcomes(item);
  return isTorn(item) ? outcomes(item).filter(([outcome]) => outcome !== "later") : [];
}

const labelOf = (item: Item, outcome: Outcome) => outcomes(item).find(([o]) => o === outcome)![1];

/** What is unusual about an item, for its row in the list. */
function stateOf(item: Item, now: number) {
  if (!item.edit) return "Didn't reach the Trash";
  if (item.among) return `${item.among === "older" ? "Older" : "Newest"} edits, ${ago(item.edit.savedAt, now)}`;
  if (item.edit.disk === "changed") return "Changed on disk too";
  if (item.edit.disk === "unreadable") return "Not text on disk now";
  if (item.edit.disk === "missing") return "Gone from the project";
  return null;
}

/** A name for the copy Keep Both makes, if it is free. */
const copyName = (path: string) => nameOf(path).replace(/(?=\.[^.]*$)|$/, "-recovered");

/** What an outcome does, in a sentence or two. */
function explain(item: Item, outcome: Outcome): ReactNode {
  if (!item.edit) {
    const kind = item.entry.kind;
    return (
      <>
        Pendulum closed while moving this {kind} to the Trash. It&apos;s safe, but hidden from your project
        {outcome === "later" ? (
          <>
            . To put it back later, click <strong>Recover…</strong> at the bottom of the window.
          </>
        ) : <>. <strong>Put Back</strong> returns it to where it was. You can then move it to the Trash again.</>}
      </>
    );
  }
  const { disk } = item.edit;
  if (outcome === "later") {
    return (
      <>
        Your edits are kept. To come back to them, click <strong>Recover…</strong> at the bottom of the window.
      </>
    );
  }
  if (outcome === "discard") {
    return (
      <>
        <strong className="recovery-deletes">Deletes your unsaved edits for good.</strong>
        {disk !== "missing" && " The file on disk stays as it is."}
      </>
    );
  }
  if (disk === "missing" && !isOlder(item)) return "The file is gone from the project. This puts it back, with your edits.";
  if (disk === "unchanged" && !isOlder(item)) return "Opens the file with your edits back in it.";
  if (outcome === "restore") return "Your edits replace the newer version on disk. You can undo this until you close the file.";
  return (
    <>
      {isOlder(item)
        ? "You have newer edits to this file as well."
        : disk === "changed"
          ? "This file changed on disk too."
          : "The file on disk isn't text any more."}{" "}
      {isOlder(item) ? "These" : "Your edits"} go in a new file
      next to it, like <strong>{copyName(item.path)}.</strong>
    </>
  );
}

/** Reads an edit's text, and the one on disk where there is one to compare with. */
function EditText({ core, edit, losing, now }: { core: ProjectPlatform; edit: RecoveryEdit; losing: Losing; now: number }) {
  const [texts, setTexts] = useState<{ mine: string; disk: string | null } | { error: string } | null>(null);
  const { id, path } = edit;
  const compare = edit.disk === "unchanged" || edit.disk === "changed";
  useEffect(() => {
    let cancelled = false;
    Promise.all([core.readRecovery(id), compare ? core.readText(path).catch(() => null) : null]).then(
      ([mine, disk]) => !cancelled && setTexts({ mine: mine.text, disk: disk?.text ?? null }),
      (error: unknown) => !cancelled && setTexts({ error: message(error) }),
    );
    return () => {
      cancelled = true;
    };
  }, [core, id, path, compare, edit.diskVersion]);
  if (texts === null) return <p className="diff-note" role="status">Reading your edits…</p>;
  if ("error" in texts) return <p className="dialog-error">Your edits can't be shown: {texts.error}</p>;
  return (
    <Versions
      name={nameOf(path)}
      mine={texts.mine}
      disk={texts.disk}
      rival={edit.disk === "changed"}
      losing={losing}
      note={<time title={exactly(edit.savedAt)}>Kept {ago(edit.savedAt, now)}</time>}
    />
  );
}

function ItemDetail({
  core,
  item,
  outcome,
  alone,
  busy,
  error,
  now,
  onChoose,
}: {
  core: ProjectPlatform;
  item: Item;
  outcome: Outcome;
  /** The only item: the dialog's own buttons leave it for later, or discard it. */
  alone: boolean;
  busy: boolean;
  error: string | undefined;
  now: number;
  onChoose(outcome: Outcome): void;
}) {
  const name = useId();
  const choices = choicesFor(item, alone);
  const folder = parentOf(item.path);
  const losing = outcome === "discard" ? "mine" : outcome === "restore" ? "disk" : null;
  return (
    <section className="recovery-detail" aria-label={item.path}>
      <div className="recovery-choice">
        <h3 title={item.path}>
          {folder !== "" && <span className="recovery-folder">{folder}/</span>}
          <span>{nameOf(item.path)}</span>
        </h3>
        {choices.length > 1 && (
          <div role="radiogroup" className="segments" aria-label={`What to do with ${item.path}`}>
            {choices.map(([choice, label]) => (
              <label key={choice} data-outcome={choice}>
                <input
                  type="radio"
                  name={name}
                  checked={choice === outcome}
                  disabled={busy}
                  onChange={() => onChoose(choice)}
                />
                <span>{label}</span>
              </label>
            ))}
          </div>
        )}
      </div>
      <p className="recovery-explain" aria-live="polite">
        {explain(item, outcome)}
      </p>
      {error && (
        <p className="recovery-error" role="alert">
          That didn&apos;t work: {error}. {item.edit ? "Your edits are still kept." : "It is still safe."}
        </p>
      )}
      {item.edit && <EditText key={item.id} core={core} edit={item.edit} losing={losing} now={now} />}
    </section>
  );
}

const Badge = ({ warn }: { warn: boolean }) => (
  <svg className="recovery-badge" data-warn={warn || undefined} viewBox="0 0 24 24" aria-hidden="true">
    <path d={warn ? "M12 6v7.5M12 17.5v.01" : "M6.5 12.5l3.5 3.5 7.5-8"} />
  </svg>
);

/** "1 file", "2 folders" or, for some of each, "3 items". */
export function countOf(stranded: StrandedEntry[]) {
  const kinds = new Set(stranded.map((entry) => entry.kind));
  const kind = kinds.size > 1 ? "item" : kinds.has("folder") ? "folder" : "file";
  return `${stranded.length} ${kind}${stranded.length === 1 ? "" : "s"}`;
}

const pathsOf = (items: { path: string }[]) => new Set(items.map((item) => item.path)).size;

const files = (n: number) => (n === 1 ? "1 file" : `${n} files`);

/** One entry of a plan: what to do with an item. */
export interface RecoverStep {
  id: string;
  action: QaRecoverAction;
}

/**
 * What the last session couldn't finish. Every item starts out with what loses nothing, so one
 * button settles them all; until it is pressed, choices only change the plan. Items left for later
 * stay as they are.
 */
export function RecoveryDialog({
  core,
  recovery,
  busy,
  onRecover,
  onLater,
}: {
  core: ProjectPlatform;
  recovery: Recovery;
  busy: boolean;
  /** Does the steps in order. Resolves to why steps failed, by id. */
  onRecover(steps: RecoverStep[]): Promise<ReadonlyMap<string, string>>;
  onLater(): void;
}) {
  const [now] = useState(() => Date.now());
  const { edits, stranded } = recovery;
  const items = itemsOf(recovery);
  // Older edits never come before the newest ones to their file.
  const first = (item: Item) => isTorn(item) && !isOlder(item);
  const torn = items.filter(first);
  const plain = items.filter((item) => !first(item));
  const ordered = [...torn, ...plain];

  // A choice is about the version on disk it was made for: when that changes, it is void.
  const [chosen, setChosen] = useState<ReadonlyMap<string, Outcome>>(new Map());
  const keyOf = (item: Item) => `${item.id} ${item.edit?.disk} ${item.edit?.diskVersion}`;
  const outcomeOf = (item: Item) => {
    const choice = chosen.get(keyOf(item));
    // Once the newest edits to a file are settled, older ones can have other outcomes than before.
    return choice && outcomes(item).some(([outcome]) => outcome === choice) ? choice : usual(item);
  };
  /** What was tried in vain for items, and why it failed, until the user chooses something else for them. */
  const [failures, setErrors] = useState<ReadonlyMap<string, { outcome: Outcome; why: string }>>(new Map());
  /** How many the last press of the button did settle. Said for as long as there are errors from it. */
  const [done, setDone] = useState(0);
  const choose = (some: Item[], outcome: Outcome) => {
    setChosen((before) => new Map([...before, ...some.map((item) => [keyOf(item), outcome] as const)]));
    setErrors((before) => new Map([...before].filter(([id]) => !some.some((item) => item.id === id))));
  };

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const selected = ordered.find((item) => item.id === selectedId) ?? ordered[0];
  const errors = new Map([...failures].filter(([id]) => items.some((item) => item.id === id)));
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    list.current?.querySelector("[aria-selected=true]")?.scrollIntoView?.({ block: "nearest" });
  }, [selected?.id]);
  if (!selected) return null;

  const alone = items.length === 1;
  const settling = ordered.filter((item) => !["later", "discard"].includes(outcomeOf(item)));
  const discarding = ordered.filter((item) => outcomeOf(item) === "discard");
  const discardingFiles = pathsOf(discarding);
  /** Not even one file's edits are restored: the button is a warning. */
  const discardsAll = discarding.length > 0 && !settling.some((item) => item.edit);
  const nothing = settling.length + discarding.length === 0;

  /** The button in the corner goes back to the usual choices, rather than discarding everything. */
  const undoes = items.some((item) => outcomeOf(item) !== usual(item));

  const retrying = settling.length > 0 && settling.every((item) => errors.get(item.id)?.outcome === outcomeOf(item)) && discarding.length === 0;

  const thing = settling.some((item) => !item.edit && item.entry.kind === "folder") ? "Item" : "File";
  const verb = settling.some((item) => item.edit) ? "Restore" : "Put Back";
  let action = `${verb} All`;
  if (busy) action = discardsAll ? "Discarding…" : "Restoring…";
  else if (nothing) action = "Done";
  else if (discardsAll && settling.length > 0) action = `Discard ${discarding.length}, Put Back ${settling.length}`;
  else if (discardsAll) action = discardingFiles === 1 ? "Discard Edits" : `Discard Edits to ${discardingFiles} Files`;
  else if (retrying) action = alone ? "Try Again" : `Retry ${pathsOf(settling)} ${thing}${pathsOf(settling) === 1 ? "" : "s"}`;
  else if (alone) action = labelOf(selected, outcomeOf(selected));
  else if (discarding.length > 0) action = `Restore ${settling.length}, Discard ${discarding.length}`;
  else if (settling.length < items.length) action = `${verb} ${settling.length} of ${items.length}`;

  const apply = () => {
    if (busy) return;
    if (nothing) return onLater();
    // The file on screen comes last, so it is the one in front afterwards. Nothing is discarded before then.
    const last = settling.filter((item) => item !== selected);
    if (settling.includes(selected)) last.push(selected);
    // A file that is gone comes back with its newest edits: older ones must not take its name first.
    last.sort((a, b) => Number(isOlder(a) && a.edit?.disk === "missing") - Number(isOlder(b) && b.edit?.disk === "missing"));
    const steps = [...last, ...discarding].map((item) => ({ id: item.id, action: outcomeOf(item) as QaRecoverAction }));
    setErrors(new Map());
    void onRecover(steps).then((failed) => {
      setErrors(new Map(steps.flatMap(({ id, action }) => (failed.has(id) ? [[id, { outcome: action, why: failed.get(id)! }]] : []))));
      setDone(steps.length - failed.size);
      const stuck = ordered.find((item) => failed.has(item.id));
      if (stuck) setSelectedId(stuck.id);
    });
  };

  const onListKey = (event: KeyboardEvent) => {
    const at = ordered.indexOf(selected);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: ordered.length - 1 }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    const next = Math.min(Math.max(to, 0), ordered.length - 1);
    setSelectedId(ordered[next]!.id);
    list.current?.querySelectorAll<HTMLElement>("[role=option]")[next]?.focus();
  };

  const row = (item: Item) => {
    const outcome = outcomeOf(item);
    const note = errors.has(item.id) ? "Didn't work" : stateOf(item, now);
    const folder = parentOf(item.path);
    return (
      <div
        key={item.id}
        role="option"
        aria-selected={item === selected}
        aria-label={[item.path, note, labelOf(item, outcome)].filter(Boolean).join(", ")}
        tabIndex={item === selected ? 0 : -1}
        className="recovery-row"
        data-outcome={outcome}
        data-failed={errors.has(item.id) || undefined}
        title={item.path}
        onClick={() => setSelectedId(item.id)}
      >
        <span className="recovery-name">{nameOf(item.path)}</span>
        <span className="recovery-outcome">{labelOf(item, outcome)}</span>
        <span className="recovery-where">
          {(folder !== "" || !note) && <span className="recovery-path">{folder || "Top folder"}</span>}
          {note && (
            <span className="recovery-state" data-torn={isTorn(item) || undefined}>
              {note}
            </span>
          )}
        </span>
      </div>
    );
  };
  const group = (title: string, some: Item[]) =>
    some.length > 0 && (
      <div role="group" aria-label={title}>
        {torn.length > 0 && plain.length > 0 && <div className="recovery-group" aria-hidden="true">{title}</div>}
        {some.map(row)}
      </div>
    );

  const stillKept = `${errors.size} didn't work, and ${errors.size === 1 ? "is" : "are"} still kept.`;
  // For a single file, the message beside it says it all.
  const detail = errors.size > 0 && !(alone && done === 0)
    ? [done > 0 && `${done} done.`, stillKept]
    : [
        edits.length > 0 && `${files(pathsOf(edits))} ${pathsOf(edits) === 1 ? "has" : "have"} edits that weren't saved.`,
        stranded.length > 0 && `${countOf(stranded)} didn't reach the Trash.`,
        edits.length > 0 && "Nothing is deleted unless you choose to.",
      ];
  return (
    <Modal
      title={edits.length > 0 ? "Your unsaved work is safe" : "Your files are safe"}
      className={alone ? "recovery recovery-alone" : "recovery"}
      icon={<Badge warn={errors.size > 0} />}
      detail={detail.filter(Boolean).join(" ")}
      onCancel={() => !busy && onLater()}
    >
      <div className="recovery-body">
        {!alone && (
          <div ref={list} role="listbox" aria-label="Files to recover" className="recovery-list" onKeyDown={onListKey}>
            {group("Two versions", torn)}
            {group(stranded.some((entry) => entry.kind === "folder") ? "Other items" : "Other files", plain)}
          </div>
        )}
        <ItemDetail
          core={core}
          item={selected}
          outcome={outcomeOf(selected)}
          alone={alone}
          busy={busy}
          error={errors.get(selected.id)?.why}
          now={now}
          onChoose={(outcome) => choose([selected], outcome)}
        />
      </div>
      <footer className="recovery-footer">
        {discarding.length > 0 && !alone && (
          <p className="recovery-warning" role="status">
            <span>Edits to&nbsp;</span>
            {discardingFiles === 1 ? (
              <span className="recovery-warned" title={discarding[0]!.path}>
                {nameOf(discarding[0]!.path)}
              </span>
            ) : (
              <span>{files(discardingFiles)}</span>
            )}
            <span>&nbsp;will be deleted.</span>
          </p>
        )}
        {edits.length > 0 && !(alone && isTorn(selected)) && (
          <button
            type="button"
            className="link-button"
            data-undo={undoes || undefined}
            disabled={busy}
            onClick={() => {
              if (!undoes) return choose(items.filter((item) => item.edit), "discard");
              setChosen(new Map());
              setErrors(new Map());
            }}
          >
            {alone ? (undoes ? "Keep Edits" : "Discard Edits") : undoes ? "Reset Choices" : "Discard All Edits"}
          </button>
        )}
        <span className="recovery-space" />
        {!nothing && (
          <button type="button" disabled={busy} onClick={onLater}>
            Decide Later
          </button>
        )}
        <button
          type="button"
          data-autofocus
          className={discardsAll ? "danger" : "primary"}
          aria-disabled={busy || undefined}
          onClick={apply}
        >
          {action}
        </button>
      </footer>
    </Modal>
  );
}

/** Open files that can't be saved until the user chooses a version. */
export function Conflicts({
  conflicts,
  dirty,
  disabled,
  onResolve,
}: {
  conflicts: ReadonlyMap<string, Conflict>;
  dirty: ReadonlySet<string>;
  disabled: boolean;
  /** `null`: nothing can be done about them here. */
  onResolve: ((path: string) => void) | null;
}) {
  if (conflicts.size === 0) return null;
  return (
    <section className="settings-issues" role="alert" aria-label="Files changed outside Pendulum">
      <ul>
        {[...conflicts].map(([path, conflict]) => (
          <li key={path}>
            {conflict === "missing" ? `${path} was deleted or moved` : `${path} was changed`} outside Pendulum
            {dirty.has(path)
              ? ". Your edits are in the editor, but not saved."
              : `${conflict === "missing" ? "" : ", and can't be shown any more"}. The editor still has its text from before.`}{" "}
            {onResolve && (
              <button type="button" className="link-button" disabled={disabled} onClick={() => onResolve(path)}>
                Resolve {nameOf(path)}…
              </button>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

/** What to do about a file that is no longer on disk as the editor has it (`null`: gone, or unreadable). */
export type Resolution = "keepBoth" | "mine" | "disk";

export function ConflictDialog({
  core,
  path,
  mine,
  dirty,
  revision,
  busy,
  error,
  onResolve,
  onCancel,
}: {
  core: ProjectPlatform;
  path: string;
  /** The text in the editor. */
  mine: string;
  /** Whether it has unsaved changes. */
  dirty: boolean;
  /** Another number each time the file may have changed on disk again, which is then read again. */
  revision: number;
  busy: boolean;
  error: string | null;
  onResolve(resolution: Resolution, disk: TextFile | null): void;
  onCancel(): void;
}) {
  const [disk, setDisk] = useState<{ file: TextFile | null } | { error: string } | null>(null);
  useEffect(() => {
    let cancelled = false;
    core.readText(path).then(
      (file) => {
        // The same as before stays as it is, with what the user has unfolded of it.
        if (!cancelled) setDisk((shown) => (shown && "file" in shown && shown.file?.version === file.version ? shown : { file }));
      },
      (error: unknown) => {
        if (cancelled) return;
        const gone = fileProblem(error) === "missing";
        setDisk(gone ? { file: null } : { error: message(error) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [core, path, revision]);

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
        {action(dirty ? "Discard Mine and Close" : "Close File", "disk", null, "dialog-action-start")}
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
        <Versions name={name} mine={mine} disk={disk.file.text} rival losing={null} />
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
