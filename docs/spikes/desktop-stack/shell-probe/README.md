# Desktop shell probe (spike)

Disposable probe for the desktop-stack spike (Trello `neymCTHk`). Electron and Tauri both load
the same CodeMirror 6 + PDF.js page (`web/probe.js`). `drive.py` launches each app through
LaunchServices and records:

- time to page ready;
- idle and post-work memory, including the out-of-process WebKit helpers that Tauri's WKWebView uses;
- the page's editor and PDF timings.

After the editor/PDF workload, each launch also runs two traces against real projects (paper and thesis
fixtures with a warm latexmk build, prepared by `drive.py`):

- **edit → visible PDF:** edit the marker line in a depth-4 file, atomic save, `latexmk -norc` incremental
  (`shell_escape=f`), SyncTeX forward to find the page, PDF bytes over IPC, PDF.js render of that page, next
  frame. The edit marker must appear in the rendered page's text (20 paper + 10 thesis edits per launch);
- **project switch:** read the other project's source, replace the editor state, load its PDF, render page 1,
  next frame (20 alternations per launch).

Samples during which the window was hidden are flagged and excluded.

```sh
npm install && node node_modules/electron/install.js
python3 ../latex-bench/gen_fixtures.py /tmp/fx
python3 make-assets.py /tmp/fx /tmp/assets && ASSETS_DIR=/tmp/assets npm run build:web
npm run build:electron && npx tauri build --bundles app      # needs Rust
python3 drive.py --app out/PendulumProbeElectron-darwin-arm64/PendulumProbeElectron.app --runs 5 \
  --out e.jsonl --fixtures /tmp/fx --work /tmp/work-e
python3 drive.py --app src-tauri/target/release/bundle/macos/PendulumProbeTauri.app --runs 5 \
  --out t.jsonl --fixtures /tmp/fx --work /tmp/work-t
python3 summarize.py e.jsonl t.jsonl
```

Package sizes in the findings were measured with empty assets; a build with the test assets embeds ~18 MB more.

The recorded results used Tauri 2.12.5. The probe has since moved to 2.13.0 for a `glib` security fix, and the
benchmarks were not rerun.

Both windows open always-on-top and on every Space, and the driver declares user activity every 20 s so the
screensaver can't start. Still, run it on an unlocked display and leave the Mac alone. WebKit stops animation frames and throttles timers in
windows it considers hidden, so Tauri results from a locked screen are incomplete. The page
reports `rafFired` and `rafMissed` so you can confirm frames were actually produced.
