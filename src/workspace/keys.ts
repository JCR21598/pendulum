// The platform's command modifier ("Mod" in the docs): Command on a Mac, Control elsewhere.

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.userAgent);
export const modLabel = isMac ? "⌘" : "Ctrl";

/** Whether the command modifier is held, whatever else is. */
export const hasMod = (event: { metaKey: boolean; ctrlKey: boolean }) => (isMac ? event.metaKey : event.ctrlKey);
