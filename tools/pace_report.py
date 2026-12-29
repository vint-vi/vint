"""Motion error of Smooth+ from a VINT_PACE_TRACE=1 bench capture (pace-<pid>.csv).

Motion error is the change in when a picture is shown minus the change in the
game's own time. 'returned' is the end of the DXGI call, not scanout: check
displayed times with PresentMon. The title's step is reported against both of
its readings because which one covers a frame is not established.
"""
import argparse
import csv
import statistics
from pathlib import Path

from captures import nearest_rank


def read(path):
    with open(path, newline="") as f:
        return [{k: float(v) for k, v in row.items()} for row in csv.DictReader(f)
                if None not in row.values()]


def spread(errors):
    ordered = sorted(map(abs, errors))
    return dict(count=len(ordered), median_ms=statistics.median(ordered),
                p95_ms=nearest_rank(ordered, .95), max_ms=ordered[-1],
                over_4ms_pct=100 * sum(e > 4 for e in ordered) / len(ordered))


def report(rows, lo=None, hi=None):
    rows = [r for r in rows if (lo is None or r["unix_us"] >= lo * 1e6)
            and (hi is None or r["unix_us"] <= hi * 1e6)]
    # Only consecutive frames of play: a skipped frame or a stall is no step.
    pairs = [(a, b) for a, b in zip(rows, rows[1:])
             if b["frame"] == a["frame"] + 1 and b["start_us"] - a["start_us"] < 250_000]
    if len(pairs) < 2:
        raise ValueError("no run of consecutive frames")
    change = lambda key, a, b: (b[key] - a[key]) / 1000
    out = dict(frames=len(rows), broken=len(rows) - 1 - len(pairs),
               fps=1000 / statistics.mean(change("start_us", *p) for p in pairs),
               hold_ms=statistics.mean((r["due_us"] - r["ready_us"]) / 1000 for r in rows),
               blocked_ms=statistics.mean(r["blocked_us"] / 1000 for r in rows))
    for name, key in ("unpaced", "ready_us"), ("planned", "due_us"), ("returned", "returned_us"):
        out[name] = spread([change(key, *p) - change("start_us", *p) for p in pairs])
    for key in "step_begin_s", "step_return_s":
        if any(b[key] for _, b in pairs):
            out[f"start_against_{key}"] = spread(
                [change("start_us", *p) - p[1][key] * 1000 for p in pairs])
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("csv", type=Path, nargs="+")
    ap.add_argument("--start", type=float, help="unix seconds")
    ap.add_argument("--end", type=float, help="unix seconds")
    args = ap.parse_args()
    for path in args.csv:
        print(path.name)
        for name, value in report(read(path), args.start, args.end).items():
            if isinstance(value, dict):
                value = "  ".join(f"{k} {v:.2f}" if isinstance(v, float) else f"{k} {v}"
                                  for k, v in value.items())
            elif isinstance(value, float):
                value = f"{value:.2f}"
            print(f"  {name}: {value}")


if __name__ == "__main__":
    main()
