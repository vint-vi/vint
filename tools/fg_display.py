"""Check an existing VINT gameplay capture without starting the game.

Supply walk.json and its route, or Unix start/end seconds in time.json.
pm.csv must cover one process and
swap chain with PresentMon v2 display metrics and CPUStartDateTime. Optional
blanks.csv records output waits in unix_us. err.log supplies DXGI counters.
"""
import argparse
from bisect import bisect_right
from collections import Counter
import csv
from datetime import datetime, timedelta, timezone
import json
import math
from pathlib import Path
import re
import statistics


from fg_report import timing, window


def proxy_overlap(fg, real_hz, start, end, samples, long):
    """Compare wall-clock overlap only. A return does not identify its own flips."""
    if not math.isfinite(real_hz) or not 0 < real_hz <= 1000:
        raise ValueError("invalid real rate")
    lo, hi = round(start * 1e6), round(end * 1e6)
    if not timing(fg, lo, hi).get("proxy_calls"):
        raise ValueError("expected proxy generation throughout")
    calls = [(int(r["unix_us"]), int(r["arrival_us"]), int(r["return_us"]))
             for r in fg if lo < int(r["unix_us"]) <= hi]
    offsets = [wall - ret for wall, _, ret in calls]
    if max(offsets) - min(offsets) > 2000 or any(b[0] <= a[0] for a, b in zip(calls, calls[1:])):
        raise ValueError("unstable proxy wall clock")
    starts = [t for t, _, _ in samples]
    budget = 1e6 / real_hz
    intervals = late = recovered = other_in_long = 0
    durations, margins = [], []
    for j in range(1, len(calls)):
        wall, arrival, ret = calls[j]
        t = wall / 1e6
        i = bisect_right(starts, t) - 1
        if i < 0 or t >= starts[i] + samples[i][1] / 1000:
            continue
        intervals += 1
        prev = calls[j - 1][1]
        if arrival - prev <= budget + 1000:
            other_in_long += i in long
            continue
        late += 1
        if i in long:
            durations.append((ret - arrival) / 1000)
            offset = (t - starts[i]) * 1000
            margins.append(min(offset, samples[i][1] - offset))
        if j + 1 < len(calls) and abs(calls[j + 1][1] - prev - 2*budget) <= 250:
            recovered += 1
    if not intervals:
        raise ValueError("no overlapping proxy calls")
    return dict(intervals=intervals, real_hz=real_hz, late=late, late_in_long=len(durations),
                other_in_long=other_in_long, late_then_recovered=recovered,
                max_late_in_long_return_ms=max(durations, default=None),
                min_late_in_long_margin_ms=min(margins, default=None))


def display(rows, start, end, floor, zone, blanks=None, *, proxy=None):
    """Select complete on-screen intervals. Never infer a flip from FrameType."""
    if not (math.isfinite(floor) and floor > 0 and math.isfinite(end - start) and end > start):
        raise ValueError("invalid refresh floor or time window")
    if blanks is not None:
        if (not blanks or blanks[0] > start or blanks[-1] < end
                or not all(math.isfinite(t) for t in blanks)
                or any(b <= a for a, b in zip(blanks, blanks[1:]))):
            raise ValueError("invalid or incomplete vertical blank capture")
    lo, hi = round(start * 1e6), round(end * 1e6)
    dropped = 0
    chain = None
    samples = []
    for row in rows:
        # PresentMon 2.6.1 can emit a single-digit local hour before 10 am.
        stamp = re.sub(r"^(\d{4}-\d\d-\d\d )(?=\d:)", r"\g<1>0", row["CPUStartDateTime"])
        timestamp = datetime.fromisoformat(stamp)
        if timestamp.tzinfo is None:
            timestamp = timestamp.replace(tzinfo=zone)
        cpu = timestamp.timestamp()
        identity = row["ProcessID"], row["SwapChainAddress"]
        if chain is None:
            chain = identity
        if chain != identity:
            raise ValueError("expected a single process and swap chain")
        if row["DisplayedTime"] == "NA":
            dropped += start <= cpu < end
            continue
        ms = float(row["DisplayedTime"])
        latency = float(row["DisplayLatency"])
        if not (math.isfinite(ms) and ms > 0 and math.isfinite(latency) and latency >= 0):
            raise ValueError("invalid display duration or latency")
        when = cpu + latency / 1000
        # CPUStartDateTime resolves to microseconds. Compare endpoints at
        # that precision so adding latency and duration retains exact ties.
        if lo <= round(when * 1e6) and round((when + ms / 1000) * 1e6) <= hi:
            if samples and abs(when - (samples[-1][0] + samples[-1][1] / 1000)) > .001:
                raise ValueError("discontinuous display times")
            samples.append((when, ms, row["PresentMode"]))
    if (len(samples) < 2 or samples[0][0] - start > .1
            or end - samples[-1][0] - samples[-1][1] / 1000 > .1):
        raise ValueError("incomplete display coverage")

    transitions = {i for i in range(1, len(samples)) if samples[i][2] != samples[i - 1][2]}
    adjacent = transitions | {i - 1 for i in transitions}
    long = {i for i, (_, ms, _) in enumerate(samples) if ms > 1000 / floor}
    inside = None
    if blanks is not None:
        # Allow 2 ms on both sides for clock disagreement and wait wake-up
        # jitter. This corroborates a gap, it cannot count exact repeats.
        inside = 0
        for i in long:
            when, ms, _ = samples[i]
            j = bisect_right(blanks, when + .002)
            inside += j < len(blanks) and blanks[j] < when + ms / 1000 - .002
    durations = sorted(ms for _, ms, _ in samples)
    n = len(samples)
    overlap = proxy_overlap(*proxy, start, end, samples, long) if proxy is not None else None
    return dict(displayed=n, dropped=dropped, proxy=overlap,
                modes=dict(Counter(mode for _, _, mode in samples)),
                median_ms=statistics.median(durations), p95_ms=durations[math.ceil(.95*n)-1],
                p99_ms=durations[math.ceil(.99*n)-1], max_ms=durations[-1],
                transitions=len(transitions), adjacent=len(adjacent), floor_hz=floor,
                long=len(long), long_adjacent=len(long & adjacent), long_with_interior_blank=inside)


