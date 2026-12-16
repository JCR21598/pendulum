// The large-file fixture: one main.tex of at least --lines lines (default 40,000, about 6.6 MB),
// made by repeating the thesis fixture's chapters. It checks that the editor stays usable with a
// source far larger than real ones, below the core's 8 MiB limit for files the editor opens.
// Generated rather than committed, to keep megabytes of repeated text out of git.
//
//   node scripts/fixtures/large-file.mjs <out-dir> [--lines N]
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const THESIS = join(dirname(fileURLToPath(import.meta.url)), "../../fixtures/test-projects/thesis");
export const DEFAULT_LINES = 40_000;

/** The thesis chapter sources, as `[project-relative path, text]`, in path order. */
export function thesisChapters(root = THESIS) {
  const files = readdirSync(join(root, "chapters"), { recursive: true })
    .map(String)
    .filter((name) => name.endsWith(".tex"))
    .sort();
  return files.map((name) => [relative(root, join(root, "chapters", name)), readFileSync(join(root, "chapters", name), "utf8")]);
}

/** A complete document with at least `minLines` lines: the chapters repeated, each copy marked. */
export function largeTex(chapters, minLines = DEFAULT_LINES) {
  const parts = ["\\documentclass{book}", "\\begin{document}"];
  let lines = parts.length + 1;
  for (let copy = 1; lines < minLines; copy++) {
    for (const [path, text] of chapters) {
      const block = `% copy ${copy} of ${path}\n${text.trimEnd()}`;
      parts.push(block);
      lines += block.split("\n").length;
    }
  }
  parts.push("\\end{document}");
  return `${parts.join("\n")}\n`;
}

function main(args) {
  const out = args[0];
  const at = args.indexOf("--lines");
  const lines = at === -1 ? DEFAULT_LINES : Number(args[at + 1]);
  if (!out || out.startsWith("--") || !Number.isInteger(lines) || lines < 1) {
    console.error("usage: node scripts/fixtures/large-file.mjs <out-dir> [--lines N]");
    process.exit(2);
  }
  const text = largeTex(thesisChapters(), lines);
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "main.tex"), text);
  console.log(`Wrote ${join(out, "main.tex")}: ${text.split("\n").length - 1} lines, ${Buffer.byteLength(text)} bytes.`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main(process.argv.slice(2));
