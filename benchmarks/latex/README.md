# LaTeX compilation benchmarks

Measure compilation latency, process-tree memory, cancellation, and PDF correctness
for Pendulum's local LaTeX toolchains. Fixtures cover a small multi-file document,
a 31-page paper, and a 177-page thesis.

## Requirements

Use a macOS or Linux host with Python 3, `psutil`, `Pillow`, and `matplotlib`.
Install TeX Live with `latexmk`, the engines under test, `bibtex`, `biber`, and
`synctex`, plus Poppler's `pdftotext`, `pdfinfo`, `pdfimages`, and `pdffonts`.
The comparison scripts also require Tectonic. Windows needs separate process
and memory instrumentation.

## Running a benchmark

From this directory, create a local output directory and generate the fixtures.
The `runs/` directory is ignored by Git.

```sh
BENCH_RUN="$(pwd)/runs/local"
mkdir -p "$BENCH_RUN/work"
python3 gen_fixtures.py "$BENCH_RUN/fixtures"
python3 bench.py --fixtures "$BENCH_RUN/fixtures" --work "$BENCH_RUN/work" \
  --results "$BENCH_RUN/results.jsonl" --toolchain tl-pdflatex \
  --fixture paper --main bibtex --mode incr --runs 20 --deep-all
python3 summarize.py "$BENCH_RUN/results.jsonl"
```

Choose `cold`, `clean`, or `incr` to measure empty user caches, clean builds with
warm caches, or repeated text edits. The operating system's file cache is retained.
Each JSONL record includes tool versions, timing, memory samples, and correctness
checks. Summaries exclude failed runs and report p95 only with at least 20 passes.

The full comparison scripts accept an existing empty output directory.

```sh
mkdir -p runs/matrix runs/verification runs/small
./run_matrix.sh "$(pwd)/runs/matrix"
./verify_matrix.sh "$(pwd)/runs/verification"
./run_small.sh "$(pwd)/runs/small"
```

The matrix includes Tectonic/Biber compatibility probes that can fail with
incompatible bibliography versions. Inspect each record's `rc` and `checks.ok`
fields when assessing a run. Shell completion alone does not establish a pass.

## Correctness and measurement

With `--deep-all`, every run checks edited text, page count, resolved citations
and references, embedded raster figures and fonts, and forward/reverse SyncTeX
to the expected nested source file and line.

Memory sampling sums process-tree RSS every 10 ms. Shared pages can be counted
multiple times and shorter peaks can be missed. Failed sampling is recorded as
`null`. Compare measurements with matching hardware, tool versions, and caches.

`cancel.py` measures process-group teardown and remaining processes. For example,
cancel a thesis build once Biber starts.

```sh
python3 cancel.py --fixtures "$BENCH_RUN/fixtures" --fixture thesis --main biber \
  --toolchain tl-pdflatex --after 0 --until-proc biber
```

Builds disable project rc files and shell escape where supported. Run this harness
on its supplied fixtures. Compiling untrusted documents requires an OS sandbox
that enforces filesystem, network, and resource boundaries.
