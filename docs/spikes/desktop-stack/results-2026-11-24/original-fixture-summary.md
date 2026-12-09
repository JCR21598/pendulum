# Exact earlier fixture (fixtures/original-small), fresh rerun, all checks on every run
| fixture | bib | mode | toolchain | label | runs | passed | median s | p95 s | min s | max s | CPU s (med) | sampled tree peak RSS MiB (med/max) | largest proc RSS MiB | cold cache MiB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| original-small | bibtex | cold | tectonic |  | 5 | 5 | 68.471 | - | 66.999 | 69.793 | 1.55 | 300/300 | 300 | 40.9 |
| original-small | bibtex | cold | tl-lualatex |  | 5 | 5 | 11.657 | - | 10.760 | 13.531 | 11.25 | 285/285 | 268 | 2.3 |
| original-small | bibtex | cold | tl-pdflatex |  | 5 | 5 | 1.236 | - | 1.163 | 1.297 | 1.21 | 66/66 | 48 | 0.0 |
| original-small | bibtex | clean | tectonic |  | 20 | 20 | 0.236 | 0.248 | 0.202 | 0.251 | 0.23 | 228/228 | 228 |  |
| original-small | bibtex | clean | tl-lualatex |  | 20 | 20 | 1.790 | 1.829 | 1.745 | 1.859 | 1.76 | 172/174 | 156 |  |
| original-small | bibtex | clean | tl-pdflatex |  | 20 | 20 | 1.235 | 1.270 | 1.163 | 1.277 | 1.21 | 66/66 | 49 |  |
| original-small | bibtex | clean | tl-xelatex |  | 20 | 20 | 1.097 | 1.169 | 1.016 | 1.170 | 1.07 | 199/200 | 182 |  |
| original-small | bibtex | incr | tectonic |  | 20 | 20 | 0.227 | 0.241 | 0.201 | 0.247 | 0.22 | 228/228 | 228 |  |
| original-small | bibtex | incr | tl-lualatex |  | 20 | 20 | 0.609 | 0.638 | 0.525 | 0.638 | 0.60 | 171/173 | 156 |  |
| original-small | bibtex | incr | tl-pdflatex |  | 20 | 20 | 0.417 | 0.441 | 0.372 | 0.444 | 0.41 | 65/66 | 48 |  |
| original-small | bibtex | incr | tl-pdflatex-1pass |  | 20 | 20 | 0.249 | 0.258 | 0.212 | 0.261 | 0.25 | 48/49 | 49 |  |
| original-small | bibtex | incr | tl-xelatex |  | 20 | 20 | 0.522 | 0.538 | 0.448 | 0.540 | 0.51 | 199/200 | 182 |  |
