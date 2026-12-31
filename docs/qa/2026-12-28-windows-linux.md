# Automated runs on Windows and Linux (2026-12-28)

How QA mode, `npm run smoke` and `npm run measure` stay out of the user's way there. macOS has
[its own report](2026-12-11-macos-window.md). Measured on GitHub's `windows-latest` (1024×768 display) and
`ubuntu-latest` runners, with the release build before and after the change.

## Windows: a window beyond every display

The window is at −30000, −30000. It never activates, and is out of the taskbar and Alt+Tab
(`src-tauri/src/background.rs`). Notepad was the app in use:

| | Before | After |
|---|---|---|
| Screenshots that differed from the user's screen, during smoke runs | 537 of 616 | 0 of 570 |
| Launches that took the keyboard focus | 2 of 2 | 0 of 4 |
| Animation frames fired / missed in a measurement run | 647 / 0 | 647 / 0 |

- **Virtual desktops.** A QA app kept drawing after the user switched to another virtual desktop.
- **Occlusion.** Chromium can stop drawing in windows nobody sees. Turning that off (`CalculateNativeWinOcclusion`)
  made no difference to WebView2, so the app doesn't.
- **What didn't work.** Giving the window that position when creating it: Tauri ignores a starting position on no
  display and shows the window on the main one. It took no focus and passed every check, and only a screenshot showed it.
  So the window starts hidden, and is shown only once Windows confirms that it is on no display. Otherwise the run fails.
- **Check.** `npm run smoke` asks Windows which app has the focus every 50 ms, and fails if it is Pendulum.

## Linux: a display of its own

A Wayland app can't place or hide its window, or decline focus. So the scripts start the app on a virtual display
(Xvfb, `scripts/virtual-display.mjs`), which needs a key to connect. It ends with its last connection. The script holds
one until the app is up, so the display ends when both are gone, also if they are killed. The exception is a script
killed in the moment before it has connected: then an idle Xvfb stays behind.

| | Before | After |
|---|---|---|
| Pendulum windows on the user's display, over two measurement runs | 1 (249 looks) | 0 (254 looks) |
| Animation frames fired / missed in a measurement run | 625 / 22 | 625 / 22 |

- **No Xvfb.** The scripts say how to install it, rather than open a window on the user's display. QA mode still can,
  with `--window visible`.
- **Timings.** Xvfb draws in software, so compare them only with other runs under Xvfb.
- **Not covered.** The user's display in this test was X11, also virtual. No Wayland desktop was tried.
