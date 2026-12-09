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

## Earlier fixture vs earlier record (environment comparison)
- The earlier scratch dir held the original fixture (tiny-paper/, identical to paper/). It was built with TeX Live 2026 via TinyTeX: 122 packages, 234 MB installed, 67,211,812 B tinytex.tar.xz. Tectonic cache 42 MB.
- The texmf-dist ls-R index is 104,719 B in that TinyTeX and 4,643,447 B in Homebrew TL.
- One pdflatex pass on the original fixture with Homebrew binaries (8 runs each): full Homebrew tree 0.212-0.256 s; minimal tree (21 files copied from the .fls, ls-R 1,450 B) 0.182-0.213 s, about 40 ms (~16%) faster.
- Tectonic reproduces the earlier record (0.236 / 0.227 s vs 0.221 / 0.223 s). The rest of the TeX Live gap (1.235 s vs 0.381 s clean) is attributed to unseparated environment differences: TinyTeX build vs Homebrew build, latexmk 4.88 vs 4.87, and possibly a different machine. Exact-run timing equivalence is not established.

## Host-file read containment (after the T3 Code spike's reviewed findings)
Benign probes, Homebrew TeX Live 2026, pdflatex:
- Reads: `\input{<absolute path outside the project>}` and `\openin` of `../outside.txt` both read the file and put its
  sentinel text in the PDF with openin_any=a AND with openin_any=p. TeX Live 2026's texmf.cnf documents that
  "as of 2026, openin_any no longer has any effect" (kpse_in_name_ok always returns true). TeX settings cannot
  restrict host-file reads.
- Writes: the default openout_any=p blocked `\openout` to `../../escaped2.txt` ("I can't write on file"); with
  openout_any=a the file escaped the project. Keep openout_any=p and never relax it for untrusted projects.
- OS sandbox (macOS `sandbox-exec`, deprecated but functional on 26.6.2), with a profile that denies reads and writes under the parent
  dir except the project (reads) and build dir (writes): the absolute `\input` failed ("not found"). The
  original fixture built correctly under the same kind of profile in 1.224 s, versus 1.235 s unsandboxed.
  A production allow-list profile and the Windows (AppContainer / restricted token) and Linux
  (bubblewrap / Landlock) equivalents depend on a prototype.
