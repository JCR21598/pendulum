#!/usr/bin/env bash
# Full sequential benchmark matrix used for the spike. Runs are sequential on purpose
# (no concurrent builds) except the explicit "concurrent" scenario at the end.
# Usage: ./run_matrix.sh WORKDIR   (needs latexmk/TeX Live, biber, tectonic, poppler, python3+psutil+PIL+matplotlib)
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
W="$(cd "${1:?workdir}" && pwd)"
FX="$W/fx"; RES="$W/results.jsonl"; TC="$W/tcache-warm"; WK="$W/work"
mkdir -p "$WK" "$TC"
python3 "$HERE/gen_fixtures.py" "$FX" > "$W/fixtures-summary.json"
b() { python3 "$HERE/bench.py" --fixtures "$FX" --work "$WK" --results "$RES" --tectonic-cache "$TC" "$@"; }
SM=${SMALL_RUNS:-20}; TH=${THESIS_RUNS:-10}; CO=${COLD_RUNS:-5}

# Warm the shared Tectonic cache for every fixture once (not recorded).
for fx in small paper thesis; do b --toolchain tectonic --fixture $fx --main bibtex --mode clean --runs 1 --label warmup; done

# Cold (empty user caches)
for fx in small paper thesis; do
  b --toolchain tectonic    --fixture $fx --main bibtex --mode cold --runs $CO
  b --toolchain tl-pdflatex --fixture $fx --main bibtex --mode cold --runs $CO
  b --toolchain tl-lualatex --fixture $fx --main bibtex --mode cold --runs $CO
done

# Package-cached clean + incremental
for fx in small paper thesis; do
  n=$SM; [ $fx = thesis ] && n=$TH
  for tc in tl-pdflatex tl-xelatex tl-lualatex tectonic; do
    for mode in clean incr; do b --toolchain $tc --fixture $fx --main bibtex --mode $mode --runs $n; done
  done
  if [ $fx != small ]; then
    for tc in tl-pdflatex tl-xelatex tl-lualatex; do
      for mode in clean incr; do b --toolchain $tc --fixture $fx --main biber --mode $mode --runs $n; done
    done
    b --toolchain tectonic --fixture $fx --main biber --mode clean --runs 1 --label known-gap
  fi
  b --toolchain tl-pdflatex-1pass --fixture $fx --main bibtex --mode incr --runs $n
done

# Concurrent scenario: paper incremental while thesis clean builds loop in the background.
( for i in $(seq 1 30); do b --toolchain tl-pdflatex --fixture thesis --main biber --mode clean --runs 1 --label background-load >/dev/null 2>&1 || true; done ) &
BG=$!
sleep 5
b --toolchain tl-pdflatex --fixture paper --main biber --mode incr --runs $SM --label concurrent
b --toolchain tectonic --fixture paper --main bibtex --mode incr --runs $SM --label concurrent
kill $BG 2>/dev/null || true; wait $BG 2>/dev/null || true
pkill -f "label background-load" 2>/dev/null || true

# Cancellation
for tc in tl-pdflatex tectonic; do
  python3 "$HERE/cancel.py" --fixtures "$FX" --fixture thesis --main bibtex --toolchain $tc --after 3 --runs 5 >> "$W/cancel.jsonl"
done
python3 "$HERE/cancel.py" --fixtures "$FX" --fixture thesis --main biber --toolchain tl-pdflatex --after 12 --runs 3 >> "$W/cancel.jsonl"
echo MATRIX DONE
