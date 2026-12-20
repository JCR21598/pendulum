import { type KeyboardEvent, useEffect, useId, useLayoutEffect, useRef, useState } from "react";

export interface SelectOption<T extends string> {
  value: T;
  label: string;
}

/** Space kept between the list and the window's edge. */
const MARGIN = 8;
const MAX_HEIGHT = 260;
/** Letters typed within this time of each other search for one label. */
const TYPING_MS = 600;

/**
 * A dropdown that looks and opens the same on every platform, as wide as its field. Focus stays on
 * the field; the list follows the arrow keys, Home, End and typed letters. Enter or Space picks,
 * Escape closes only the list.
 */
export function Select<T extends string>({
  labelledBy,
  describedBy,
  value,
  options,
  placeholder = "",
  disabled,
  autoFocus,
  onChange,
}: {
  /** The id of the visible label. */
  labelledBy: string;
  describedBy?: string;
  /** The chosen value; the placeholder is shown when no option has it. */
  value: T | "";
  options: SelectOption<T>[];
  placeholder?: string;
  disabled?: boolean;
  /** Takes focus when its dialog opens. */
  autoFocus?: boolean;
  onChange(value: T): void;
}) {
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const typed = useRef({ text: "", at: 0 });
  const id = useId();
  const chosen = options.findIndex((o) => o.value === value);
  const shown = open && !disabled && options.length > 0;

  const show = (index = Math.max(chosen, 0)) => {
    setActive(index);
    setOpen(true);
  };
  const pick = (index: number) => {
    const option = options[index];
    setOpen(false);
    if (option && option.value !== value) onChange(option.value);
  };

  // The list is fixed to the window so the dialog neither clips it nor grows: below the field, or
  // above it when there is more room there.
  useLayoutEffect(() => {
    if (!shown || !button.current || !list.current) return;
    const field = button.current.getBoundingClientRect();
    const below = window.innerHeight - field.bottom - MARGIN - 4;
    const above = field.top - MARGIN - 4;
    const up = below < Math.min(list.current.scrollHeight, MAX_HEIGHT) && above > below;
    const { style } = list.current;
    style.left = `${field.left}px`;
    style.width = `${field.width}px`;
    style.maxHeight = `${Math.min(MAX_HEIGHT, up ? above : below)}px`;
    style.top = up ? "auto" : `${field.bottom + 4}px`;
    style.bottom = up ? `${window.innerHeight - field.top + 4}px` : "auto";
  }, [shown, options.length]);

  useEffect(() => {
    if (shown) list.current?.children[active]?.scrollIntoView?.({ block: "nearest" });
  }, [shown, active]);

  // The field moves when the window is resized or the dialog scrolls.
  useEffect(() => {
    if (!shown) return;
    const close = (event: Event) => {
      if (event.target !== list.current) setOpen(false);
    };
    window.addEventListener("resize", close);
    document.addEventListener("scroll", close, true);
    return () => {
      window.removeEventListener("resize", close);
      document.removeEventListener("scroll", close, true);
    };
  }, [shown]);

  /** The option the letters typed so far lead to; the same letter again goes to the next match. */
  const search = (key: string, from: number) => {
    const now = Date.now();
    const text = (now - typed.current.at < TYPING_MS ? typed.current.text : "") + key.toLowerCase();
    typed.current = { text, at: now };
    const repeated = [...text].every((c) => c === text[0]);
    const wanted = repeated ? text[0]! : text;
    const start = repeated ? from + 1 : Math.max(from, 0);
    return options.map((_, i) => (start + i) % options.length).find((i) => options[i]!.label.toLowerCase().startsWith(wanted));
  };

  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    const { key } = event;
    if (event.ctrlKey || event.metaKey || options.length === 0) return;
    const last = options.length - 1;
    const typing = key.length === 1 && (key !== " " || Date.now() - typed.current.at < TYPING_MS);
    if (typing) {
      const from = shown ? active : chosen;
      show(search(key, from) ?? Math.max(from, 0));
    } else if (!shown) {
      if (!["ArrowDown", "ArrowUp", "Enter", " "].includes(key)) return;
      show();
    } else if (key === "ArrowDown") setActive(Math.min(active + 1, last));
    else if (key === "ArrowUp") setActive(Math.max(active - 1, 0));
    else if (key === "Home") setActive(0);
    else if (key === "End") setActive(last);
    else if (key === "Enter" || key === " ") pick(active);
    else if (key === "Escape") setOpen(false);
    else return;
    event.preventDefault();
    event.stopPropagation();
  };

  return (
    <div className="select">
      <button
        ref={button}
        type="button"
        role="combobox"
        className="select-field"
        aria-labelledby={labelledBy}
        aria-describedby={describedBy}
        aria-haspopup="listbox"
        aria-expanded={shown}
        aria-controls={shown ? `${id}list` : undefined}
        aria-activedescendant={shown ? `${id}${active}` : undefined}
        data-autofocus={autoFocus || undefined}
        disabled={disabled}
        // WebKit doesn't focus a clicked button, and would take focus from this one.
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          button.current?.focus();
          if (shown) setOpen(false);
          else show();
        }}
        onKeyDown={onKeyDown}
        onBlur={() => setOpen(false)}
      >
        <span className={chosen < 0 ? "select-value select-placeholder" : "select-value"}>
          {options[chosen]?.label ?? placeholder}
        </span>
        <svg className="select-arrow" viewBox="0 0 12 12" aria-hidden="true">
          <path d="M3 4.5 6 7.5 9 4.5" />
        </svg>
      </button>
      {shown && (
        <ul
          ref={list}
          id={`${id}list`}
          role="listbox"
          aria-labelledby={labelledBy}
          className="menu select-list"
          onMouseDown={(event) => event.preventDefault()}
        >
          {options.map((option, i) => (
            <li
              key={option.value}
              id={`${id}${i}`}
              role="option"
              aria-selected={i === chosen}
              className={i === active ? "select-option select-active" : "select-option"}
              onMouseMove={() => i !== active && setActive(i)}
              onClick={() => pick(i)}
            >
              {option.label}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
