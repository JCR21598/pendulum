# Spawn the same engine pass N times from Python; print per-run wall seconds.
import subprocess, sys, time
n, cwd, argv = int(sys.argv[1]), sys.argv[2], sys.argv[3:]
for _ in range(n):
    t = time.perf_counter(); subprocess.run(argv, cwd=cwd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    print(f"{time.perf_counter() - t:.4f}")
