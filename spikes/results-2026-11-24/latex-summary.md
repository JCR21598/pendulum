# Matrix (TeX Live cold rows superseded by latex-cold-summary.md)
| fixture | bib | mode | toolchain | label | n | ok | median s | p95 s | min s | max s | CPU s (med) | tree peak RSS MB (med/max) | max proc RSS MB | cold cache MB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| small | bibtex | cold | tectonic |  | 5 | 5 | 119.133 | - | 118.394 | 123.143 | 3.28 | 310/314 | 314 | 46.4 |
| small | bibtex | cold | tl-lualatex |  | 5 | 5 | 4.003 | - | 3.898 | 4.081 | 3.94 | 205/207 | 190 | 0.0 |
| small | bibtex | cold | tl-pdflatex |  | 5 | 5 | 3.018 | - | 2.957 | 3.052 | 2.95 | 76/76 | 76 | 0.0 |
| small | bibtex | clean | tectonic |  | 20 | 20 | 1.603 | 1.656 | 1.536 | 1.662 | 1.60 | 241/241 | 241 |  |
| small | bibtex | clean | tl-lualatex |  | 20 | 20 | 4.042 | 4.123 | 3.953 | 4.125 | 4.01 | 205/209 | 191 |  |
| small | bibtex | clean | tl-pdflatex |  | 20 | 20 | 3.077 | 3.139 | 3.001 | 3.139 | 3.05 | 76/76 | 76 |  |
| small | bibtex | clean | tl-xelatex |  | 20 | 20 | 3.032 | 3.106 | 2.968 | 3.137 | 3.00 | 212/212 | 195 |  |
| small | bibtex | incr | tectonic |  | 20 | 20 | 1.573 | 1.676 | 1.532 | 1.935 | 1.57 | 241/241 | 241 |  |
| small | bibtex | incr | tl-lualatex |  | 20 | 20 | 1.344 | 1.414 | 1.264 | 1.425 | 1.33 | 204/206 | 188 |  |
| small | bibtex | incr | tl-pdflatex |  | 20 | 20 | 1.043 | 1.085 | 0.956 | 1.087 | 1.04 | 76/76 | 76 |  |
| small | bibtex | incr | tl-pdflatex-1pass |  | 20 | 20 | 0.806 | 0.826 | 0.703 | 0.828 | 0.80 | 58/58 | 76 |  |
| small | bibtex | incr | tl-xelatex |  | 20 | 20 | 1.170 | 1.200 | 1.123 | 1.216 | 1.16 | 212/212 | 195 |  |
| paper | biber | clean | tl-lualatex |  | 20 | 20 | 11.174 | 11.238 | 11.070 | 11.239 | 11.15 | 224/224 | 207 |  |
| paper | biber | clean | tl-pdflatex |  | 20 | 20 | 9.578 | 9.652 | 9.498 | 9.683 | 9.55 | 118/119 | 101 |  |
| paper | biber | clean | tl-xelatex |  | 20 | 20 | 10.238 | 10.300 | 10.181 | 10.328 | 10.21 | 218/218 | 200 |  |
| paper | biber | incr | tl-lualatex |  | 20 | 20 | 2.759 | 2.784 | 2.732 | 2.813 | 2.75 | 223/226 | 209 |  |
| paper | biber | incr | tl-pdflatex |  | 20 | 20 | 2.356 | 2.376 | 2.308 | 2.390 | 2.35 | 83/83 | 100 |  |
| paper | biber | incr | tl-xelatex |  | 20 | 20 | 2.733 | 2.768 | 2.700 | 2.780 | 2.72 | 218/218 | 200 |  |
| paper | bibtex | cold | tectonic |  | 5 | 5 | 120.943 | - | 120.319 | 124.566 | 4.95 | 292/320 | 321 | 46.6 |
| paper | bibtex | cold | tl-lualatex |  | 5 | 5 | 7.926 | - | 7.832 | 7.982 | 7.85 | 217/220 | 202 | 0.0 |
| paper | bibtex | cold | tl-pdflatex |  | 5 | 5 | 7.136 | - | 7.063 | 7.169 | 7.09 | 79/79 | 76 | 0.0 |
| paper | bibtex | clean | tectonic |  | 20 | 20 | 3.142 | 3.199 | 3.065 | 3.200 | 3.14 | 250/253 | 253 |  |
| paper | bibtex | clean | tl-lualatex |  | 20 | 20 | 7.993 | 8.082 | 7.891 | 8.108 | 7.95 | 216/217 | 199 |  |
| paper | bibtex | clean | tl-pdflatex |  | 20 | 20 | 7.157 | 7.205 | 7.124 | 7.210 | 7.12 | 79/79 | 76 |  |
| paper | bibtex | clean | tl-xelatex |  | 20 | 20 | 5.267 | 5.309 | 5.220 | 5.335 | 5.24 | 214/214 | 196 |  |
| paper | bibtex | incr | tectonic |  | 20 | 20 | 3.141 | 3.176 | 3.065 | 3.184 | 3.14 | 251/253 | 253 |  |
| paper | bibtex | incr | tl-lualatex |  | 20 | 20 | 1.987 | 2.048 | 1.950 | 2.054 | 1.98 | 215/219 | 201 |  |
| paper | bibtex | incr | tl-pdflatex |  | 20 | 20 | 1.778 | 1.868 | 1.743 | 1.892 | 1.77 | 78/78 | 76 |  |
| paper | bibtex | incr | tl-pdflatex-1pass |  | 20 | 20 | 1.530 | 1.596 | 1.458 | 1.602 | 1.53 | 61/61 | 76 |  |
| paper | bibtex | incr | tl-xelatex |  | 20 | 20 | 1.925 | 1.989 | 1.892 | 2.012 | 1.91 | 214/214 | 196 |  |
| thesis | biber | clean | tl-lualatex |  | 10 | 10 | 27.437 | - | 27.290 | 27.539 | 27.41 | 240/241 | 223 |  |
| thesis | biber | clean | tl-pdflatex |  | 10 | 10 | 25.321 | - | 25.256 | 25.415 | 25.30 | 123/123 | 105 |  |
| thesis | biber | clean | tl-xelatex |  | 10 | 10 | 25.710 | - | 25.629 | 25.890 | 25.68 | 222/222 | 204 |  |
| thesis | biber | incr | tl-lualatex |  | 10 | 10 | 6.939 | - | 6.885 | 6.999 | 6.93 | 238/239 | 221 |  |
| thesis | biber | incr | tl-pdflatex |  | 10 | 10 | 6.360 | - | 6.276 | 6.451 | 6.35 | 83/84 | 104 |  |
| thesis | biber | incr | tl-xelatex |  | 10 | 10 | 6.828 | - | 6.778 | 6.954 | 6.81 | 222/222 | 204 |  |
| thesis | bibtex | cold | tectonic |  | 5 | 5 | 130.220 | - | 127.085 | 132.784 | 11.50 | 323/330 | 330 | 46.6 |
| thesis | bibtex | cold | tl-lualatex |  | 5 | 5 | 17.779 | - | 17.672 | 17.815 | 17.74 | 233/238 | 220 | 0.0 |
| thesis | bibtex | cold | tl-pdflatex |  | 5 | 5 | 15.915 | - | 15.764 | 15.932 | 15.86 | 80/80 | 76 | 0.0 |
| thesis | bibtex | clean | tectonic |  | 10 | 10 | 9.734 | - | 9.651 | 9.806 | 9.73 | 268/286 | 287 |  |
| thesis | bibtex | clean | tl-lualatex |  | 10 | 10 | 17.888 | - | 17.776 | 17.932 | 17.84 | 233/238 | 219 |  |
| thesis | bibtex | clean | tl-pdflatex |  | 10 | 10 | 16.072 | - | 15.770 | 16.320 | 16.03 | 80/80 | 76 |  |
| thesis | bibtex | clean | tl-xelatex |  | 10 | 10 | 15.400 | - | 15.221 | 15.498 | 15.35 | 218/218 | 200 |  |
| thesis | bibtex | incr | tectonic |  | 10 | 10 | 9.738 | - | 9.642 | 9.814 | 9.73 | 286/287 | 287 |  |
| thesis | bibtex | incr | tl-lualatex |  | 10 | 10 | 4.500 | - | 4.438 | 4.535 | 4.49 | 231/234 | 217 |  |
| thesis | bibtex | incr | tl-pdflatex |  | 10 | 10 | 4.071 | - | 3.978 | 4.152 | 4.06 | 79/79 | 76 |  |
| thesis | bibtex | incr | tl-pdflatex-1pass |  | 10 | 10 | 3.731 | - | 3.622 | 3.819 | 3.73 | 61/61 | 76 |  |
| thesis | bibtex | incr | tl-xelatex |  | 10 | 10 | 4.249 | - | 4.172 | 4.337 | 4.24 | 217/217 | 199 |  |

| fixture | bib | mode | toolchain | label | n | ok | median s | p95 s | min s | max s | CPU s (med) | tree peak RSS MB (med/max) | max proc RSS MB | cold cache MB |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| paper | biber | clean | tectonic | known-gap | 1 | 0 | fail | | | | | | | |
| paper | biber | incr | tl-pdflatex | concurrent | 20 | 20 | 2.307 | 2.344 | 2.249 | 2.348 | 2.30 | 82/83 | 100 |  |
| paper | bibtex | incr | tectonic | concurrent | 20 | 20 | 3.075 | 3.134 | 3.027 | 3.162 | 3.07 | 250/253 | 253 |  |
| thesis | biber | clean | tectonic | known-gap | 1 | 0 | fail | | | | | | | |
| thesis | biber | clean | tl-pdflatex | background-load | 5 | 5 | 24.743 | - | 24.713 | 24.995 | 24.71 | 123/123 | 105 |  |
