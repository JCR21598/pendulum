# Performance reports

Measurements of the app on reference machines, produced with `npm run measure` (see the [README](../../README.md)).
Each report lists its machine, its raw JSONL and the issues it found. Budgets from the
[desktop-stack spike](../spikes/desktop-stack/README.md) are guides, not gates.

| Report | Platform | Notes |
|---|---|---|
| [2026-12-09-macos.md](2026-12-09-macos.md) | macOS 26.6, Apple M3 Pro | First measurements after the Tauri bootstrap; includes screenshots ([initial](2026-12-09-macos-initial.jpg), [after keyboard resizing and zoom](2026-12-09-macos-keyboard.jpg)) |
| [2026-12-28-macos.md](2026-12-28-macos.md) | macOS (Darwin 25.6.0), Apple M3 Pro | The PDF preview: byte budget, 40 reloads and resizes |

## The preview's memory budget

The bitmaps of drawn PDF pages take **256 MiB** at most (`PREVIEW_BUDGET_BYTES` in `src/workspace/pdf/viewer.ts`), at
4 bytes a pixel. A Letter page that fits the width of a large preview takes about 20 MB on a 2x display, so that is a
dozen pages.

- It covers everything: pages kept, pages being drawn, and both versions of the PDF while a newer one is made ready.
- When a page needs room, the ones not looked at for longest go. A page in view keeps its bitmap until it is drawn anew.
- So that those always fit, one page is drawn at a time over all versions, and the pages near the view get about 100 MiB
  together, 51 MiB each at most. As much again is for a newer version, and the rest for the page being drawn. At the
  highest zoom levels, or with many pages in view at once, pages are therefore drawn less sharp than the display could
  show.
- pdf.js's own memory for the open document (its fonts and images) comes on top, and is released with the document.

Tests in `src/workspace/pdf/viewer.test.ts` check the budget at every zoom level, while pages are drawn, as the preview
grows and while versions replace each other, also in random order, and that replaced versions release their canvases,
observers and listeners. `npm run measure` reports the most that was used (`pdf.maxCachedMb`) and the
memory after 10 and after 40 versions (`measure.versions.settled` and `measure.versions`).
