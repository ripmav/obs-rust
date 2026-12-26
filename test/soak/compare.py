#!/usr/bin/env python3
"""P2-26.3 soak comparison: two per-minute metrics CSVs (C run vs Rust run).

Takes the metrics CSV that test/soak/run-soak.sh's host wrote for a C-build
run and a Rust-swap-build run (same scene, same duration, same encoder
settings — the comparison measures the libobs swap) and evaluates the
P2-26.3 gates:

  G1  RSS growth < 1 %/h   — least-squares slope of rss_kb over the
      post-warmup window, as a percentage of the fitted RSS at the window
      start, per hour. The warmup skip (--warmup-min, default 5) drops the
      startup allocations so the slope measures the steady state.
  G2  dropped frames not worse — the Rust run's total out_dropped delta
      must be <= the C run's, plus --drop-tolerance (default 0: strict).

Both gates are evaluated on the RUST run; the C run's numbers are the
reference and are reported next to them. The report is print-to-stdout by
default and with --markdown a commit-ready P2-26.3 comparison report.

CSV schema (the host's header — see test/soak/soak-host.c):
  elapsed_s,unix_ts,cpu_pct,rss_kb,threads,vid_rendered,vid_lagged,
  out_total,out_dropped,venc_encoded,aud0_encoded..aud5_encoded
Required columns: elapsed_s, cpu_pct, rss_kb, vid_lagged, out_dropped
(cpu_pct carries -1 on the first row — no baseline yet — and is ignored
wherever negative). Extra columns are tolerated and ignored.

Usage:
  compare.py C.csv RUST.csv [--rss-gate 1.0] [--drop-tolerance 0]
                             [--warmup-min 5] [--markdown PATH]
  compare.py --self-test

Exit:
  0 = both gates pass, 1 = a gate failed, 2 = bad input (missing columns,
  < 2 samples, non-increasing elapsed_s, unreadable file).

Stdlib only.
"""
import argparse
import csv
import os
import sys
import tempfile

REQUIRED = ("elapsed_s", "cpu_pct", "rss_kb", "vid_lagged", "out_dropped")


class CompareError(Exception):
    pass


def fail(msg, code=2):
    print(f"compare FAIL: {msg}", file=sys.stderr)
    sys.exit(code)


def load_run(path):
    """One CSV -> list of row dicts, sorted by elapsed_s, schema-checked."""
    if not os.path.isfile(path):
        raise CompareError(f"{path}: no such file")
    with open(path, newline="", encoding="utf-8") as fh:
        reader = csv.DictReader(fh)
        if reader.fieldnames is None:
            raise CompareError(f"{path}: empty file (no header)")
        missing = [c for c in REQUIRED if c not in reader.fieldnames]
        if missing:
            raise CompareError(f"{path}: missing column(s): {', '.join(missing)}")
        rows = []
        for i, row in enumerate(reader):
            try:
                rows.append({
                    "elapsed_s": float(row["elapsed_s"]),
                    "cpu_pct": float(row["cpu_pct"]),
                    "rss_kb": float(row["rss_kb"]),
                    "vid_lagged": int(float(row["vid_lagged"])),
                    "out_dropped": int(float(row["out_dropped"])),
                })
            except (TypeError, ValueError) as e:
                raise CompareError(f"{path}: row {i + 1}: bad value ({e})") from e
    if len(rows) < 2:
        raise CompareError(f"{path}: {len(rows)} samples, need at least 2")
    for a, b in zip(rows, rows[1:]):
        if b["elapsed_s"] < a["elapsed_s"]:
            raise CompareError(f"{path}: elapsed_s decreases at row "
                               f"{a['elapsed_s']} -> {b['elapsed_s']} (unsorted?)")
    return rows


