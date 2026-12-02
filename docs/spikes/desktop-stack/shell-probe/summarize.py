#!/usr/bin/env python3
"""Summarize drive.py JSONL files (one per shell) into Markdown tables.

  python3 summarize.py electron.jsonl tauri.jsonl

Edit-to-PDF and project-switch samples are pooled across launches; only samples that passed the
correctness check AND kept the window visible throughout are used. p95 is nearest-rank, shown for n >= 20.
Editor/PDF workload numbers are the median across launches of each launch's own figure, and only
launches whose workload ran with the window visible are used.
"""
import json, math, statistics, sys


def nr(xs, p):
    s = sorted(xs)
    return s[max(0, math.ceil(p / 100 * len(s)) - 1)]


def fmt(xs, unit="ms"):
    if not xs:
        return "—"
    med = statistics.median(xs)
    p95 = f" / p95 {nr(xs, 95):.0f}" if len(xs) >= 20 else ""
    return f"{med:.0f}{p95} {unit} (n={len(xs)})"


def med(xs, nd=1):
    xs = [x for x in xs if x is not None]
    return f"{statistics.median(xs):.{nd}f}" if xs else "—"


def load(path):
    return [json.loads(l) for l in open(path) if l.strip()]


def main():
    shells = {p: load(p) for p in sys.argv[1:]}
    names = {p: (rs[0]["app"].replace("PendulumProbe", "").replace(".app", "") if rs else p) for p, rs in shells.items()}
    print("| Metric | " + " | ".join(names.values()) + " |")
    print("|---|" + "---|" * len(shells))

    def row(label, f):
        print(f"| {label} | " + " | ".join(f(rs) for rs in shells.values()) + " |")

    row("Launches completed / total", lambda rs: f"{sum(r['completed'] for r in rs)} / {len(rs)}")
    row("Hidden-window events", lambda rs: str(sum(sum(1 for v in r.get('visibility_changes', []) if v['hidden']) for r in rs)))
    row("Display scale (dpr)", lambda rs: ",".join(sorted({str(r.get('dpr')) for r in rs})))
    row("Launch to page ready, s (median)", lambda rs: med([r["ready_s"] for r in rs], 3))
    row("Idle memory, MB footprint (median)", lambda rs: med([r["memory"].get("idle", {}).get("footprint_mb") for r in rs]))
    row("After editor+PDF workload, MB", lambda rs: med([r["memory"].get("before_trace", {}).get("footprint_mb") for r in rs]))
    row("After traces (30 rebuild reloads + 20 switches), MB", lambda rs: med([r["memory"].get("after_work", {}).get("footprint_mb") for r in rs]))
    wl = lambda rs: [r["results"] for r in rs if r.get("results") and r["results"].get("workloadVisible")]
    row("5.3 MB / 32k-line file: first frame, ms", lambda rs: med([x["large"]["firstFrameMs"] for x in wl(rs)]))
    row("5.3 MB file: jump to end, ms", lambda rs: med([x["large"]["jumpEndMs"] for x in wl(rs)]))
    row("One-char edit, main-thread ms (median of medians)", lambda rs: med([x["large"]["typing"]["syncDispatch"]["median"] for x in wl(rs)]))
    def frame_stat(k):
        return lambda rs: med([x["large"]["typing"]["toNextFrame"][k] for x in wl(rs) if isinstance(x["large"]["typing"]["toNextFrame"], dict)])
    row("Edit to next frame, 5.3 MB file: median, ms", frame_stat("median"))
    row("Edit to next frame, 5.3 MB file: p95, ms", frame_stat("p95"))
    row("Edit to next frame, 5.3 MB file: max, ms", frame_stat("max"))
    row("177-page PDF open, ms", lambda rs: med([x["pdf"]["openMs"] for x in wl(rs)]))
    row("PDF page render p95 (pages 2–21), ms", lambda rs: med([x["pdf"]["pages2to21"]["p95"] for x in wl(rs)]))
    row("PDF reload + render page 65, ms", lambda rs: med([x["pdf"]["reloadAndRenderPage65Ms"] for x in wl(rs)]))

    def pooled(proj, key):
        def f(rs):
            xs = []
            for r in rs:
                e = (r.get("results") or {}).get("editToPdf", {}).get(proj)
                if e:
                    xs += [row[key] for row in e["rows"] if row["ok"] and row["visible"] and row[key] is not None]
            return fmt(xs)
        return f

    def counts(proj):
        def f(rs):
            tot = ok = vis = 0
            for r in rs:
                e = (r.get("results") or {}).get("editToPdf", {}).get(proj)
                if e:
                    tot += len(e["rows"]); ok += sum(x["ok"] for x in e["rows"])
                    vis += sum(x["ok"] and x["visible"] for x in e["rows"])
            return f"{ok}/{tot} correct, {vis} used"
        return f

    for proj in ("paper", "thesis"):
        row(f"Edit→visible PDF, {proj}: samples", counts(proj))
        row(f"Edit→visible PDF, {proj}: total", pooled(proj, "totalMs"))
        row(f"…of which latexmk compile", pooled(proj, "compileMs"))
        row(f"…save + SyncTeX", lambda rs, p=proj: fmt([x["saveMs"] + x["synctexMs"] for r in rs for x in ((r.get("results") or {}).get("editToPdf", {}).get(p, {}).get("rows", [])) if x["ok"] and x["visible"]]))
        row(f"…IPC overhead", pooled(proj, "ipcOverheadMs"))
        row(f"…PDF bytes to page", pooled(proj, "pdfTransferMs"))
        row(f"…PDF load + render synced page", pooled(proj, "loadRenderMs"))

    def switch(to):
        def f(rs):
            xs = [x["totalMs"] for r in rs for x in ((r.get("results") or {}).get("projectSwitch", {}).get("rows", []))
                  if x["to"] == to and x["visible"] and x["totalMs"] is not None]
            return fmt(xs)
        return f

    row("Project switch → paper (source + editor + PDF page 1)", switch("paper"))
    row("Project switch → thesis", switch("thesis"))


if __name__ == "__main__":
    main()
