#!/usr/bin/env python3
"""Generate deterministic LaTeX benchmark fixtures (small, paper, thesis).

Usage: python3 gen_fixtures.py OUT_DIR

Every fixture has a root main-bibtex.tex (natbib + BibTeX) and, for paper and
thesis, main-biber.tex (biblatex + Biber) sharing a preamble that works on
pdfTeX, XeTeX and LuaTeX. Content is produced from a fixed seed so reruns
produce byte-identical sources. fixture.json describes the expected output
checks used by bench.py.
"""
import json
import random
import shutil
import sys
from pathlib import Path

SEED = 20261124
WORDS = (
    "pendulum oscillation damping amplitude frequency phase energy torque inertia "
    "gravity length mass period resonance harmonic chaos attractor trajectory "
    "numerical integration stability analysis model parameter estimate error "
    "measurement uncertainty calibration sensor sample signal noise filter "
    "spectrum transform boundary condition equation solution method approach "
    "result discussion evidence hypothesis observation experiment apparatus "
    "the of and a to in is that for with as on by this we which are be from "
    "an it at not or have its these between under each than more most also"
).split()


def sentence(rng, n=None):
    n = n or rng.randint(9, 22)
    w = [rng.choice(WORDS) for _ in range(n)]
    w[0] = w[0].capitalize()
    return " ".join(w) + "."


def paragraph(rng, sentences=None):
    return " ".join(sentence(rng) for _ in range(sentences or rng.randint(4, 8)))


PREAMBLE = r"""% Shared engine-portable preamble
\usepackage{iftex}
\ifPDFTeX
  \usepackage[T1]{fontenc}
  \usepackage[utf8]{inputenc}
  \usepackage{lmodern}
\else
  \usepackage{fontspec}
\fi
\usepackage{amsmath,amssymb}
\usepackage{graphicx}
\usepackage{booktabs}
\usepackage{xcolor}
\usepackage{tikz}
\usepackage{pgfplots}
\pgfplotsset{compat=1.18}
\usepackage{siunitx}
\usepackage{microtype}
\usepackage[hidelinks]{hyperref}
\usepackage{cleveref}
\graphicspath{{figures/}}
"""


TITLES = {}  # key -> title of the most recently generated bibliography (manifest probes only)


def bib_entries(rng, n):
    out = []
    TITLES.clear()
    for i in range(n):
        key = f"ref{i:04d}"
        kind = ("article", "book", "inproceedings")[i % 3]
        authors = " and ".join(
            f"{rng.choice(['Ada','Alan','Grace','Emmy','Kurt','Sophie','Niels','Lise'])} "
            f"{rng.choice(['Lovelace','Turing','Hopper','Noether','Godel','Germain','Bohr','Meitner'])}{i}"
            for _ in range(rng.randint(1, 3))
        )
        title = sentence(rng, rng.randint(4, 9)).rstrip(".")
        TITLES[key] = title
        year = 1950 + (i * 7) % 75
        if kind == "article":
            extra = f"  journal = {{Journal of {rng.choice(WORDS).capitalize()} Studies}},\n  volume = {{{i % 40 + 1}}},\n  pages = {{{i}--{i + 12}}},\n"
        elif kind == "book":
            extra = f"  publisher = {{{rng.choice(WORDS).capitalize()} Press}},\n  address = {{Lisbon}},\n"
        else:
            extra = f"  booktitle = {{Proceedings of the {rng.choice(WORDS).capitalize()} Conference}},\n  pages = {{{i}--{i + 8}}},\n"
        out.append(f"@{kind}{{{key},\n  author = {{{authors}}},\n  title = {{{title}}},\n  year = {{{year}}},\n{extra}}}\n")
    return "\n".join(out)