def analyze(rows, warmup_min):
    """Per-run numbers: RSS regression growth, totals, CPU stats."""
    t0_full = rows[0]["elapsed_s"]
    hours_full = (rows[-1]["elapsed_s"] - t0_full) / 3600.0

    warm = warmup_min * 60.0
    post = [r for r in rows if r["elapsed_s"] - t0_full >= warm]
    if len(post) < 2:
        post = rows  # short run: the warmup window ate everything
    t0 = post[0]["elapsed_s"]

    # least squares rss = a + b * t_h  (t_h in hours from t0)
    n = len(post)
    sx = sy = sxx = sxy = 0.0
    for r in post:
        x = (r["elapsed_s"] - t0) / 3600.0
        y = r["rss_kb"]
        sx += x
        sy += y
        sxx += x * x
        sxy += x * y
    denom = n * sxx - sx * sx
    if denom == 0:
        slope = 0.0
        base = post[0]["rss_kb"]
    else:
        slope = (n * sxy - sx * sy) / denom  # kB per hour
        base = (sy - slope * sx) / n          # fitted value at t0
    if base <= 0:
        base = post[0]["rss_kb"]
    growth_pct_per_hour = slope / base * 100.0 if base > 0 else 0.0

    rss_values = [r["rss_kb"] for r in rows]
    cpu_values = [r["cpu_pct"] for r in rows if r["cpu_pct"] >= 0]
    dropped_total = rows[-1]["out_dropped"] - rows[0]["out_dropped"]
    if dropped_total < 0:
        raise CompareError("out_dropped decreases over the run (counter reset?)")
    lagged_total = rows[-1]["vid_lagged"] - rows[0]["vid_lagged"]
    if lagged_total < 0:
        raise CompareError("vid_lagged decreases over the run (counter reset?)")

    return {
        "hours": hours_full,
        "samples": len(rows),
        "rss_first": rss_values[0],
        "rss_last": rss_values[-1],
        "rss_max": max(rss_values),
        "rss_growth_pct_per_hour": growth_pct_per_hour,
        "rss_slope_kb_per_hour": slope,
        "dropped_total": dropped_total,
        "dropped_per_hour": dropped_total / hours_full if hours_full > 0 else 0.0,
        "lagged_total": lagged_total,
        "cpu_mean": sum(cpu_values) / len(cpu_values) if cpu_values else float("nan"),
        "cpu_max": max(cpu_values) if cpu_values else float("nan"),
        "regression_hours": (post[-1]["elapsed_s"] - t0) / 3600.0,
    }


def fmt(x, spec=".2f"):
    if isinstance(x, float) and x != x:  # NaN
        return "-"
    return format(x, spec)


def build_report(c_path, r_path, c, r, args):
    """The report body as a list of lines (text) — --markdown reuses it."""
    g1_pass = r["rss_growth_pct_per_hour"] < args.rss_gate
    g2_pass = r["dropped_total"] <= c["dropped_total"] + args.drop_tolerance
    verdict = "PASS" if (g1_pass and g2_pass) else "FAIL"

    lines = []
    lines.append("P2-26 soak comparison — C build vs Rust-swap build")
    lines.append(f"  C run:    {c_path}  ({fmt(c['hours'])} h, {c['samples']} samples)")
    lines.append(f"  Rust run: {r_path}  ({fmt(r['hours'])} h, {r['samples']} samples)")
    lines.append(f"  RSS regression window: {fmt(r['regression_hours'])} h "
                 f"(warmup < {fmt(args.warmup_min, '.0f')} min skipped)")
    lines.append("")
    lines.append(f"{'':24}{'C':>14}{'Rust':>14}   gate")
    lines.append(f"{'RSS first/last (kB)':24}"
                 f"{fmt(c['rss_first'], '.0f')+'/'+fmt(c['rss_last'], '.0f'):>14}"
                 f"{fmt(r['rss_first'], '.0f')+'/'+fmt(r['rss_last'], '.0f'):>14}   -")
    lines.append(f"{'RSS growth (%/h)':24}"
                 f"{fmt(c['rss_growth_pct_per_hour']):>14}"
                 f"{fmt(r['rss_growth_pct_per_hour']):>14}"
                 f"   < {fmt(args.rss_gate)}  [{'pass' if g1_pass else 'FAIL'}]")
    lines.append(f"{'dropped frames (total)':24}"
                 f"{c['dropped_total']:>14}{r['dropped_total']:>14}"
                 f"   Rust <= C + {fmt(args.drop_tolerance, '.0f')}"
                 f"  [{'pass' if g2_pass else 'FAIL'}]")
    lines.append(f"{'dropped frames (/h)':24}"
                 f"{fmt(c['dropped_per_hour']):>14}{fmt(r['dropped_per_hour']):>14}   -")
    lines.append(f"{'lagged frames (total)':24}"
                 f"{c['lagged_total']:>14}{r['lagged_total']:>14}   -")
    lines.append(f"{'CPU mean/max (%)':24}"
                 f"{fmt(c['cpu_mean'],'.1f')+'/'+fmt(c['cpu_max'],'.1f'):>14}"
                 f"{fmt(r['cpu_mean'],'.1f')+'/'+fmt(r['cpu_max'],'.1f'):>14}   -")
    lines.append("")
    lines.append(f"verdict: {verdict}")
    if verdict == "FAIL":
        if not g1_pass:
            lines.append(f"  G1 failed: Rust RSS growth {fmt(r['rss_growth_pct_per_hour'])} %/h "
                         f">= gate {fmt(args.rss_gate)} %/h")
        if not g2_pass:
            lines.append(f"  G2 failed: Rust dropped {r['dropped_total']} > "
                         f"C dropped {c['dropped_total']} + tolerance {fmt(args.drop_tolerance, '.0f')}")
    return lines, verdict, g1_pass, g2_pass


