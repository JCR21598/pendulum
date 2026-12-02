# Post-review verification (strengthened checks on every run, untrusted-build flags)
| fixture | bib | mode | toolchain | label | runs | passed | median s | p95 s | min s | max s | CPU s (med) | sampled tree peak RSS MiB (med/max) | largest proc RSS MiB | cold cache MiB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| small | bibtex | clean | tectonic |  | 3 | 3 | 1.581 | - | 1.536 | 1.619 | 1.58 | 241/241 | 241 |  |
| small | bibtex | clean | tl-lualatex |  | 3 | 3 | 4.001 | - | 3.970 | 4.027 | 3.97 | 204/205 | 187 |  |
| small | bibtex | clean | tl-pdflatex |  | 3 | 3 | 3.040 | - | 2.998 | 3.047 | 3.02 | 76/76 | 58 |  |
| small | bibtex | clean | tl-xelatex |  | 3 | 3 | 3.005 | - | 2.950 | 3.084 | 2.97 | 212/212 | 194 |  |
| small | bibtex | incr | tectonic |  | 3 | 3 | 1.575 | - | 1.553 | 1.590 | 1.57 | 241/241 | 241 |  |
| small | bibtex | incr | tl-lualatex |  | 3 | 3 | 1.302 | - | 1.294 | 1.380 | 1.29 | 205/205 | 187 |  |
| small | bibtex | incr | tl-pdflatex |  | 3 | 3 | 1.008 | - | 0.971 | 1.040 | 1.00 | 76/76 | 58 |  |
| small | bibtex | incr | tl-xelatex |  | 3 | 3 | 1.094 | - | 1.087 | 1.180 | 1.08 | 211/211 | 194 |  |
| paper | biber | clean | tl-lualatex |  | 3 | 3 | 11.163 | - | 10.991 | 11.171 | 11.14 | 224/224 | 206 |  |
| paper | biber | clean | tl-pdflatex |  | 3 | 3 | 9.441 | - | 9.404 | 9.467 | 9.42 | 119/119 | 101 |  |
| paper | biber | clean | tl-xelatex |  | 3 | 3 | 10.252 | - | 10.228 | 10.302 | 10.23 | 218/218 | 200 |  |
| paper | biber | incr | tl-lualatex |  | 3 | 3 | 2.760 | - | 2.742 | 2.767 | 2.75 | 220/223 | 205 |  |
| paper | biber | incr | tl-pdflatex |  | 3 | 3 | 2.331 | - | 2.323 | 2.346 | 2.33 | 83/83 | 65 |  |
| paper | biber | incr | tl-xelatex |  | 3 | 3 | 2.724 | - | 2.710 | 2.753 | 2.72 | 218/218 | 200 |  |
| paper | bibtex | clean | tectonic |  | 3 | 3 | 3.169 | - | 3.098 | 3.178 | 3.16 | 250/252 | 252 |  |
| paper | bibtex | clean | tl-lualatex |  | 3 | 3 | 7.915 | - | 7.893 | 7.931 | 7.86 | 216/217 | 199 |  |
| paper | bibtex | clean | tl-pdflatex |  | 3 | 3 | 7.128 | - | 7.093 | 7.170 | 7.09 | 79/79 | 61 |  |
| paper | bibtex | clean | tl-xelatex |  | 3 | 3 | 5.240 | - | 5.191 | 5.242 | 5.20 | 214/214 | 196 |  |
| paper | bibtex | incr | tectonic |  | 3 | 3 | 3.139 | - | 3.115 | 3.149 | 3.13 | 250/253 | 253 |  |
| paper | bibtex | incr | tl-lualatex |  | 3 | 3 | 1.968 | - | 1.966 | 2.021 | 1.96 | 216/216 | 198 |  |
| paper | bibtex | incr | tl-pdflatex |  | 3 | 3 | 1.790 | - | 1.769 | 1.865 | 1.78 | 78/78 | 61 |  |
| paper | bibtex | incr | tl-xelatex |  | 3 | 3 | 1.894 | - | 1.884 | 1.909 | 1.88 | 214/214 | 196 |  |
| thesis | biber | clean | tl-lualatex |  | 3 | 3 | 27.453 | - | 27.396 | 27.507 | 27.41 | 240/242 | 224 |  |
| thesis | biber | clean | tl-pdflatex |  | 3 | 3 | 25.253 | - | 25.097 | 25.259 | 25.21 | 123/123 | 105 |  |
| thesis | biber | clean | tl-xelatex |  | 3 | 3 | 25.739 | - | 25.646 | 25.751 | 25.71 | 222/222 | 204 |  |
| thesis | biber | incr | tl-lualatex |  | 3 | 3 | 6.933 | - | 6.929 | 7.025 | 6.92 | 239/239 | 221 |  |
| thesis | biber | incr | tl-pdflatex |  | 3 | 3 | 6.378 | - | 6.364 | 6.419 | 6.37 | 83/84 | 66 |  |
| thesis | biber | incr | tl-xelatex |  | 3 | 3 | 6.926 | - | 6.890 | 6.926 | 6.91 | 222/222 | 204 |  |
| thesis | bibtex | clean | tectonic |  | 3 | 3 | 9.758 | - | 9.673 | 9.760 | 9.74 | 286/286 | 286 |  |
| thesis | bibtex | clean | tl-lualatex |  | 3 | 3 | 17.863 | - | 17.797 | 17.864 | 17.81 | 234/234 | 216 |  |
| thesis | bibtex | clean | tl-pdflatex |  | 3 | 3 | 16.065 | - | 16.063 | 16.142 | 16.03 | 80/80 | 61 |  |
| thesis | bibtex | clean | tl-xelatex |  | 3 | 3 | 15.336 | - | 15.252 | 15.451 | 15.28 | 218/218 | 199 |  |
| thesis | bibtex | incr | tectonic |  | 3 | 3 | 9.726 | - | 9.702 | 9.734 | 9.72 | 286/286 | 286 |  |
| thesis | bibtex | incr | tl-lualatex |  | 3 | 3 | 4.455 | - | 4.435 | 4.466 | 4.44 | 232/238 | 220 |  |
| thesis | bibtex | incr | tl-pdflatex |  | 3 | 3 | 4.070 | - | 4.048 | 4.085 | 4.06 | 79/79 | 61 |  |
| thesis | bibtex | incr | tl-xelatex |  | 3 | 3 | 4.292 | - | 4.168 | 4.299 | 4.28 | 217/217 | 199 |  |


- paper/biber/clean/tectonic run 1: rc=1 wall=6.3911s checks={}
- thesis/biber/clean/tectonic run 1: rc=1 wall=4.1096s checks={}
