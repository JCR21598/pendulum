// The platform's command modifier ("Mod" in the docs): Command on a Mac, Control elsewhere.

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.userAgent);
export const modLabel = isMac ? "⌘" : "Ctrl";

/** The tab that `key` moves to from `tab`, if it does: the ARIA tabs pattern. */
export function nextTab<T>(key: string, tabs: readonly T[], tab: T): T | undefined {
  const [at, count] = [tabs.indexOf(tab), tabs.length];
  const to = { ArrowRight: (at + 1) % count, ArrowLeft: (at - 1 + count) % count, Home: 0, End: count - 1 }[key];
  return to === undefined ? undefined : tabs[to];
}

/** Whether the command modifier is held, whatever else is. */
export const hasMod = (event: { metaKey: boolean; ctrlKey: boolean }) => (isMac ? event.metaKey : event.ctrlKey);
