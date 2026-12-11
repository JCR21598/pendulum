# QA window on macOS (2026-12-11)

How QA mode (`npm run qa`) keeps the app's web view drawing without getting in the user's way, and the
measurements behind it. Background: the bootstrap report found that WKWebView stops drawing in hidden or fully
covered windows ([2026-12-09-macos.md](../perf/2026-12-09-macos.md), issue 1). pdf.js renders pages from animation
frames, so a window that isn't drawing never shows the PDF, and screenshots of it are stale.

- **Machine:** Apple M3 Pro, macOS 26.6.2, one built-in 2x display, Stage Manager off.
- **Build:** the QA build (`cargo build --profile qa --features qa`), debug Rust, the same frontend as release.
- **How:** each placement was launched with the sample project. We recorded the window server's view of the
  window (`CGWindowListCopyWindowInfo`: bounds, alpha, on-screen), the app's activation state
  (`NSRunningApplication`), whether the frontmost app changed, QA state right after startup and 15 s later
  (`window.rendering` is true when an animation frame runs within 250 ms), and a screenshot.

## Result: the default, `invisible`

A borderless, fully transparent (`alphaValue` 0) window that ignores mouse events. It floats on every Space,
full-screen ones included, stays put in Mission Control, and overlaps the main display by one point. WebKit's
window occlusion detection is turned off for its web view. The app uses the accessory activation policy, so it has
no Dock icon or menu bar and isn't in the app switcher, and it never activates.

| Window mode | Ready after | Bounds (x, y, w×h) | Alpha | App active? | Frontmost app changed? | Drawing (0 s / 15 s) | Screenshot |
|---|---:|---|---:|---|---|---|---|
| `invisible` (default) | 0.7 s | −1279, 100, 1280×800 | 0 | no (accessory) | no | yes / yes | 2560×1600 PNG |
| `visible` (fallback) | 0.7 s | 24, 48, 1280×800 | 1 | no (regular) | no | yes / yes | 2560×1600 PNG |
| `offscreen` (test only) | never: start times out | −20000, −20000, 1280×800 | 1 | no (accessory) | no | no / no | refused: `notRendering` |

The `invisible` screenshot shows the full workspace, including the edited line and the rendered first PDF page, even
though nothing of the window is visible on the display.

## What didn't work, and why the design looks like this

Measured while choosing the default, with a temporary placement switch that has since been removed:

| Placement | Drawing? | Notes |
|---|---|---|
| Titled window moved to −20000, −20000 | yes, but visible | macOS keeps a titled window's title bar on screen: it was clamped back to x = −1240, leaving a 40 pt strip of the window visible. Hence borderless. |
| Borderless, −20000, −20000 | **no** | A window on no display gets no display refresh, so animation frames never run, even with occlusion detection off. |
| Borderless, 1 pt on screen, opaque | yes | Only one column of pixels is visible, but it is visible. |
| On screen, transparent, click-through, occlusion detection **on** | **no** | WebKit treats the transparent window as occluded and stops drawing. |
| On screen, transparent, click-through, occlusion detection off | yes | |
| 1 pt on screen, transparent, click-through, occlusion detection off | yes | Became the default. |

Two more findings:

- **Spaces and Mission Control.** A window that belongs to one Space isn't on screen while another Space is showing,
  for example a full-screen app, so it stops drawing. An earlier `invisible` build, which stayed on its own Space
  at normal window level, stalled for 20–90 s at a time during ordinary desktop use; once the window server even
  reported it scaled down, as Mission Control shows windows. After the window joined every Space and floated
  above other windows, the stalls stopped: each of more than ten starts since was ready within 1.5 s. Being transparent and
  click-through, it still never covers anything.
- **Focus.** By default Tauri activates the app at launch, which took focus from the user's app. QA builds turn that
  off (`activate_ignoring_other_apps(false)`) and set the accessory policy before the event loop starts.

## Limits

- **Locked screen, display asleep.** Web views stop drawing then, whatever the window does. QA mode doesn't hide
  this. `state` reports `window.rendering: false`, `screenshot` fails with `notRendering`, commands that wait for
  the UI fail with `timeout` after 20 s, and `npm run qa` reports a window that isn't drawing instead of waiting
  forever. `npm run test:qa` checks this with the `offscreen` mode.
- **Private API.** Turning off occlusion detection uses WKWebView's `_setWindowOcclusionDetectionEnabled:`. Only QA
  builds call it, after checking that the web view responds to it; the release binary contains no reference to it.
  If a future macOS drops it, the app logs that, and QA state will show `rendering: false`. Use
  `npm run qa -- --window visible` until it's fixed.
- **Other platforms (not verified yet).** Windows and Linux use the `visible` window: labelled with "QA" and the
  branch, on top, never focused, and closed when idle (30 minutes by default). Screenshots are macOS-only for now
  and return `unsupported` elsewhere. The CI story should run `npm run test:qa` there (on Linux under `xvfb-run`).
