# LaTeX compilation benchmark (spike)

Disposable harness for the desktop-stack spike (Trello `neymCTHk`). It is kept so the
benchmark can be rerun; it is not product code.

Requirements: TeX Live 2026 with `latexmk`, `biber` and `synctex`, Tectonic 0.17, poppler
(`pdftotext`, `pdfinfo`, `pdffonts`), and Python 3 with `psutil`, `Pillow` and `matplotlib`.

```sh
./run_matrix.sh /path/to/empty/workdir   # full sequential matrix (about 2 h on an M3 Pro)
python3 summarize.py /path/to/workdir/results.jsonl
```

- `gen_fixtures.py`: deterministic small, paper (31 pp) and thesis (177 pp) fixtures.
- `bench.py`: one toolchain, fixture and mode (`cold`, `clean`, `incr`) for N runs. It writes JSONL
  with wall time, CPU, sampled process-tree peak RSS, and output checks (text, citations,
  references, embedded fonts, forward and reverse SyncTeX).
- `cancel.py`: kills a build's process group mid-run and measures teardown time and leftover processes.
- `tlsize.py`: TeX Live scheme sizes, and the minimal package set for recorded builds, computed from
  `texlive.tlpdb`.
