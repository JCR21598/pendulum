#!/usr/bin/env bash
# Run the small multi-file regression fixture, with all checks on every run.
# Usage: ./run_small.sh WORKDIR
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
W="$(cd "${1:?workdir}" && pwd)"
FX="$W/fx"; RES="$W/small.jsonl"; TC="$W/tcache-warm"; WK="$W/work"
mkdir -p "$FX" "$WK" "$TC"
rm -rf "$FX/small-regression" && cp -R "$HERE/fixtures/small-regression" "$FX/small-regression"
b() { python3 "$HERE/bench.py" --fixtures "$FX" --work "$WK" --results "$RES" --tectonic-cache "$TC" --deep-all --fixture small-regression --main bibtex "$@"; }
b --toolchain tectonic --mode clean --runs 1 --label warmup
for tc in tectonic tl-pdflatex tl-lualatex; do b --toolchain $tc --mode cold --runs 5; done
for tc in tl-pdflatex tl-xelatex tl-lualatex tectonic; do
  b --toolchain $tc --mode clean --runs 20
  b --toolchain $tc --mode incr --runs 20
done
b --toolchain tl-pdflatex-1pass --mode incr --runs 20
echo SMALL FIXTURE DONE
