# Measurements outside bench.py (2026-11-24, M3 Pro, macOS 26.6.2, TeX Live 2026/Homebrew)

## Per-pass cost of the preamble (10 runs each, seconds, including ~30 ms of timer process overhead)
- pdflatex: bare report 0.205-0.254; fixture preamble + biblatex 0.929-1.086
- xelatex: bare 0.284-0.340; preamble 1.284-1.427
- lualatex: bare 0.319-0.382; preamble 1.399-1.543

## Precompiled preamble (mylatexformat), one pdflatex pass on a warm build, 10 runs each
- paper: plain 1.452-1.568 s; with -fmt 0.957-1.113 s (output: no unresolved refs)
- thesis: plain 3.521-3.678 s; with -fmt 3.067-3.188 s; with -fmt and -draftmode 2.822-2.905 s
- format file: ~7.8 MB

## Incremental Biber thesis edit
`latexmk` applies only the `pdflatex` rule (Biber is not re-run) on a text-only edit, verified on 2 edits.

## Shell package sizes (unsigned, arm64, same 2.9 MB web bundle, no test assets)
- Electron 45.4.1 (@electron/packager 20.3.0, asar): .app 254 MiB (Frameworks 252 MiB), UDZO DMG 131,009,599 B, zip 119,871,101 B
- Tauri 2.12.5 (release, LTO, opt-level s, strip): .app 4.6 MiB, UDZO DMG 2,331,210 B, zip 1,969,650 B

## Nested \include with an out-of-tree build dir (post-review check)
latexmk 4.87 -outdir creates only one directory level: \include{chapters/nested/part} fails with
"Couldn't create directory .../chapters/nested" and "I can't write on file chapters/nested/part.aux";
pre-creating the mirrored subdirectory fixes it. The fixtures use \input, so the matrix did not hit this.

## Untrusted-build settings
TeX Live default shell_escape = p (restricted); kpathsea honours shell_escape=f from the environment (verified with
kpsewhich). latexmk -norc skips system/user/project rc files (which are Perl). Tectonic: --untrusted.
