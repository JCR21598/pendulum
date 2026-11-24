# Desktop shell probe (spike)

Disposable probe for the desktop-stack spike (Trello `neymCTHk`). Electron and Tauri both load
the same CodeMirror 6 + PDF.js page (`web/probe.js`). `drive.py` launches each app through
LaunchServices and records:

- time to page ready;
- idle and post-work memory, including the out-of-process WebKit helpers that Tauri's WKWebView uses;
- the page's editor and PDF timings.

```sh
npm install && node node_modules/electron/install.js
ASSETS_DIR=/path/with/chapter.tex+large.tex+thesis.pdf npm run build:web
npm run build:electron && npm run build:tauri       # needs Rust; DMG step needs an interactive session
python3 drive.py --app out/PendulumProbeElectron-darwin-arm64/PendulumProbeElectron.app --runs 10 --out e.jsonl
python3 drive.py --app src-tauri/target/release/bundle/macos/PendulumProbeTauri.app --runs 10 --out t.jsonl
```

Run it on an unlocked, awake display. WebKit stops animation frames and throttles timers in
windows it considers hidden, so Tauri results from a locked screen are incomplete. The page
reports `rafFired` and `rafMissed` so you can confirm frames were actually produced.
