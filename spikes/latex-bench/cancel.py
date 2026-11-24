#!/usr/bin/env python3
"""Cancellation probe: start a build in its own process group, SIGTERM the group
after --after seconds, and measure how long until every process in the tree is gone.

  python3 cancel.py --fixtures /tmp/fx --fixture thesis --main biber --toolchain tl-pdflatex --after 3
"""
import argparse, json, os, shutil, signal, subprocess, tempfile, time
from pathlib import Path
import psutil
from bench import TOOLCHAINS

ap = argparse.ArgumentParser()
ap.add_argument("--fixtures", required=True); ap.add_argument("--fixture", required=True)
ap.add_argument("--main", default="bibtex"); ap.add_argument("--toolchain", required=True)
ap.add_argument("--after", type=float, default=3.0); ap.add_argument("--runs", type=int, default=5)
ap.add_argument("--signal", default="TERM")
a = ap.parse_args()
for i in range(a.runs):
    d = Path(tempfile.mkdtemp(prefix="cancel-"))
    shutil.copytree(Path(a.fixtures) / a.fixture, d, dirs_exist_ok=True); (d / "build").mkdir(exist_ok=True)
    p = subprocess.Popen(TOOLCHAINS[a.toolchain](f"main-{a.main}.tex"), cwd=d, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
    time.sleep(a.after)
    tree = [psutil.Process(p.pid)] + psutil.Process(p.pid).children(recursive=True)
    names = [t.name() for t in tree]
    t0 = time.perf_counter()
    os.killpg(p.pid, getattr(signal, "SIG" + a.signal))
    gone, alive = psutil.wait_procs(tree, timeout=10)
    dt = time.perf_counter() - t0
    leftovers = [x.name() for x in alive]
    for x in alive: x.kill()
    print(json.dumps({"toolchain": a.toolchain, "fixture": a.fixture, "main": a.main, "signal": a.signal,
                      "tree_at_kill": names, "teardown_ms": round(dt * 1000, 1), "leftovers": leftovers}))
    shutil.rmtree(d, ignore_errors=True)