def refresh(text, start, end):
    """Keep complete counter periods. A missing measurement stays unknown."""
    selected = []
    for line in re.sub(r"\x1b\[[0-9;]*m", "", text).splitlines():
        if "DXGI refresh counters elapsed_ms=" not in line:
            continue
        timestamp = datetime.fromisoformat(line.split()[0]).timestamp()
        fields = {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", line)}
        if start <= timestamp - fields["elapsed_ms"] / 1000 and timestamp <= end:
            selected.append(fields)
    if not selected:
        return None
    common = set.intersection(*(set(row) for row in selected))
    if not {"presents", "refreshes"} <= common:
        raise ValueError("incomplete DXGI counters")
    result = dict(windows=len(selected))
    for key in sorted(common):
        combine = max if key.endswith("_max_us") else sum
        result[key] = combine(row[key] for row in selected)
    differences = [row["refreshes"] - row["presents"] for row in selected]
    result.update(net_extra=sum(differences), extra_windows=sum(n > 0 for n in differences),
                  matched_windows=differences.count(0), max_extra=max(0, max(differences)))
    return result


def analyze(folder, floor, zone, require_walk=False, proxy_real_hz=None):
    lo, hi, route = window(folder, require_walk)
    start, end = lo / 1e6, hi / 1e6
    blanks = None
    if (folder / "blanks.csv").exists():
        with (folder / "blanks.csv").open(encoding="utf-8-sig", newline="") as file:
            blanks = [int(row["unix_us"]) / 1e6 for row in csv.DictReader(file)]
    with (folder / "pm.csv").open(encoding="utf-8-sig", newline="") as file:
        rows = list(csv.DictReader(file))
    proxy = None
    if proxy_real_hz is not None:
        if not rows or not rows[0]["ProcessID"].isdecimal():
            raise ValueError("missing process ID")
        fg = folder / f"fg-{rows[0]['ProcessID']}.csv"
        with fg.open(encoding="utf-8-sig", newline="") as file:
            proxy = list(csv.DictReader(file)), proxy_real_hz
    pm = display(rows, start, end, floor, zone, blanks, proxy=proxy)
    log = folder / "err.log"
    dxgi = refresh(log.read_text(encoding="utf-8-sig"), start, end) if log.exists() else None
    return dict(name=folder.name, seconds=end-start, route=route, display=pm, dxgi=dxgi)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folders", nargs="+", type=Path)
    parser.add_argument("--min-hz", type=float, required=True, help="lower bound to check in Hz")
    parser.add_argument("--utc-offset-minutes", type=int, help="PresentMon clock offset, default local")
    parser.add_argument("--require-walk", action="store_true", help="verify a complete moving circuit")
    parser.add_argument("--proxy-real-hz", type=float, help="join fg-<pid>.csv at the given real rate")
    args = parser.parse_args()
    tz = (None if args.utc_offset_minutes is None
          else timezone(timedelta(minutes=args.utc_offset_minutes)))
    results = [analyze(f, args.min_hz, tz, args.require_walk, args.proxy_real_hz) for f in args.folders]
    print(json.dumps(results, indent=2, allow_nan=False))
