import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

// Components reach the core only through the platform adapter. ESLint enforces this while editing;
// this test enforces it in `npm test` too.
const srcDir = join(import.meta.dirname);
const platformDir = join(srcDir, "platform") + sep;

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sourceFiles(path);
    return /\.(ts|tsx)$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
  });
}

describe("platform boundary", () => {
  it("keeps Tauri imports inside src/platform", () => {
    const offenders = sourceFiles(srcDir)
      .filter((file) => !file.startsWith(platformDir))
      .filter((file) => /from\s+["']@tauri-apps\/|import\(\s*["']@tauri-apps\//.test(readFileSync(file, "utf8")))
      .map((file) => relative(srcDir, file));
    expect(offenders).toEqual([]);
  });

  it("finds the files it checks", () => {
    expect(sourceFiles(srcDir).length).toBeGreaterThan(5);
  });
});
