"""Inspect FSR 2x bench captures separately from generation-off route scores."""
import argparse
from datetime import datetime
import hashlib
import json
import math
from pathlib import Path
import re
import statistics

from house_match import report
from play_profile import Stream
from route_report import house, intervals, presentation, read_csv


def timing(rows, lo, hi):
    """Use complete intervals inside the window and pair by renderer arrival."""
    swaps = Stream()
    delay = [[], []]
    previous = None
    proxy = None
    for seq, row in enumerate(rows):
        wall, end, start, gen, result = (int(row[k]) for k in
            ("unix_us", "return_us", "arrival_us", "generated", "result"))
        if not lo < wall <= hi:
            continue
        extra = int(row.get("proxy_generated", 0))
        if result or gen not in (0, 1) or extra not in (0, 1) or start > end or (extra and gen):
            raise ValueError("failed or invalid presentation")
        if proxy is None:
            proxy = bool(extra)
        if proxy != bool(extra):
            raise ValueError("expected uninterrupted FSR 2x dispatches")
        if previous and proxy:
            if start <= previous[1] or end <= previous[2]:
                raise ValueError("out-of-order proxy calls")
        elif previous:
            last_gen, last_start, last_end = previous
            if (last_gen == gen or end <= last_end or
                    (gen and start <= last_start) or (not gen and start != last_start)):
                raise ValueError("expected uninterrupted FSR 2x pairs")
        previous = gen, start, end
        swaps.push(end, seq, 0, 0, generated=bool(gen))
        delay[gen].append((end - start) / 1000)
    if len(swaps.times) < 2 or abs(sum(swaps.durations) - (hi - lo)) > 200_000:
        raise ValueError("incomplete swap coverage")

    def latency(values):
        ordered = sorted(values)
        return dict(count=len(values), median_ms=statistics.median(values),
                    p95_ms=ordered[math.ceil(.95 * len(values)) - 1],
                    p99_ms=ordered[math.ceil(.99 * len(values)) - 1], max_ms=ordered[-1])

    if proxy:
        # One API return covers both pictures. Only DXGI or a display
        # trace can tell how the two flips were spaced.
        return dict(swap=None, midpoint=None, proxy_calls=swaps.stats(0, swaps.times[-1]),
                    original=latency(delay[0]), generated=dict(count=len(delay[0])))
    return dict(swap=swaps.stats(0, swaps.times[-1]), midpoint=swaps.midpoint(0, swaps.times[-1]),
                original=latency(delay[0]), generated=latency(delay[1]))


def arrival_budget(rows, lo, hi, real_hz, reserve_ms):
    """Replay renderer entry times. Never turn a proxy return into two flip times.

    Anchor the window by original returns like timing(). Only compare consecutive
    originals inside it. Allow up to three seconds to establish the model's phase.
    """
    if not (math.isfinite(real_hz) and 0 < real_hz <= 1000
            and math.isfinite(reserve_ms) and 0 <= reserve_ms <= 1000 / real_hz):
        raise ValueError("expected a positive real rate and at most one interval of reserve")
    timing(rows, lo, hi)
    period = 1000 / real_hz
    previous = None
    due = None
    observed, model, holds = [], [], []
    for row in rows:
        wall = int(row["unix_us"])
        if not lo - 3_000_000 < wall <= hi or int(row["generated"]):
            continue
        if int(row["result"]):
            due = None
            continue
        arrival = int(row["arrival_us"]) / 1000
        if due is None:
            due = arrival + reserve_ms
        # Only delay an early entry. A late one goes immediately. Cap
        # every delay so the model cannot build an unbounded backlog.
        at = min(max(arrival, due), arrival + reserve_ms)
        due = at + period
        if wall <= lo:
            continue
        holds.append(at - arrival)
        if previous:
            observed.append(arrival - previous[0])
            model.append(at - previous[1])
        previous = arrival, at
    if not observed or min(observed) <= 0:
        raise ValueError("insufficient consecutive renderer arrivals")

    def summary(gaps):
        ordered = sorted(gaps)
        return dict(min_ms=ordered[0], max_ms=ordered[-1],
                    p95_ms=ordered[math.ceil(.95 * len(ordered)) - 1],
                    p99_ms=ordered[math.ceil(.99 * len(ordered)) - 1],
                    over_by_1ms=sum(g > period + 1 for g in ordered))

    return dict(real_hz=real_hz, reserve_ms=reserve_ms, intervals=len(observed),
                observed=summary(observed), model=summary(model), mean_hold_ms=statistics.mean(holds))


def window(folder, require_walk=False):
    """Prefer the verified route. Never label a timed camera sweep a walk."""
    walk = (folder / "walk.json").exists()
    if require_walk and not walk:
        raise ValueError("expected a completed walk")
    bounds = folder / "time.json"
    if not bounds.exists() and walk:
        return house(folder)
    meta = json.loads(bounds.read_text(encoding="utf-8-sig"))
    if any(meta.get(k) is False for k in ("focused", "focused_before", "focused_after")):
        raise ValueError("capture lost focus")
    lo, hi = (round(meta[key] * 1e6) for key in ("start", "end"))
    if hi <= lo:
        raise ValueError("invalid time window")
    if walk:
        start, end, route = house(folder)
        if not lo <= start < end <= hi:
            raise ValueError("capture does not cover the walk")
        return start, end, route
    return lo, hi, None


