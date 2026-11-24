#!/usr/bin/env bash
# Correctness re-verification after review: every toolchain x fixture x bib backend, clean and incr,
# 3 runs each, with ALL checks on EVERY run (--deep-all) and the untrusted-build flags in bench.py.
# Also cancels thesis Biber builds while biber itself is running. Usage: ./verify_matrix.sh WORKDIR
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
W="$(cd "${1:?workdir}" && pwd)"
FX="$W/fx"; RES="$W/verify.jsonl"; TC="$W/tcache-warm"; WK="$W/work"
mkdir -p "$WK" "$TC"
python3 "$HERE/gen_fixtures.py" "$FX" > "$W/fixtures-summary.json"
b() { python3 "$HERE/bench.py" --fixtures "$FX" --work "$WK" --results "$RES" --tectonic-cache "$TC" --deep-all "$@"; }
for fx in small paper thesis; do b --toolchain tectonic --fixture $fx --main bibtex --mode clean --runs 1 --label warmup; done
for fx in small paper thesis; do
  mains=bibtex; [ $fx != small ] && mains="bibtex biber"
  for m in $mains; do
    for tc in tl-pdflatex tl-xelatex tl-lualatex tectonic; do
      [ $tc = tectonic ] && [ $m = biber ] && { b --toolchain tectonic --fixture $fx --main biber --mode clean --runs 1 --label known-gap || true; continue; }
      for mode in clean incr; do b --toolchain $tc --fixture $fx --main $m --mode $mode --runs 3; done
    done
  done
done
python3 "$HERE/cancel.py" --fixtures "$FX" --fixture thesis --main biber --toolchain tl-pdflatex --after 0 --until-proc biber --runs 5 >> "$W/cancel-biber.jsonl"
echo VERIFY DONE
