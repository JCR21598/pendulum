import assert from "node:assert/strict";
import { test } from "node:test";
import { DEFAULT_LINES, largeTex, thesisChapters } from "./large-file.mjs";

test("the large-file fixture is one complete document of at least the requested lines", () => {
  const chapters = thesisChapters();
  assert.ok(chapters.length > 10, "reads the thesis chapters");
  const text = largeTex(chapters, 5_000);
  const lines = text.split("\n").length - 1;
  assert.ok(lines >= 5_000 && lines < 5_000 + 2_100, `${lines} lines`);
  assert.match(text, /^\\documentclass\{book\}\n\\begin\{document\}\n% copy 1 of chapters\//);
  assert.ok(text.endsWith("\\end{document}\n"));
});

test("by default it stays under the editor's 8 MiB limit", () => {
  const bytes = Buffer.byteLength(largeTex(thesisChapters(), DEFAULT_LINES));
  assert.ok(bytes < 8 * 1024 * 1024, `${bytes} bytes`);
});
