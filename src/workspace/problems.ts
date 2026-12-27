import type { BuildReport, Diagnostic } from "../platform";

/** What is wrong, once, with every place in the project where it is. */
export interface Problem {
  severity: Diagnostic["severity"];
  message: string;
  /** Empty when the build didn't say where, or it isn't in the project. */
  places: Place[];
}

export interface Place {
  file: string;
  line: number | null;
}

/** LaTeX ends messages with where they are about. Without that, the same one in two places reads the same. */
const withoutPlace = (message: string) => message.replace(/ on page \d+(?= )/, "").replace(/ on input line \d+/, "");

/**
 * What a build found, for people to go through: errors first, and what is said about several places
 * only once. The report itself stays as it is for everything else that reads it.
 */
export function problemsOf({ outcome, message, diagnostics }: BuildReport): Problem[] {
  const problems = new Map<string, Problem>();
  // Why it failed, where no error says so.
  if (outcome !== "succeeded" && message !== null) problems.set("", { severity: "error", message, places: [] });
  for (const { severity, message, file, line } of diagnostics) {
    const text = file !== null && line !== null ? withoutPlace(message) : message;
    const key = `${severity} ${text}`;
    const problem = problems.get(key) ?? { severity, message: text, places: [] };
    problems.set(key, problem);
    if (file !== null && !problem.places.some((p) => p.file === file && p.line === line)) problem.places.push({ file, line });
  }
  const all = [...problems.values()];
  return [...all.filter((p) => p.severity === "error"), ...all.filter((p) => p.severity !== "error")];
}
