#!/usr/bin/env python3
"""Summarize bench.py JSONL into a Markdown table.

  python3 summarize.py results.jsonl [--labels ""]   # default: unlabeled runs only

p95 uses nearest-rank and is printed only when n >= 20; otherwise "-" (sample too small).
"""
import argparse
import json
import math
import statistics
from collections import defaultdict


def nearest_rank(xs, p):
    s = sorted(xs)
    return s[max(0, math.ceil(p / 100 * len(s)) - 1)]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("results")
    ap.add_argument("--labels", nargs="*", default=[""], help="labels to include ('' = unlabeled)")
    a = ap.parse_args()
    groups = defaultdict(list)
    for line in open(a.results):
        r = json.loads(line)
        if r.get("label", "") not in a.labels:
            continue
        groups[(r["fixture"], r["main"], r["mode"], r["toolchain"], r.get("label", ""))].append(r)
    order = {"small": 0, "paper": 1, "thesis": 2}
    mode_order = {"cold": 0, "clean": 1, "incr": 2}
    print("| fixture | bib | mode | toolchain | label | n | ok | median s | p95 s | min s | max s | "
          "CPU s (med) | tree peak RSS MB (med/max) | max proc RSS MB | cold cache MB |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for k in sorted(groups, key=lambda k: (order.get(k[0], 9), k[1], mode_order[k[2]], k[3], k[4])):
        rs = groups[k]
        ok = [r for r in rs if r["rc"] == 0 and r["checks"].get("ok")]
        walls = [r["wall_s"] for r in rs if r["rc"] == 0]
        if not walls:
            print(f"| {k[0]} | {k[1]} | {k[2]} | {k[3]} | {k[4]} | {len(rs)} | 0 | fail | | | | | | | |")
            continue
        p95 = f"{nearest_rank(walls, 95):.3f}" if len(walls) >= 20 else "-"
        cpu = statistics.median(r["cpu_user_s"] + r["cpu_sys_s"] for r in rs if r["rc"] == 0)
        tp = [r["tree_peak_rss_mb"] for r in rs if r["rc"] == 0]
        mp = max(r["max_single_rss_mb"] for r in rs if r["rc"] == 0)
        cache = [r["cold_cache_mb"] for r in rs if r.get("cold_cache_mb") is not None]
        print(f"| {k[0]} | {k[1]} | {k[2]} | {k[3]} | {k[4]} | {len(rs)} | {len(ok)} | {statistics.median(walls):.3f} | "
              f"{p95} | {min(walls):.3f} | {max(walls):.3f} | {cpu:.2f} | {statistics.median(tp):.0f}/{max(tp):.0f} | "
              f"{mp:.0f} | {statistics.median(cache) if cache else ''} |")


if __name__ == "__main__":
    main()
