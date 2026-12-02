#!/usr/bin/env python3
"""Compute TeX Live install/download sizes from texlive.tlpdb (no installer execution).

  curl -sSLo texlive.tlpdb https://mirror.ctan.org/systems/texlive/tlnet/tlpkg/texlive.tlpdb
  python3 tlsize.py texlive.tlpdb --arch universal-darwin                # scheme table
  python3 tlsize.py texlive.tlpdb --arch universal-darwin --fls a.fls b.fls  # minimal set for recorded builds

Installed size = (runfiles + binfiles[arch]) blocks * 4096 (TeX Live BlockSize), docs/src excluded
unless --docs. Download size = sum of compressed containersize for the selected packages
(+ arch binary containers). Figures come from TeX Live's own metadata, not from an install.
"""
import argparse
import re
import sys
from collections import defaultdict

BLOCK = 4096


def parse(path):
    pkgs, cur, section = {}, None, None
    for line in open(path, encoding="utf-8", errors="replace"):
        line = line.rstrip("\n")
        if not line:
            cur, section = None, None
            continue
        if line.startswith("name "):
            cur = {"name": line[5:], "depend": [], "run": 0, "doc": 0, "src": 0, "bin": defaultdict(int),
                   "container": 0, "doccontainer": 0, "files": [], "category": ""}
            pkgs[cur["name"]] = cur
            continue
        if cur is None:
            continue
        if line.startswith(" "):
            if section == "run":
                cur["files"].append(line.strip().split(" ")[0])
            continue
        key, _, rest = line.partition(" ")
        section = None
        if key == "depend":
            cur["depend"].append(rest)
        elif key == "category":
            cur["category"] = rest
        elif key in ("runfiles", "docfiles", "srcfiles", "binfiles"):
            m = re.search(r"size=(\d+)", rest)
            size = int(m.group(1)) if m else 0
            if key == "runfiles":
                cur["run"], section = size, "run"
            elif key == "docfiles":
                cur["doc"] = size
            elif key == "srcfiles":
                cur["src"] = size
            else:
                a = re.search(r"arch=(\S+)", rest)
                cur["bin"][a.group(1) if a else "?"] += size
        elif key == "containersize":
            cur["container"] = int(rest)
        elif key == "doccontainersize":
            cur["doccontainer"] = int(rest)
    return pkgs


def archs(pkgs):
    return {a for p in pkgs.values() for a in p["bin"]}


def closure(pkgs, roots, arch):
    """Dependency closure for one target platform. Like TeX Live, explicit platform-specific
    dependencies (e.g. 'wintools.windows') are only followed for that platform."""
    known = archs(pkgs)
    seen, stack = set(), list(roots)
    while stack:
        n = stack.pop()
        n = n.replace(".ARCH", f".{arch}")
        suffix = n.rsplit(".", 1)[1] if "." in n else None
        if suffix in known and suffix != arch:
            continue
        if n in seen or n not in pkgs:
            continue
        seen.add(n)
        stack.extend(pkgs[n]["depend"])
    return seen


def sizes(pkgs, names, arch, docs):
    inst = dl = 0
    for n in names:
        p = pkgs[n]
        inst += p["run"] + p["bin"].get(arch, 0) + (p["doc"] if docs else 0)
        dl += p["container"] + (p["doccontainer"] if docs else 0)
    return inst * BLOCK, dl


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("tlpdb")
    ap.add_argument("--arch", default="universal-darwin")
    ap.add_argument("--docs", action="store_true")
    ap.add_argument("--fls", nargs="*")
    a = ap.parse_args()
    pkgs = parse(a.tlpdb)
    release = [d for d in pkgs["00texlive.config"]["depend"] if d.startswith("release/")]
    print(f"tlpdb packages={len(pkgs)} {release} arch={a.arch} docs={'yes' if a.docs else 'no'}")
    if not a.fls:
        for scheme in ["scheme-infraonly", "scheme-minimal", "scheme-basic", "scheme-small", "scheme-medium", "scheme-full"]:
            names = closure(pkgs, [scheme], a.arch)
            i, d = sizes(pkgs, names, a.arch, a.docs)
            print(f"{scheme:18} pkgs={len(names):5} installed={i/2**20:8.0f} MiB  download={d/2**20:8.0f} MiB")
        return
    # map texmf-dist relative file -> package
    owner = {}
    for n, p in pkgs.items():
        if n.startswith("00texlive."):  # installer pseudo-packages, not installed content
            continue
        for f in p["files"]:
            owner[f.replace("RELOC/", "texmf-dist/")] = n
    used, unknown = set(), set()
    for fls in a.fls:
        for line in open(fls, errors="replace"):
            if not line.startswith("INPUT "):
                continue
            path = line[6:].strip()
            m = re.search(r"(texmf-dist/.*)$", path)
            if not m:
                continue
            rel = m.group(1)
            if rel in owner:
                used.add(owner[rel])
            elif not rel.endswith((".fmt", ".map", ".cnf")):
                unknown.add(rel)
    base = closure(pkgs, ["scheme-infraonly"], a.arch)
    runtime = ["latexmk", "biber", "bibtex", "synctex", "pdftex", "xetex", "luatex", "latex-bin",
               "kpathsea", "texlive-scripts", "l3backend", "tlmgrbasics" if "tlmgrbasics" in pkgs else "texlive.infra"]
    engines = closure(pkgs, sorted(used) + runtime, a.arch)
    names = base | engines
    i, d = sizes(pkgs, names, a.arch, a.docs)
    print(f"fixture closure (scheme-infraonly + used packages + runtime tools incl. synctex): "
          f"pkgs={len(names)} installed={i/2**20:.0f} MiB download={d/2**20:.0f} MiB "
          f"(direct used={len(used)}, unmapped files={len(unknown)})")
    prof = closure(pkgs, ["scheme-basic"], a.arch) | names
    i2, d2 = sizes(pkgs, prof, a.arch, a.docs)
    print(f"proposed profile (scheme-basic + fixture closure): pkgs={len(prof)} "
          f"installed={i2/2**20:.0f} MiB download={d2/2**20:.0f} MiB")
    print("direct:", " ".join(sorted(used)))
    if unknown:
        print("unmapped sample:", sorted(unknown)[:10], file=sys.stderr)


if __name__ == "__main__":
    main()