def write(path: Path, text: str):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def make_png(path: Path, seed: int, w=900, h=600):
    from PIL import Image, ImageDraw

    rng = random.Random(seed)
    img = Image.new("RGB", (w, h), (255, 255, 255))
    d = ImageDraw.Draw(img)
    for _ in range(60):
        x0, y0 = rng.randint(0, w - 50), rng.randint(0, h - 50)
        d.rectangle([x0, y0, x0 + rng.randint(20, 200), y0 + rng.randint(20, 150)],
                    fill=(rng.randint(0, 255), rng.randint(0, 255), rng.randint(0, 255)))
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, optimize=False)


def make_jpg(path: Path, seed: int, w=1600, h=1067):
    from PIL import Image

    rng = random.Random(seed)
    img = Image.effect_noise((w, h), 64).convert("RGB")
    img = Image.blend(img, Image.new("RGB", (w, h), (rng.randint(0, 255), 120, 200)), 0.5)
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, quality=88)


def make_pdf_fig(path: Path, seed: int):
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    import numpy as np

    rng = np.random.default_rng(seed)
    t = np.linspace(0, 10, 400)
    fig, ax = plt.subplots(figsize=(5, 3))
    for k in range(3):
        ax.plot(t, np.exp(-0.1 * (k + 1) * t) * np.cos((k + 1) * t + rng.uniform(0, 3)))
    ax.set_xlabel("time (s)")
    ax.set_ylabel("angle (rad)")
    path.parent.mkdir(parents=True, exist_ok=True)
    fig.savefig(path, metadata={"CreationDate": None, "ModDate": None, "Producer": None, "Creator": None})
    plt.close(fig)


def mains(name, title, body_inputs, kind, biber):
    """Return (main-bibtex.tex, main-biber.tex|None)."""
    cls = "report" if kind == "thesis" else "article"
    front = ""
    if kind == "thesis":
        front = "\\tableofcontents\n\\listoffigures\n\\listoftables\n"
    tex_bibtex = (
        f"\\documentclass[11pt]{{{cls}}}\n\\input{{preamble}}\n\\usepackage[numbers]{{natbib}}\n"
        f"\\title{{{title}}}\n\\author{{Pendulum Benchmark}}\n\\date{{24 November 2026}}\n"
        f"\\begin{{document}}\n\\maketitle\n{front}{body_inputs}\n"
        f"\\bibliographystyle{{plainnat}}\n\\bibliography{{bib/refs}}\n\\end{{document}}\n"
    )
    tex_biber = None
    if biber:
        tex_biber = (
            f"\\documentclass[11pt]{{{cls}}}\n\\input{{preamble}}\n"
            f"\\usepackage[backend=biber,style=numeric,sorting=nyt]{{biblatex}}\n\\addbibresource{{bib/refs.bib}}\n"
            f"\\title{{{title}}}\n\\author{{Pendulum Benchmark}}\n\\date{{24 November 2026}}\n"
            f"\\begin{{document}}\n\\maketitle\n{front}{body_inputs}\n\\printbibliography\n\\end{{document}}\n"
        )
    return tex_bibtex, tex_biber


def gen_small(root: Path):
    """Reconstruction of the earlier one-page multi-file fixture."""
    write(root / "preamble.tex", PREAMBLE)
    write(root / "sections/intro.tex",
          "\\section{Introduction}\\label{sec:intro}\n"
          "Pendulum small fixture. EDITMARKER0 Caf\\'e na\\\"ive text.\n"
          "A damped pendulum was studied by \\citet{ref0000}; see \\cref{fig:plot}.\n")
    write(root / "sections/figure.tex",
          "\\begin{figure}[h]\\centering\n\\includegraphics[width=.5\\linewidth]{plot.png}\n"
          "\\caption{Small fixture figure.}\\label{fig:plot}\n\\end{figure}\n")
    make_png(root / "figures/plot.png", 1, 600, 400)
    write(root / "bib/refs.bib", bib_entries(random.Random(SEED), 3))
    bt, _ = mains("small", "Small fixture", "\\input{sections/intro}\n\\input{sections/figure}", "small", False)
    write(root / "main-bibtex.tex", bt)
    return {
        "name": "small",
        "mains": ["main-bibtex.tex"],
        "edit_file": "sections/intro.tex",
        "expect_text": ["Pendulum small fixture", "Figure 1", "Small fixture figure"],
        "expect_citations": 1,
        "bib_probe": [TITLES["ref0000"]],
        "raster_figures": 1,
        "synctex_probe": {"file": "sections/intro.tex", "line": 2},
        "pages": [1, 1],
    }


