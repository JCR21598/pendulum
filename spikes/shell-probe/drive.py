#!/usr/bin/env python3
"""Launch a packaged probe app N times; record time-to-ready, idle/post-work memory and page results.

  python3 drive.py --app out/PendulumProbeElectron-darwin-arm64/PendulumProbeElectron.app --runs 10 --out electron.jsonl
  python3 drive.py --app src-tauri/target/release/bundle/macos/PendulumProbeTauri.app --runs 10 --out tauri.jsonl

Memory: summed RSS and summed `footprint` (macOS phys_footprint) of the app's process tree PLUS any
com.apple.WebKit.* processes that appeared after launch (WKWebView runs out of process, not as a
child). Other apps starting WebKit processes concurrently would be misattributed; keep the machine quiet.
"""
import argparse, json, plistlib, re, subprocess, sys, threading, time
from pathlib import Path
import psutil

WEBKIT = re.compile(r"com\.apple\.WebKit")


def webkit_pids():
    out = set()
    for p in psutil.process_iter(["name", "cmdline"]):
        try:
            name = p.info["name"] or ""
            cmd = " ".join(p.info["cmdline"] or [])
            if WEBKIT.search(name) or WEBKIT.search(cmd):
                out.add(p.pid)
        except psutil.Error:
            pass
    return out


def tree(pid, extra):
    procs = []
    try:
        root = psutil.Process(pid)
        procs = [root] + root.children(recursive=True)
    except psutil.Error:
        pass
    for x in extra:
        try:
            procs.append(psutil.Process(x))
        except psutil.Error:
            pass
    return procs


def footprint_mb(pids):
    if not pids:
        return None
    r = subprocess.run(["footprint", *map(str, pids)], capture_output=True, text=True)
    total = 0.0
    for m in re.finditer(r"Footprint:\s+([\d.]+)\s+(KB|MB|GB)", r.stdout):
        v, u = float(m.group(1)), m.group(2)
        total += v / 1024 if u == "KB" else v * 1024 if u == "GB" else v
    return round(total, 1) if total else None


def sample(pid, base_webkit):
    extra = webkit_pids() - base_webkit
    procs = tree(pid, extra)
    rss = 0
    names = []
    for p in procs:
        try:
            rss += p.memory_info().rss
            names.append(p.name())
        except psutil.Error:
            pass
    return {"rss_mb": round(rss / 2**20, 1), "footprint_mb": footprint_mb([p.pid for p in procs]),
            "procs": len(procs), "names": sorted(set(names))}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--app", required=True)
    ap.add_argument("--runs", type=int, default=10)
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    app = Path(a.app)
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    exe = app / "Contents/MacOS" / info["CFBundleExecutable"]
    size = sum(f.stat().st_size for f in app.rglob("*") if f.is_file() and not f.is_symlink())
    with open(a.out, "a") as out:
        for i in range(1, a.runs + 1):
            stale = [q.pid for q in psutil.process_iter(["exe"]) if q.info["exe"] == str(exe.resolve())]
            if stale:
                sys.exit(f"stale instances of {app.name} running: {stale}; quit them first")
            base = webkit_pids()
            log = Path(a.out).with_suffix(f".run{i}.log")
            log.write_text("")
            t0 = time.perf_counter()
            # Launch through LaunchServices (like a double-click) so the window is frontmost;
            # WebKit pauses requestAnimationFrame for windows it considers hidden.
            opener = subprocess.Popen(["open", "-n", "-W", "--stdout", str(log), "--stderr", "/dev/null", str(app)])
            pid = None
            while pid is None and time.perf_counter() - t0 < 30:
                for q in psutil.process_iter(["exe"]):
                    if q.info["exe"] == str(exe.resolve()):
                        pid = q.pid
                        break
                time.sleep(0.01)
            p = type("P", (), {"pid": pid})()
            events, mem = {}, {}
            peak = {"rss_mb": 0}
            stop = threading.Event()

            def peaker():
                while not stop.is_set():
                    s = sample(p.pid, base)
                    s.pop("footprint_mb")
                    if s["rss_mb"] > peak["rss_mb"]:
                        peak.update(s)
                    stop.wait(0.05)

            th = threading.Thread(target=peaker, daemon=True)
            th.start()
            def lines():
                seen = 0
                while True:
                    data = log.read_text().splitlines()
                    for line in data[seen:]:
                        yield line
                    seen = len(data)
                    if opener.poll() is not None and seen == len(log.read_text().splitlines()):
                        return
                    if time.perf_counter() - t0 > 180:
                        return
                    time.sleep(0.005)

            for line in lines():
                if not line.startswith("PROBE "):
                    continue
                ev = json.loads(line[6:])
                events[ev["kind"]] = {"wall_s": round(time.perf_counter() - t0, 4), **ev}
                if ev["kind"] == "ready":
                    time.sleep(4)
                    mem["idle"] = sample(p.pid, base)
                elif ev["kind"] == "result":
                    time.sleep(1.5)
                    mem["after_work"] = sample(p.pid, base)
            try:
                opener.wait(timeout=30)
            except subprocess.TimeoutExpired:
                opener.kill()
            # never leave the app running into the next trial (opener kill alone does not stop it)
            if pid and psutil.pid_exists(pid):
                psutil.Process(pid).kill()
            stop.set()
            th.join()
            rec = {"app": app.name, "run": i, "pid": pid, "app_bytes": size,
                   "ready_s": events.get("ready", {}).get("wall_s"),
                   "ready_hidden": events.get("ready", {}).get("hidden"), "dpr": events.get("ready", {}).get("dpr"),
                   "completed": "result" in events,
                   "ua": events.get("ready", {}).get("ua"), "memory": mem, "peak_rss": peak,
                   "results": events.get("result", {}).get("results"), "error": events.get("error")}
            out.write(json.dumps(rec) + "\n")
            out.flush()
            print(f"{app.name} #{i} ready={rec['ready_s']}s idle={mem.get('idle', {}).get('footprint_mb')}MB "
                  f"after={mem.get('after_work', {}).get('footprint_mb')}MB peakRSS={peak['rss_mb']}MB "
                  f"err={bool(rec['error'])}", flush=True)
            time.sleep(2)


if __name__ == "__main__":
    main()
