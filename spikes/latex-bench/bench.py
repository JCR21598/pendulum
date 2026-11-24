#!/usr/bin/env python3
"""Pendulum LaTeX compilation benchmark (spike, disposable harness).

Example:
  python3 gen_fixtures.py /tmp/fx
  python3 bench.py --fixtures /tmp/fx --work /tmp/work --results results.jsonl \
      --toolchain tl-pdflatex --fixture paper --main biber --mode clean --runs 20

Modes
  cold   fresh copy of the fixture, no aux files, *empty user caches*:
         Tectonic -> new empty TECTONIC_CACHE_DIR (bundle index, files and
         format are downloaded/generated); TeX Live -> new empty TEXMFVAR,
         TEXMFCACHE and XDG_CACHE_HOME (luaotfload/fontconfig caches). TeX Live
         packages are installed locally, so "package-cache-empty" has no TL analogue. The OS page cache
         is NOT purged (needs root), so TeX Live "cold" is a lower bound.
  clean  fresh copy of the fixture, no aux files, warm caches.
  incr   one warm build directory; each run changes EDITMARKER<n-1> to
         EDITMARKER<n> in the fixture's edit_file and rebuilds.

Each run appends one JSON object to --results with wall time, sampled
process-tree peak RSS, largest single-process RSS, and correctness checks.
"""
import argparse
import json
import os
import platform
import re
import resource
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import psutil

TOOLCHAINS = {
    # name: (argv builder, uses tectonic cache)
    "tl-pdflatex": lambda main: ["latexmk", "-pdf", "-synctex=1", "-interaction=nonstopmode",
                                 "-halt-on-error", "-file-line-error", "-outdir=build", main],
    "tl-xelatex": lambda main: ["latexmk", "-xelatex", "-synctex=1", "-interaction=nonstopmode",
                                "-halt-on-error", "-file-line-error", "-outdir=build", main],
    "tl-lualatex": lambda main: ["latexmk", "-lualatex", "-synctex=1", "-interaction=nonstopmode",
                                 "-halt-on-error", "-file-line-error", "-outdir=build", main],
    "tectonic": lambda main: ["tectonic", "-X", "compile", "--synctex", "--keep-logs",
                              "--keep-intermediates", "--outdir", "build", main],
    # Single engine pass with existing aux: what a "fast preview" loop would run.
    "tl-pdflatex-1pass": lambda main: ["pdflatex", "-synctex=1", "-interaction=nonstopmode",
                                       "-halt-on-error", "-file-line-error", "-output-directory=build", main],
}

BAD_LOG = [
    re.compile(r"There were undefined references"),
    re.compile(r"Citation [`'].*' .*undefined"),
    re.compile(r"Reference [`'].*' .*undefined"),
    re.compile(r"There were undefined citations"),
    re.compile(r"Empty bibliography"),
]


class TreeSampler(threading.Thread):
    """Samples summed RSS of a process and all descendants (overcounts shared pages)."""

    def __init__(self, pid, interval=0.01):
        super().__init__(daemon=True)
        self.pid, self.interval = pid, interval
        self.peak = 0
        self.peak_procs = 0
        self.stop = threading.Event()

    def run(self):
        try:
            root = psutil.Process(self.pid)
        except psutil.Error:
            return
        while not self.stop.is_set():
            total, n = 0, 0
            try:
                procs = [root] + root.children(recursive=True)
            except psutil.Error:
                break
            for p in procs:
                try:
                    total += p.memory_info().rss
                    n += 1
                except psutil.Error:
                    pass
            if total > self.peak:
                self.peak, self.peak_procs = total, n
            self.stop.wait(self.interval)


def run_cmd(argv, cwd, env, timeout):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    t0 = time.perf_counter()
    p = subprocess.Popen(argv, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                         start_new_session=True)
    s = TreeSampler(p.pid)
    s.start()
    try:
        out, _ = p.communicate(timeout=timeout)
        rc = p.returncode
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, 9)
        out, _ = p.communicate()
        rc = "timeout"
    wall = time.perf_counter() - t0
    s.stop.set()
    s.join()
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return {
        "rc": rc,
        "wall_s": round(wall, 4),
        "cpu_user_s": round(after.ru_utime - before.ru_utime, 3),
        "cpu_sys_s": round(after.ru_stime - before.ru_stime, 3),
        # macOS ru_maxrss is bytes; it is the max over all waited-for children so far.
        "max_single_rss_mb": round(after.ru_maxrss / 2**20, 1),
        "tree_peak_rss_mb": round(s.peak / 2**20, 1),
        "tree_peak_procs": s.peak_procs,
        "tail": out.decode("utf-8", "replace")[-3000:],
    }


