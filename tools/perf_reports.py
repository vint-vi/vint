"""Summarise Vint text reports without launching the title. Python 3.10+."""
import argparse
import hashlib
import json
import re
import statistics
from pathlib import Path

from captures import plain

# The present distribution and CPU stages span a report. The FPS line is
# only the most recent one-second bucket. Keep the populations separate.
PARTS = (
    r"times between presents over (?P<frames>\d+) frames: shortest [\d.]+ ms, median (?P<p50>[\d.]+), "
    r"95th percentile (?P<p95>[\d.]+), 99th (?P<p99>[\d.]+), longest (?P<maximum>[\d.]+)",
    r"(?P<fps>[\d.]+) fps, (?P<frame>[\d.]+) ms/frame \((?P<prep>[\d.]+) ms preparing: "
    r"copies (?P<copy>[\d.]+) ms (?P<copy_mb>[\d.]+) MB; (?P<wait>[\d.]+) ms on the GPU; "
    r"(?P<back>[\d.]+) ms copying back [\d.]+ MB\), (?P<draws>\d+) draws/frame; "
    r"dropped per frame: (?P<drops>[\d.]+) without a host pipeline \((?P<making>\d+) being made\)",
    r"cpu profile ms/frame: .*?sub lock (?P<lock>[\d.]+) blocked/sweep (?P<blocked>[\d.]+) "
    r"ask (?P<ask>[\d.]+).*? tex (?P<tex>[\d.]+) small (?P<small>[\d.]+) card (?P<card>[\d.]+) "
    r"exec (?P<execute>[\d.]+).*? land (?P<land>[\d.]+) present (?P<present>[\d.]+).*?frame_wait (?P<pace>[\d.]+)",
    r"cpu profile2 ms/frame: .*?tex\(mips (?P<mips>[\d.]+) take (?P<take>[\d.]+) "
    r"drain (?P<drain>[\d.]+) slots (?P<slots>[\d.]+)\)",
    r"cpu profile3 /frame: .*?copy\(calls (?P<sends>[\d.]+)/one .*? MB (?P<upload_mib>[\d.]+) runs "
    r".*?mips\(ops (?P<ops>[\d.]+) new (?P<new>[\d.]+) bar (?P<bar>[\d.]+) "
    r"find (?P<find_ms>[\d.]+)ms rec (?P<record_ms>[\d.]+)ms exec (?P<exec_ms>[\d.]+)ms "
    r"post (?P<post_ms>[\d.]+)ms\)",
)
PATTERNS = [re.compile(p) for p in PARTS]


def parse(lines):
    reports, starts, partial = [], 0, {}
    expected = 0
    for line in plain(lines):
        if "vint_gpu::host" not in line:
            continue
        if "times between presents over " in line:
            starts += 1
            partial = {}
        for i, pattern in enumerate(PATTERNS):
            match = pattern.search(line)
            if not match:
                continue
            if i == 0:
                partial = {"time": line.split()[0]}
            elif not partial or i != expected:
                partial = {}
                break
            partial.update({k: float(v) for k, v in match.groupdict().items()})
            expected = i + 1
            if expected == len(PATTERNS):
                # Approximate only. Timers have different scopes and precision.
                parts = sum(partial[k] for k in ("mips", "take", "drain", "slots"))
                partial["tex_residual"] = round(partial["tex"] - parts, 3)
                reports.append(partial)
                partial = {}
            break
    return reports, starts - len(reports)


def summary(rows):
    if not rows:
        return {"reports": 0}
    medians = {k: round(statistics.median(r[k] for r in rows), 3)
               for k in rows[0] if k != "time"}
    return {
        "reports": len(rows),
        "median_of_report_values": medians,
        "end_bucket_wait_printed_zero": sum(r["wait"] == 0 for r in rows),
        "end_bucket_wait_max_ms": max(r["wait"] for r in rows),
        "end_bucket_pipelines_making_nonzero": sum(r["making"] > 0 for r in rows),
        "end_bucket_drops_nonzero": sum(r["drops"] > 0 for r in rows),
        "worst_report_p99": max(rows, key=lambda r: r["p99"]),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--min-draws", type=int, default=1000,
                        help="filter on the final bucket's draws per frame")
    parser.add_argument("--max-draws", type=int, help="inclusive upper bound")
    parser.add_argument("--tail-ms", type=float, default=33.33,
                        help="split on each report's p99 present interval")
    args = parser.parse_args()
    check = hashlib.sha256()

    def lines(log):
        for raw in log:
            check.update(raw)
            yield raw.decode("utf-8", errors="replace")

    with args.log.open("rb") as log:
        reports, incomplete = parse(lines(log))
    if not reports:
        parser.error("No complete Vint text reports. Check version, log level and encoding.")
    kept = [r for r in reports if r["draws"] >= args.min_draws
            and (args.max_draws is None or r["draws"] <= args.max_draws)]
    print(json.dumps({
        "sha256": check.hexdigest(),
        "complete": len(reports), "incomplete": incomplete,
        "min_draws": args.min_draws, "max_draws": args.max_draws, "tail_ms": args.tail_ms,
        "selected": summary(kept),
        "p99_below": summary([r for r in kept if r["p99"] < args.tail_ms]),
        "p99_at_or_above": summary([r for r in kept if r["p99"] >= args.tail_ms]),
    }, indent=2))


if __name__ == "__main__":
    main()