def gen_doc(root: Path, kind: str, chapters: int, sections: int, paras: int, figs_per_sec: float,
            nbib: int, cites_per_para: float, pgf_every: int, seed: int):
    rng = random.Random(seed)
    write(root / "preamble.tex", PREAMBLE)
    write(root / "bib/refs.bib", bib_entries(rng, nbib))
    titles = dict(TITLES)
    cited = []
    raster = 0
    inputs = []
    fig_count = tab_count = eq_count = 0
    edit_file = None
    sync_probe = None
    labels = []
    secmacro = "\\chapter" if kind == "thesis" else "\\section"
    submacro = "\\section" if kind == "thesis" else "\\subsection"
    for c in range(1, chapters + 1):
        cdir = f"chapters/{c:02d}-part" if kind == "thesis" else f"sections/{c:02d}"
        chap_lines = [f"{secmacro}{{{sentence(rng, 4).rstrip('.')}}}\\label{{chap:{c}}}\n"]
        for s in range(1, sections + 1):
            rel = f"{cdir}/sub/s{s:02d}.tex"
            lines = [f"{submacro}{{{sentence(rng, 3).rstrip('.')}}}\\label{{sec:{c}-{s}}}"]
            for p in range(paras):
                txt = paragraph(rng)
                if rng.random() < cites_per_para:
                    keys = ",".join(f"ref{rng.randrange(nbib):04d}" for _ in range(rng.randint(1, 3)))
                    cited.append(keys)
                    txt += f" See \\cite{{{keys}}}."
                if labels and rng.random() < 0.3:
                    txt += f" As shown in \\cref{{{rng.choice(labels)}}}."
                lines.append(txt)
                if p == 1:
                    eq_count += 1
                    lines.append(f"\\begin{{equation}}\\label{{eq:{eq_count}}}\n"
                                 f"\\ddot\\theta + {rng.randint(1,9)}\\gamma\\dot\\theta + \\frac{{g}}{{\\ell}}\\sin\\theta = "
                                 f"\\SI{{{rng.randint(1,99)}}}{{\\metre\\per\\second\\squared}}\n\\end{{equation}}")
                    labels.append(f"eq:{eq_count}")
            if rng.random() < figs_per_sec:
                fig_count += 1
                kind_fig = fig_count % 3
                if pgf_every and fig_count % pgf_every == 0:
                    body = ("\\begin{tikzpicture}\\begin{axis}[width=.7\\linewidth,height=5cm,xlabel={$t$},ylabel={$\\theta$}]\n"
                            f"\\addplot[domain=0:10,samples=150]{{exp(-0.{rng.randint(1,9)}*x)*cos(deg({rng.randint(1,5)}*x))}};\n"
                            "\\end{axis}\\end{tikzpicture}")
                else:
                    fname = f"ch{c:02d}/fig{fig_count:03d}." + ("png", "pdf", "jpg")[kind_fig]
                    fpath = root / "figures" / fname
                    (make_png, make_pdf_fig, make_jpg)[kind_fig](fpath, seed + fig_count)
                    raster += kind_fig != 1  # PNG and JPG become image XObjects; PDF figures are forms
                    body = f"\\includegraphics[width=.7\\linewidth]{{{fname}}}"
                lines.append(f"\\begin{{figure}}[htbp]\\centering\n{body}\n"
                             f"\\caption{{Figure caption number {fig_count}.}}\\label{{fig:{fig_count}}}\n\\end{{figure}}")
                labels.append(f"fig:{fig_count}")
            if s % 2 == 0:
                tab_count += 1
                rows = "\n".join(f"{rng.randint(1,99)} & \\num{{{rng.random():.4f}}} & {rng.choice(WORDS)} \\\\" for _ in range(6))
                lines.append(f"\\begin{{table}}[htbp]\\centering\\caption{{Table caption {tab_count}.}}\\label{{tab:{tab_count}}}\n"
                             f"\\begin{{tabular}}{{rrl}}\\toprule\nA & B & C\\\\\\midrule\n{rows}\n\\bottomrule\\end{{tabular}}\n\\end{{table}}")
                labels.append(f"tab:{tab_count}")
            labels.append(f"sec:{c}-{s}")
            if c == (chapters + 1) // 2 and s == 1:
                lines.insert(1, "EDITMARKER0 This sentence is edited by the incremental benchmark.")
                edit_file = rel
                sync_probe = {"file": rel, "line": 3}
            write(root / rel, "\n\n".join(lines) + "\n")
            chap_lines.append(f"\\input{{{rel[:-4]}}}")
        write(root / f"{cdir}/index.tex", "\n".join(chap_lines) + "\n")
        inputs.append(f"\\input{{{cdir}/index}}")
    if kind == "thesis":
        inputs.append("\\appendix")
        write(root / "chapters/appendix/a.tex", "\\chapter{Supplementary material}\\label{app:a}\n" + paragraph(rng, 12) + "\n")
        inputs.append("\\input{chapters/appendix/a}")
    title = "Representative paper fixture" if kind == "paper" else "Representative thesis fixture"
    bt, bb = mains(kind, title, "\n".join(inputs), kind, True)
    write(root / "main-bibtex.tex", bt)
    write(root / "main-biber.tex", bb)
    return {
        "name": kind,
        "mains": ["main-bibtex.tex", "main-biber.tex"],
        "edit_file": edit_file,
        "expect_text": [title, "EDITMARKER0", f"Figure caption number {fig_count}", f"Table caption {tab_count}"],
        # lower bound on bracketed numeric citations visible in the text (in-text + bibliography labels)
        "expect_citations": len(cited) // 2,
        "bib_probe": [titles[k.split(",")[0]] for k in cited[:8]],
        "raster_figures": raster,
        "pages": [29, 33] if kind == "paper" else [170, 185],
        "synctex_probe": sync_probe,
        "counts": {"figures": fig_count, "tables": tab_count, "equations": eq_count, "bib_entries": nbib},
    }