def replay(folder, real_hz, reserve_ms, require_walk=False):
    lo, hi, route = window(folder, require_walk)
    path, = folder.glob("fg-*.csv")
    return dict(name=folder.name, route=route, digest=hashlib.sha256(path.read_bytes()).hexdigest(),
                **arrival_budget(read_csv(path), lo, hi, real_hz, reserve_ms))


def input_timing(lines, lo, hi):
    """Host poll age at current pad reads, independent of button changes."""
    ages, waits = [], []
    missed = 0
    for line in lines:
        if "GameInput pad sample" not in line and "GameInput refresh" not in line:
            continue
        wall = round(datetime.fromisoformat(line.split()[0]).timestamp() * 1e6)
        if not lo < wall <= hi:
            continue
        if "GameInput pad sample" in line:
            age = re.search(r"\bage_us=(\d+)\b", line)
            if not age:
                raise ValueError("invalid pad age record")
            ages.append(int(age[1]) / 1000)
        else:
            wait = re.search(r"\bwait_us=(\d+)\b", line)
            ready = re.search(r"\bready=(true|false)\b", line)
            if not wait or not ready:
                raise ValueError("invalid refresh record")
            waits.append(int(wait[1]) / 1000)
            missed += ready[1] == "false"
    if not ages:
        raise ValueError("no pad reads in timed interval")

    def summary(values):
        return dict(count=len(values), mean_ms=statistics.mean(values),
                    median_ms=statistics.median(values),
                    p95_ms=sorted(values)[math.ceil(.95 * len(values)) - 1])

    return dict(pad_age=summary(ages), refresh=summary(waits) if waits else None, missed=missed)


def analyze(folder):
    lo, hi, route = window(folder)
    meta = json.loads((folder / "manifest.json").read_text())
    env = meta["env"]
    if (env.get("VINT_FRAME_GENERATION") != "2x" or env.get("VINT_FRAME_GENERATOR") != "fsr"
            or env.get("VINT_HOUSE_WALK") != "1"):
        raise ValueError("expected an FSR 2x indoor recording")
    frames, = folder.glob("frames-*.csv")
    if route is None:
        records = [(int(r["unix_us"]), int(r["interval_us"])) for r in read_csv(frames)]
        out = dict(name=folder.name, route=None, whole=presentation(lo, hi, records))
    else:
        out = report(folder)
    out.update(runner=meta["sha256"], scheduler=env.get("VINT_FG_SCHEDULER", "immediate"))
    perf, = (folder / "logs").glob("perf-*.csv")
    windows = [(a, b, row) for a, b, row in intervals(read_csv(perf)) if a < hi and b > lo]
    out["flagged_windows"] = sum(bool(float(r["dropped"]) or float(r["indirect"]))
                                 for _, _, r in windows)
    out["mean_draws"] = statistics.mean(float(r["draws"]) for a, b, r in windows if lo <= a and b <= hi)
    sources = [frames, perf]
    if route is None:
        sources.append(folder / "time.json")
    else:
        sources.extend([folder / "track.csv", folder / "walk.json"])
    if env.get("VINT_INPUT_TIMING") == "1":
        sources.append(folder / "err.log")
        with (folder / "err.log").open(encoding="utf-8", errors="replace") as log:
            out["input"] = input_timing(log, lo, hi)
        if env.get("VINT_INPUT_LATE") == "1" and not out["input"]["refresh"]:
            raise ValueError("missing late refresh measurements")
    if env.get("VINT_FG_TIMING") == "1":
        path, = folder.glob("fg-*.csv")
        sources.append(path)
        rows = read_csv(path)
        out["timing"] = timing(rows, lo, hi)
        if route is not None:
            turn = round(json.loads((folder / "walk.json").read_text())["turn"] * 1e6)
            out["outbound"] = timing(rows, lo, turn)
            out["return"] = timing(rows, turn, hi)
        if abs(out["whole"]["presents"] - out["timing"]["original"]["count"]) > 3:
            raise ValueError("title and FG populations disagree")
    out["digests"] = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sources}
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folders", nargs="+", type=Path)
    parser.add_argument("--replay-ms", type=float, help="model bounded entry delay instead of scoring")
    parser.add_argument("--real-hz", type=float, default=30, help="target real frames/s for replay")
    parser.add_argument("--require-walk", action="store_true", help="reject timed captures without a route")
    args = parser.parse_args()
    if args.require_walk and any(not (f / "walk.json").is_file() for f in args.folders):
        parser.error("expected completed walks")
    results = [analyze(f) if args.replay_ms is None else replay(f, args.real_hz, args.replay_ms, args.require_walk)
               for f in args.folders]
    print(json.dumps(results, indent=2, allow_nan=False))
