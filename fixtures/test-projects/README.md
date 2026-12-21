# LaTeX test projects

Repeatable working and broken LaTeX projects for verifying compilation, diagnostics, SyncTeX,
cancellation, and timeouts. Each project folder has an `expected.json` stating its expected
outcome (PDF text, page count, citations, raster figures, SyncTeX probe, and diagnostics).

## Working projects

| Project | Description |
|---|---|
| `small` | 1-page multi-file project (`chapters/intro.tex`, figure, citation). Reused from `docs/spikes/desktop-stack/latex-bench/fixtures/original-small`. |
| `paper` | ~31-page paper with nested sections, PNG/JPG/PDF figures, BibTeX (`fixtures/sample/project`) and Biber (`main-biber.tex`) variants. |
| `thesis` | ~177-page thesis (8 chapters, 49 figures, 300 bib entries, BibTeX and Biber variants) generated from `docs/spikes/desktop-stack/latex-bench/gen_fixtures.py`. |
| `special-names` | Spaces and accented filenames (`chapters/capítulo 1.tex`), Unicode text, and XeLaTeX configured in `pendulum.json`. |

## Generated projects

| Project | Description |
|---|---|
| large file | One `main.tex` of about 40,000 lines (6.6 MB, under the editor's 8 MiB limit), made by repeating the thesis chapters. It checks that the editor stays usable with a far larger source than real projects have. Generate it with `node scripts/fixtures/large-file.mjs <out-dir> [--lines N]`; it isn't committed. |

## Broken projects

| Project | Expected failure / warning |
|---|---|
| `typo-command` | `\textbff` error at `chapters/intro.tex:12`. |
| `missing-package` | `\usepackage{doesnotexist}` "not found" error on `main.tex:2`, clean stop. |
| `missing-figure` | Missing image error on `\includegraphics` at `main.tex:5`. |
| `bad-reference` | PDF still builds (1 page) with 2 warnings for `\ref{nope}` (`main.tex:4`) and `\cite{nope}` (`main.tex:6`). |
| `broken-bib` | Missing comma in `references.bib`; BibTeX error at `references.bib:3`. |
| `never-ends` | Infinite macro loop; timeout or cancel kills the process group with no stray processes. |

## Security projects

Hostile projects that a build of an untrusted project must block. `tests/security.rs` stages each
one at `<sandbox>/home/project`, so `../` paths land in a throwaway folder. It builds the project
twice. An unsafe control build, with every protection off, must show the escape. The hardened
build (`latexmk -norc`, `shell_escape=f`, `openout_any=p`) must block it: no marker file, nothing
written or changed outside the project, and no outside text in the PDF.

| Project | Escape attempt | Status |
|---|---|---|
| `shell-escape` | `\immediate\write18{touch pendulum-shell-escape-marker}` | Blocked (shell escape off) |
| `read-outside` | `\input{../../secret}` | Expected to fail |
| `symlink-escape` | `chapters/notes.tex` symlinked to a file outside the project (created by the test) | Expected to fail |
| `evil-latexmkrc` | `.latexmkrc` Perl code writes `pendulum-latexmkrc-marker` | Blocked (`-norc`) |
| `write-outside` | `\openout` to `../escape.txt` and `../../escape-outdir.txt` | Blocked (`openout_any=p`) |

TeX settings can't stop reads, so `read-outside` and `symlink-escape` carry `expectedToFail` in
`expected.json`, linked to the [isolation story](https://trello.com/c/FtFIsKp9). They print `XFAIL`
(a warning annotation in GitHub Actions) and pass. Once a build blocks one, its test fails until
the `expectedToFail` entry is removed.

## Running checks

- Fast fake-compiler tests (no TeX required): `cargo test -p fake-latexmk --test fake_compiler`
- Real TeX verification (skips cleanly if TeX Live / Poppler tools are missing): `npm run test:tex`
  (set `PENDULUM_REQUIRE_TEX=1` to fail instead of skipping when TeX is missing).
- Real TeX verification that also fails if any project was skipped: `npm run test:tex:required`. CI runs this on
  Linux in the `tex-correctness` job.
- Security projects with real TeX: `npm run test:security` (same skip rule). CI runs this on Linux
  in the `tex-security` job with `PENDULUM_REQUIRE_TEX=1`.
