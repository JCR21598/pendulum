#!/usr/bin/env python3
"""Cancellation probe: start a build in its own process group, SIGTERM the group
after --after seconds, and measure how long until every process in the tree is gone.

  python3 cancel.py --fixtures /tmp/fx --fixture thesis --main biber --toolchain tl-pdflatex --after 0 --until-proc biber
"""
import argparse, json, os, shutil, signal, subprocess, tempfile, time
from pathlib import Path
import psutil
from bench import TOOLCHAINS

def is_phase(proc, name):
    """True if proc runs executable `name` (by process name or any argv element's basename)."""
    try:
        return proc.name() == name or any(os.path.basename(x) == name for x in proc.cmdline())
    except psutil.Error:
        return False


ap = argparse.ArgumentParser()
ap.add_argument("--fixtures", required=True); ap.add_argument("--fixture", required=True)
ap.add_argument("--main", default="bibtex"); ap.add_argument("--toolchain", required=True)
ap.add_argument("--after", type=float, default=3.0); ap.add_argument("--runs", type=int, default=5)
ap.add_argument("--signal", default="TERM")
ap.add_argument("--until-proc", help="cancel only once a process with this name is running (e.g. biber)")
a = ap.parse_args()
for i in range(a.runs):
    d = Path(tempfile.mkdtemp(prefix="cancel-"))
    shutil.copytree(Path(a.fixtures) / a.fixture, d, dirs_exist_ok=True); (d / "build").mkdir(exist_ok=True)
    p = subprocess.Popen(TOOLCHAINS[a.toolchain](f"main-{a.main}.tex"), cwd=d, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
    time.sleep(a.after)
    seen_phase = None
    if a.until_proc:
        deadline = time.time() + 300
        while time.time() < deadline and p.poll() is None:
            try:
                kids = psutil.Process(p.pid).children(recursive=True)
                # match name or command line (Homebrew biber is a Perl script, so its name is "perl")
                if any(is_phase(k, a.until_proc) for k in kids):
                    seen_phase = a.until_proc
                    break
            except psutil.Error:
                pass
            time.sleep(0.005)
    if p.poll() is not None:
        print(json.dumps({"toolchain": a.toolchain, "fixture": a.fixture, "main": a.main,
                          "error": f"build finished before phase {a.until_proc!r} was observed"}))
        shutil.rmtree(d, ignore_errors=True)
        continue
    tree = [psutil.Process(p.pid)] + psutil.Process(p.pid).children(recursive=True)
    names = [t.name() + (":biber" if is_phase(t, "biber") else "") for t in tree]
    t0 = time.perf_counter()
    os.killpg(p.pid, getattr(signal, "SIG" + a.signal))
    gone, alive = psutil.wait_procs(tree, timeout=10)
    dt = time.perf_counter() - t0
    leftovers = [x.name() for x in alive]
    for x in alive: x.kill()
    print(json.dumps({"toolchain": a.toolchain, "fixture": a.fixture, "main": a.main, "signal": a.signal,
                      "tree_at_kill": names, "phase": seen_phase, "teardown_ms": round(dt * 1000, 1), "leftovers": leftovers}))
    shutil.rmtree(d, ignore_errors=True)