def pdf_text(pdf):
    return subprocess.run(["pdftotext", "-layout", str(pdf), "-"], capture_output=True, text=True).stdout


def checks(work: Path, main: str, manifest: dict, marker: str, deep: bool):
    stem = Path(main).stem
    pdf = work / "build" / f"{stem}.pdf"
    res = {"pdf": pdf.exists()}
    if not pdf.exists():
        return res
    text = pdf_text(pdf)
    expected = [s.replace("EDITMARKER0", marker) for s in manifest["expect_text"]]
    missing = [s for s in expected if s not in text]
    res["missing_text"] = missing
    res["marker_ok"] = marker in text if manifest.get("edit_file") else None
    res["unresolved_qq"] = text.count("??")
    res["unresolved_cite"] = text.count("[?]") + len(re.findall(r"\bref\d{4}\b", text))
    log = work / "build" / f"{stem}.log"
    logtext = log.read_text(errors="replace") if log.exists() else ""
    res["log_found"] = log.exists()
    res["log_bad"] = sorted({p.pattern for p in BAD_LOG if p.search(logtext)})
    info = subprocess.run(["pdfinfo", str(pdf)], capture_output=True, text=True).stdout
    m = re.search(r"Pages:\s+(\d+)", info)
    res["pages"] = int(m.group(1)) if m else None
    res["pdf_kb"] = round(pdf.stat().st_size / 1024, 1)
    if deep:
        fonts = subprocess.run(["pdffonts", str(pdf)], capture_output=True, text=True).stdout.splitlines()[2:]
        rows = [l.split() for l in fonts if l.strip()]
        res["fonts"] = sorted({r[0].split("+")[-1] for r in rows})
        # pdffonts columns: name type... emb sub uni object ID; emb is 5th from the end
        res["fonts_not_embedded"] = [r[0] for r in rows if len(r) >= 5 and r[-5] != "yes"]
        probe = manifest.get("synctex_probe")
        if probe:
            sy = subprocess.run(["synctex", "view", "-i", f"{probe['line']}:1:{work / probe['file']}",
                                 "-o", str(pdf), "-d", str(work / "build")],
                                capture_output=True, text=True, cwd=work)
            pm = re.search(r"Page:(\d+)", sy.stdout)
            res["synctex_page"] = int(pm.group(1)) if pm else None
            if pm:
                # reverse search: page/position back to source file
                xm = re.search(r"x:([\d.]+)", sy.stdout)
                ym = re.search(r"y:([\d.]+)", sy.stdout)
                ed = subprocess.run(["synctex", "edit", "-o", f"{pm.group(1)}:{xm.group(1)}:{ym.group(1)}:{pdf}",
                                     "-d", str(work / "build")], capture_output=True, text=True, cwd=work)
                im = re.search(r"Input:(.*)", ed.stdout)
                lm = re.search(r"Line:(\d+)", ed.stdout)
                res["synctex_reverse"] = (Path(im.group(1).strip()).name if im else None, int(lm.group(1)) if lm else None)
    res["ok"] = bool(res["pdf"] and not missing and res["unresolved_qq"] == 0 and res["unresolved_cite"] == 0
                     and not res["log_bad"] and (res["marker_ok"] in (None, True)))
    return res