def main():
    out = Path(sys.argv[1]).resolve()
    if out.exists():
        shutil.rmtree(out)
    manifests = {}
    manifests["small"] = gen_small(out / "small")
    manifests["paper"] = gen_doc(out / "paper", "paper", chapters=6, sections=3, paras=4,
                                 figs_per_sec=0.5, nbib=60, cites_per_para=0.5, pgf_every=4, seed=SEED + 1)
    manifests["thesis"] = gen_doc(out / "thesis", "thesis", chapters=8, sections=8, paras=7,
                                  figs_per_sec=0.75, nbib=300, cites_per_para=0.5, pgf_every=5, seed=SEED + 2)
    for name, m in manifests.items():
        files = [p for p in (out / name).rglob("*") if p.is_file()]
        m["source_files"] = len(files)
        m["source_bytes"] = sum(p.stat().st_size for p in files)
        m["tex_files"] = len([p for p in files if p.suffix == ".tex"])
        m["max_depth"] = max(len(p.relative_to(out / name).parts) for p in files)
        write(out / name / "fixture.json", json.dumps(m, indent=2))
    print(json.dumps({k: {kk: v.get(kk) for kk in ("source_files", "source_bytes", "tex_files", "max_depth", "counts")}
                      for k, v in manifests.items()}, indent=2))


if __name__ == "__main__":
    main()
