| Metric | Electron | Tauri |
|---|---|---|
| Launches completed / total | 5 / 5 | 5 / 5 |
| Hidden-window events | 5 | 0 |
| Display scale (dpr) | 1 | 1 |
| Launch to page ready, s (median) | 0.660 | 0.378 |
| Idle memory, MB footprint (median) | 168.8 | 138.6 |
| After editor+PDF workload, MB | 1139.0 | 1172.5 |
| After traces (30 rebuild reloads + 20 switches), MB | 704.3 | 920.4 |
| 5.3 MB / 32k-line file: first frame, ms | 7.0 | 17.0 |
| 5.3 MB file: jump to end, ms | 6.6 | 13.0 |
| One-char edit, main-thread ms (median of medians) | 1.3 | 1.0 |
| Edit to next frame, 5.3 MB file: median, ms | 6.9 | 14.0 |
| Edit to next frame, 5.3 MB file: p95, ms | 7.5 | 15.0 |
| Edit to next frame, 5.3 MB file: max, ms | 8.1 | 16.0 |
| 177-page PDF open, ms | 38.4 | 86.0 |
| PDF page render p95 (pages 2–21), ms | 18.3 | 20.0 |
| PDF reload + render page 65, ms | 55.7 | 114.0 |
| Edit→visible PDF, paper: samples | 100/100 correct, 100 used | 100/100 correct, 100 used |
| Edit→visible PDF, paper: total | 1914 / p95 2164 ms (n=100) | 1969 / p95 2031 ms (n=100) |
| …of which latexmk compile | 1850 / p95 2102 ms (n=100) | 1790 / p95 1864 ms (n=100) |
| …save + SyncTeX | 8 / p95 11 ms (n=100) | 7 / p95 8 ms (n=100) |
| …IPC overhead | 1 / p95 1 ms (n=100) | 1 / p95 2 ms (n=100) |
| …PDF bytes to page | 2 / p95 3 ms (n=100) | 2 / p95 2 ms (n=100) |
| …PDF load + render synced page | 46 / p95 52 ms (n=100) | 154 / p95 159 ms (n=100) |
| Edit→visible PDF, thesis: samples | 50/50 correct, 50 used | 50/50 correct, 50 used |
| Edit→visible PDF, thesis: total | 4251 / p95 4448 ms (n=50) | 4177 / p95 4253 ms (n=50) |
| …of which latexmk compile | 4151 / p95 4352 ms (n=50) | 4052 / p95 4121 ms (n=50) |
| …save + SyncTeX | 36 / p95 39 ms (n=50) | 35 / p95 39 ms (n=50) |
| …IPC overhead | 1 / p95 1 ms (n=50) | 1 / p95 2 ms (n=50) |
| …PDF bytes to page | 8 / p95 10 ms (n=50) | 5 / p95 6 ms (n=50) |
| …PDF load + render synced page | 51 / p95 56 ms (n=50) | 77 / p95 86 ms (n=50) |
| Project switch → paper (source + editor + PDF page 1) | 56 / p95 63 ms (n=50) | 97 / p95 98 ms (n=50) |
| Project switch → thesis | 62 / p95 69 ms (n=50) | 83 / p95 84 ms (n=50) |