def env_info():
    def ver(cmd):
        try:
            return subprocess.run(cmd, capture_output=True, text=True).stdout.strip().splitlines()[0]
        except Exception as e:  # noqa: BLE001
            return f"n/a ({e})"

    return {
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "os": platform.platform(),
        "cpu": subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True).stdout.strip(),
        "ncpu": os.cpu_count(),
        "mem_gb": round(psutil.virtual_memory().total / 2**30, 1),
        "pdflatex": ver(["pdflatex", "--version"]),
        "xelatex": ver(["xelatex", "--version"]),
        "lualatex": ver(["lualatex", "--version"]),
        "latexmk": ver(["latexmk", "-v"]) or "",
        "latexmk_v": subprocess.run(["latexmk", "-v"], capture_output=True, text=True).stdout.strip(),
        "biber": ver(["biber", "--version"]),
        "bibtex": ver(["bibtex", "--version"]),
        "tectonic": ver(["tectonic", "--version"]),
        "python": sys.version.split()[0],
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--fixtures", required=True)
    ap.add_argument("--work", required=True)
    ap.add_argument("--results", required=True)
    ap.add_argument("--toolchain", required=True, choices=TOOLCHAINS)
    ap.add_argument("--fixture", required=True)
    ap.add_argument("--main", default="bibtex", choices=["bibtex", "biber"])
    ap.add_argument("--mode", required=True, choices=["cold", "clean", "incr"])
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--timeout", type=int, default=1800)
    ap.add_argument("--tectonic-cache", help="warm Tectonic cache dir for clean/incr")
    ap.add_argument("--label", default="")
    a = ap.parse_args()

    fx = Path(a.fixtures) / a.fixture
    manifest = json.loads((fx / "fixture.json").read_text())
    main_tex = f"main-{a.main}.tex"
    if main_tex not in manifest["mains"]:
        sys.exit(f"{a.fixture} has no {main_tex}")
    work_root = Path(a.work)
    work_root.mkdir(parents=True, exist_ok=True)
    argv = TOOLCHAINS[a.toolchain](main_tex)
    base_env = dict(os.environ)
    if a.tectonic_cache:
        base_env["TECTONIC_CACHE_DIR"] = a.tectonic_cache
    info = env_info()
    results = open(a.results, "a")

    def fresh_copy(tag):
        d = Path(tempfile.mkdtemp(prefix=f"{a.fixture}-{a.toolchain}-{tag}-", dir=work_root))
        shutil.copytree(fx, d, dirs_exist_ok=True)
        (d / "build").mkdir(exist_ok=True)
        return d

    incr_dir = None
    if a.mode == "incr":
        incr_dir = fresh_copy("incr")
        # the 1-pass variant needs a complete aux/bbl state first, so warm up with latexmk
        warm_argv = TOOLCHAINS["tl-pdflatex"](main_tex) if a.toolchain == "tl-pdflatex-1pass" else argv
        warm = run_cmd(warm_argv, incr_dir, base_env, a.timeout)
        if warm["rc"] != 0:
            print(warm["tail"])
            sys.exit("warm-up build failed")

    for i in range(1, a.runs + 1):
        env = dict(base_env)
        cold_dirs = []
        marker = "EDITMARKER0"
        if a.mode in ("cold", "clean"):
            work = fresh_copy(a.mode)
            if a.mode == "cold":
                if a.toolchain == "tectonic":
                    c = Path(tempfile.mkdtemp(prefix="tcache-", dir=work_root))
                    env["TECTONIC_CACHE_DIR"] = str(c)
                    cold_dirs.append(c)
                else:
                    c1 = Path(tempfile.mkdtemp(prefix="texmfvar-", dir=work_root))
                    c2 = Path(tempfile.mkdtemp(prefix="xdgcache-", dir=work_root))
                    env["TEXMFVAR"] = str(c1)
                    # luaotfload writes to the first writable TEXMFCACHE entry, which can be a
                    # user-writable TEXMFSYSVAR (e.g. Homebrew); point it at the empty dir too.
                    env["TEXMFCACHE"] = str(c1)
                    env["XDG_CACHE_HOME"] = str(c2)
                    cold_dirs += [c1, c2]
        else:
            work = incr_dir
            ef = work / manifest["edit_file"]
            src = ef.read_text()
            old = re.search(r"EDITMARKER\d+", src).group(0)
            marker = f"EDITMARKER{i}"
            ef.write_text(src.replace(old, marker))
            # make sure mtime moves forward even on coarse clocks
            os.utime(ef, None)
        r = run_cmd(argv, work, env, a.timeout)
        deep = i == 1 or a.mode == "cold"
        chk = checks(work, main_tex, manifest, marker, deep) if r["rc"] == 0 else {"ok": False}
        cache_mb = None
        if cold_dirs:
            cache_mb = round(sum(f.stat().st_size for d in cold_dirs for f in d.rglob("*") if f.is_file()) / 2**20, 1)
        rec = {
            "label": a.label, "toolchain": a.toolchain, "fixture": a.fixture, "main": a.main, "mode": a.mode,
            "run": i, "runs": a.runs, **{k: v for k, v in r.items() if k != "tail"},
            "checks": chk, "cold_cache_mb": cache_mb, "env": info if i == 1 else None,
            "tail": r["tail"] if (r["rc"] != 0 or not chk.get("ok")) else None,
        }
        results.write(json.dumps(rec) + "\n")
        results.flush()
        print(f"{a.toolchain:18} {a.fixture:7} {a.main:6} {a.mode:5} #{i:<2} rc={r['rc']} "
              f"wall={r['wall_s']:.3f}s tree_peak={r['tree_peak_rss_mb']}MB ok={chk.get('ok')} "
              f"pages={chk.get('pages')} cache={cache_mb}", flush=True)
        if a.mode != "incr":
            shutil.rmtree(work, ignore_errors=True)
        for d in cold_dirs:
            shutil.rmtree(d, ignore_errors=True)
    if incr_dir:
        shutil.rmtree(incr_dir, ignore_errors=True)


if __name__ == "__main__":
    main()