def markdown_report(lines, verdict, c_path, r_path):
    out = ["# P2-26.3 soak comparison report", ""]
    out.append("Generated by `test/soak/compare.py` from the two per-minute metrics")
    out.append("CSVs of the 24 h headless record (P2-26.1/.2). Commit this file as")
    out.append("the P2-26.3 comparison report once both runs are done.")
    out.append("")
    out.append(f"- C run: `{c_path}`")
    out.append(f"- Rust run: `{r_path}`")
    out.append("")
    for line in lines:
        if line.strip() and not line.startswith("P2-26 soak comparison"):
            out.append(f"    {line}")
    out.append("")
    out.append(f"**Verdict: {verdict}**")
    out.append("")
    return "\n".join(out) + "\n"


# ---------------------------------------------------------------------------
# self-test: synthetic CSVs in a temp dir, deterministic, no fixtures on disk

def _write_csv(path, hours, rss_fn, dropped_at=None, drop_n=0, interval_s=60):
    """hours-long CSV at 1/min; rss_fn(t_h) -> kB; dropped_at: (t_h, n) jump."""
    n_rows = int(hours * 3600 / interval_s) + 1
    with open(path, "w", newline="", encoding="utf-8") as fh:
        w = csv.writer(fh)
        w.writerow(["elapsed_s", "unix_ts", "cpu_pct", "rss_kb", "threads",
                    "vid_rendered", "vid_lagged", "out_total", "out_dropped",
                    "venc_encoded"] + [f"aud{i}_encoded" for i in range(6)])
        dropped = 0
        for i in range(n_rows):
            t = i * interval_s
            t_h = t / 3600.0
            if dropped_at is not None and t_h >= dropped_at[0]:
                dropped = dropped_at[1]
            w.writerow([f"{t}.000", 1700000000 + t, "100.00", f"{rss_fn(t_h):.1f}", "24",
                        i * 60, 0, i * 50, dropped, i * 50] + [i * 5] * 6)


