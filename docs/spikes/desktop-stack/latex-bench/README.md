# LaTeX compilation benchmark (spike)

Disposable harness for the desktop-stack spike (Trello `neymCTHk`). It is kept so the
benchmark can be rerun; it is not product code.

Requirements: TeX Live 2026 with `latexmk`, `biber` and `synctex`, Tectonic 0.17, poppler
(`pdftotext`, `pdfinfo`, `pdffonts`), and Python 3 with `psutil`, `Pillow` and `matplotlib`.

```sh
./run_matrix.sh /path/to/empty/workdir   # full sequential matrix (about 2 h on an M3 Pro)
./verify_matrix.sh /path/to/empty/workdir2  # every combination, 3 runs each, all checks on every run
./run_original.sh /path/to/empty/workdir3   # the exact earlier fixture (fixtures/original-small)
python3 summarize.py /path/to/workdir/results.jsonl
```

Builds run as for untrusted imported projects: `latexmk -norc` (project rc files are Perl and would
otherwise execute), `shell_escape=f` in the environment, and `tectonic --untrusted`. A run passes only
when all of these hold:
- the expected text, including the new edit marker, is present;
- the page count is in the expected range;
- no unresolved references or citations remain;
- numeric citations and a bibliography title are found;
- raster figures are embedded;
- all fonts are embedded;
- forward SyncTeX works, and reverse SyncTeX returns the probed nested file and line.

Memory is sampled every 10 ms: the summed RSS of the process tree (in MiB; this overcounts shared
pages and can miss shorter peaks). It is recorded as `null` if sampling failed.

- `gen_fixtures.py`: deterministic small, paper (31 pp) and thesis (177 pp) fixtures.
- `bench.py`: one toolchain, fixture and mode (`cold`, `clean`, `incr`) for N runs. It writes JSONL
  with wall time, CPU, sampled process-tree peak RSS, and output checks (text, citations,
  references, embedded fonts, forward and reverse SyncTeX).
- `cancel.py`: kills a build's process group mid-run, optionally only once a given phase is running
  (`--until-proc biber`), and measures teardown time and leftover processes.
- `tlsize.py`: TeX Live scheme sizes, and the minimal package set for recorded builds, computed from
  `texlive.tlpdb`.
