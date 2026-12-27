# Performance reports

Measurements of the app on reference machines, produced with `npm run measure` (see the [README](../../README.md)).
Each report lists its machine, its raw JSONL and the issues it found. Budgets from the
[desktop-stack spike](../spikes/desktop-stack/README.md) are guides, not gates.

| Report | Platform | Notes |
|---|---|---|
| [2026-12-09-macos.md](2026-12-09-macos.md) | macOS 26.6, Apple M3 Pro | First measurements after the Tauri bootstrap; includes screenshots ([initial](2026-12-09-macos-initial.jpg), [after keyboard resizing and zoom](2026-12-09-macos-keyboard.jpg)) |
| [2026-12-26-macos.md](2026-12-26-macos.md) | macOS (Darwin 25.6.0), Apple M3 Pro | The PDF preview: byte budget, 40 reloads and resizes |

## The preview's memory budget

The bitmaps of drawn PDF pages take **256 MiB** at most (`PREVIEW_BUDGET_BYTES` in `src/workspace/pdf/viewer.ts`), at
4 bytes a pixel. A Letter page that fits the width of a large preview takes about 20 MB on a 2x display, so that is a
dozen pages.

- When a page needs room, the ones not looked at for longest go. Pages in view and next to it stay.
- So that those always fit, a page gets a quarter of the budget at most, or less if more than four are near the view. At
  the highest zoom levels pages are therefore drawn a little less sharp than the display could show.
- The budget covers one version of the PDF. While a newer one is opened, the old one keeps its pages until the new one's
  first page is drawn.
- pdf.js's own memory for the open document (its fonts and images) comes on top, and is released with the document.

Tests in `src/workspace/pdf/viewer.test.ts` check the budget at every zoom level, and that replaced versions release
their canvases, observers and listeners. `npm run measure` reports the most that was used (`pdf.maxCachedMb`) and the
memory after 10 and after 40 versions (`measure.versions.settled` and `measure.versions`).