def self_test():
    checks = 0
    failures = []

    def check(cond, msg):
        nonlocal checks
        checks += 1
        if not cond:
            failures.append(msg)

    flat = lambda t_h: 400000.0
    leak = lambda t_h: 400000.0 * (1.0 + 0.02 * t_h)

    with tempfile.TemporaryDirectory() as tmp:
        c_csv = os.path.join(tmp, "c.csv")
        r_flat = os.path.join(tmp, "rust-flat.csv")
        r_leak = os.path.join(tmp, "rust-leak.csv")
        r_drop = os.path.join(tmp, "rust-drop.csv")
        bad_csv = os.path.join(tmp, "bad.csv")

        _write_csv(c_csv, 24, flat)
        _write_csv(r_flat, 24, flat)
        _write_csv(r_leak, 24, leak)
        _write_csv(r_drop, 24, flat, dropped_at=(1.0, 5))
        with open(bad_csv, "w", encoding="utf-8") as fh:
            fh.write("elapsed_s,rss_kb\n0,100\n60,101\n")

        def run(*extra):
            import subprocess
            cmd = [sys.executable, os.path.abspath(__file__)] + list(extra)
            return subprocess.run(cmd, capture_output=True, text=True)

        # 1. flat + flat, no drops -> PASS
        p = run(c_csv, r_flat)
        check(p.returncode == 0 and "verdict: PASS" in p.stdout,
              f"flat-vs-flat must PASS, got rc={p.returncode}: {p.stdout[-200:]}{p.stderr[-200:]}")

        # 2. Rust +2 %/h leak -> FAIL (G1), C side still reported
        p = run(c_csv, r_leak)
        check(p.returncode == 1 and "verdict: FAIL" in p.stdout and "G1 failed" in p.stdout,
              f"+2 %/h leak must FAIL G1, got rc={p.returncode}: {p.stdout[-200:]}")

        # 3. Rust 5 drops vs C 0 -> FAIL (G2)
        p = run(c_csv, r_drop)
        check(p.returncode == 1 and "verdict: FAIL" in p.stdout and "G2 failed" in p.stdout,
              f"5-vs-0 drops must FAIL G2, got rc={p.returncode}: {p.stdout[-200:]}")

        # 4. same drops but --drop-tolerance 10 -> G2 passes (RSS flat -> PASS)
        p = run(c_csv, r_drop, "--drop-tolerance", "10")
        check(p.returncode == 0 and "verdict: PASS" in p.stdout,
              f"tolerance 10 must let 5 drops pass, got rc={p.returncode}: {p.stdout[-200:]}")

        # 5. malformed CSV (missing columns) -> exit 2
        p = run(c_csv, bad_csv)
        check(p.returncode == 2 and "missing column" in p.stderr,
              f"missing columns must exit 2, got rc={p.returncode}: {p.stderr[-200:]}")

    if failures:
        for f in failures:
            print(f"self-test FAIL: {f}")
        return 1
    print(f"self-test: ok ({checks}/{checks})")
    return 0


def main():
    ap = argparse.ArgumentParser(description="P2-26.3 soak CSV comparison (C vs Rust)")
    ap.add_argument("c_csv", nargs="?", help="the C-build run's metrics CSV")
    ap.add_argument("rust_csv", nargs="?", help="the Rust-swap run's metrics CSV")
    ap.add_argument("--rss-gate", type=float, default=1.0,
                    help="RSS growth gate, %%/h (default 1.0 — P2-26.3)")
    ap.add_argument("--drop-tolerance", type=float, default=0.0,
                    help="extra drops the Rust run may have over C (default 0 — strict)")
    ap.add_argument("--warmup-min", type=float, default=5.0,
                    help="minutes skipped at the start of the RSS regression (default 5)")
    ap.add_argument("--markdown", metavar="PATH", help="also write a commit-ready report here")
    ap.add_argument("--self-test", action="store_true",
                    help="run the synthetic-CSV self-check and exit")
    args = ap.parse_args()

    if args.self_test:
        return self_test()
    if not args.c_csv or not args.rust_csv:
        ap.error("two CSVs required (or --self-test)")

    try:
        c = analyze(load_run(args.c_csv), args.warmup_min)
        r = analyze(load_run(args.rust_csv), args.warmup_min)
    except CompareError as e:
        fail(str(e))

    lines, verdict, _, _ = build_report(args.c_csv, args.rust_csv, c, r, args)
    print("\n".join(lines))

    if args.markdown:
        with open(args.markdown, "w", encoding="utf-8") as fh:
            fh.write(markdown_report(lines, verdict, args.c_csv, args.rust_csv))
        print(f"markdown report: {args.markdown}")

    return 0 if verdict == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())