import { DEFAULT_IDLE_MS } from "./builds";

/** Whether and when trusted projects compile by themselves. Kept on this computer, for all of them. */
export interface AutoCompile {
  enabled: boolean;
  /** How long after the last change. */
  idleMs: number;
}

export const IDLE_CHOICES_MS = [1000, 2000, 5000, 10_000];

const KEY = "pendulum.autoCompile.v1";
const DEFAULTS: AutoCompile = { enabled: true, idleMs: DEFAULT_IDLE_MS };

export function readAutoCompile(storage: Storage | undefined): AutoCompile {
  try {
    const kept = JSON.parse(storage?.getItem(KEY) ?? "null") as Partial<AutoCompile> | null;
    return {
      enabled: typeof kept?.enabled === "boolean" ? kept.enabled : DEFAULTS.enabled,
      idleMs: IDLE_CHOICES_MS.find((ms) => ms === kept?.idleMs) ?? DEFAULTS.idleMs,
    };
  } catch {
    return DEFAULTS;
  }
}

export function keepAutoCompile(storage: Storage | undefined, choice: AutoCompile) {
  try {
    storage?.setItem(KEY, JSON.stringify(choice));
  } catch {
    // Storage can be full or unavailable: the choice then lasts until the app is closed.
  }
}
