#!/usr/bin/env python3
"""Build the probe page assets from gen_fixtures.py output (the thesis fixture).

  python3 make-assets.py FIXTURES_DIR ASSETS_DIR [--texbin /opt/homebrew/bin]

chapter.tex = the depth-4 chapter files concatenated; large.tex = every thesis .tex file repeated to
>= 5 MiB; thesis.pdf = the thesis built with pdfLaTeX + BibTeX (same latexmk flags as the benchmark).
"""
import argparse, os, shutil, subprocess, sys, tempfile
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("fixtures")
ap.add_argument("assets")
ap.add_argument("--texbin", default="/opt/homebrew/bin")
a = ap.parse_args()
fx = Path(a.fixtures).resolve() / "thesis"
out = Path(a.assets).resolve()
out.mkdir(parents=True, exist_ok=True)
(out / "chapter.tex").write_text("".join(p.read_text() for p in sorted((fx / "chapters/04-part/sub").glob("*.tex"))))
allt = "".join(p.read_text() for p in sorted(fx.rglob("*.tex")))
big = ""
while len(big) < 5 * 2**20:
    big += allt
(out / "large.tex").write_text(big)
with tempfile.TemporaryDirectory() as t:
    d = Path(t) / "thesis"
    shutil.copytree(fx, d)
    (d / "build").mkdir()
    env = {"PATH": f"{a.texbin}:/usr/bin:/bin", "HOME": os.environ["HOME"], "shell_escape": "f"}
    r = subprocess.run([f"{a.texbin}/latexmk", "-norc", "-pdf", "-synctex=1", "-interaction=nonstopmode",
                        "-halt-on-error", "-file-line-error", "-outdir=build", "main-bibtex.tex"],
                       cwd=d, env=env, capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit(r.stdout[-2000:])
    shutil.copy(d / "build/main-bibtex.pdf", out / "thesis.pdf")
for f in sorted(out.iterdir()):
    print(f.name, f.stat().st_size)
