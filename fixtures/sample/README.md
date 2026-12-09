# Sample project

The workspace opens this project until project opening lands. It is the deterministic **paper**
fixture from the desktop-stack spike: 6 sections, 3 levels of `\input`, raster and PDF figures,
TikZ/pgfplots, and a BibTeX bibliography. It compiles to 31 pages.

- `project/`: the sources. `main.tex` is the spike's `main-bibtex.tex`, renamed; the biblatex
  variant and the spike's `fixture.json` are left out.
- `output/main.pdf`: the compiled PDF, committed so a clean checkout runs without TeX. It stands in
  for the build output folder, which the app will keep outside the project.

To regenerate, from the repository root (needs TeX Live with latexmk):

```sh
python3 docs/spikes/desktop-stack/latex-bench/gen_fixtures.py /tmp/pendulum-fx
# copy /tmp/pendulum-fx/paper into project/ (rename main-bibtex.tex to main.tex), then:
cd fixtures/sample/project
shell_escape=f latexmk -norc -pdf -interaction=nonstopmode -outdir=/tmp/pendulum-build main.tex
cp /tmp/pendulum-build/main.pdf ../output/main.pdf
```
