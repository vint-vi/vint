"""Read VINT's in-game JSONL profile. Python 3.10+, offline, no dependencies.
Print a Markdown report or --json. With no path use the newest capture
under logs/profiles in the current working directory.
"""
from __future__ import annotations

import argparse
from array import array
from bisect import bisect_left, bisect_right
from collections import Counter
from dataclasses import dataclass, field
import hashlib
import heapq
import json
import math
from pathlib import Path
import statistics
import sys

SECOND = 1_000_000
MIB = 1 << 20
SETTINGS = ("upscaler", "fsr", "sizes", "fg", "multiplier", "rr_requested", "dof",
            "vignette", "taa", "haze", "hud")
COSTS = {
    "present_us": "Title Present path", "pace_us": "Frame pacing",
    "pipeline_us": "Pipeline requests", "prepare_us": "Submission preparation",
    "wait_us": "Submission waits", "copy_us": "CPU copy", "back_us": "Copy-back",
    "texture_us": "Texture submission", "slots_us": "Texture slots",
    "heap_us": "Indexed buffer pass", "remap_wait_us": "Remap waits",
    "remap_us": "Remap work", "io_us": "Storage workers", "io_queue_us": "Storage queue",
    "idle_us": "Tracked queue idle", "idle_submit_us": "Idle during submission",
    "sync_us": "Synchronous settle", "value_us": "Value wait", "stale_us": "Stale data",
    "read_us": "Read settle", "step_us": "Internal step", "backlog_us": "Flight limit",
    "fence_us": "Blocking fence",
}
TOTALS = ("draws", "dispatches", "draw_drops", "submits", "completions", "errors",
          "warnings", "pipelines_new", "pipelines_cached", "shader_hits", "shader_misses",
          "io_requests", "io_errors", "io_bytes", "io_refused", "copy_bytes", "back_bytes")
IDLE = {"idle_us", "idle_submit_us"}


def distribution(values):
    """Nearest-rank percentiles. Lows use the mean time of the slowest ceil(n*p)."""
    ordered = sorted(values)
    n = len(ordered)
    if not n:
        return {"count": 0, "fps": None, "low_1": None, "low_01": None}

    def low(denom):
        k = (n + denom - 1) // denom
        return round(SECOND * k / sum(ordered[-k:]), 4) if n >= denom else None

    median = statistics.median(ordered)
    threshold = max(2 * median, median + 4000)
    elapsed = sum(ordered)
    return {
        "count": n, "seconds": elapsed / SECOND, "fps": round(n * SECOND / elapsed, 4),
        "low_1": low(100), "low_01": low(1000), "median_ms": median / 1000,
        "p95_ms": ordered[math.ceil(.95 * n) - 1] / 1000,
        "p99_ms": ordered[math.ceil(.99 * n) - 1] / 1000,
        "max_ms": ordered[-1] / 1000, "stutter_threshold_ms": threshold / 1000,
        "stutters": n - bisect_right(ordered, threshold),
        **{f"over_{ms}ms": n - bisect_left(ordered, ms * 1000) for ms in (50, 100, 250, 500)},
    }


@dataclass
class Stream:
    # Only retain compact interval data for long recordings. Compute detailed
    # costs in a second pass once the slowest 1% and marker range are known.
    times: array = field(default_factory=lambda: array("Q"))
    durations: array = field(default_factory=lambda: array("Q"))
    previous: tuple | None = None
    excluded: Counter = field(default_factory=Counter)
    crossed: int = 0

    def push(self, t, seq, flags, mask, reset=False, failed=False):
        was = self.previous
        self.previous = t, seq, flags, failed
        crossed, self.crossed = self.crossed, 0
        if was is None:
            return
        start, last, previous_flags, previous_failed = was
        if t < start:
            raise ValueError("out-of-order timestamps within a stream")
        if reset or seq != last + 1 or previous_failed or failed or t == start:
            self.excluded["discontinuous"] += 1
        elif (previous_flags | flags | crossed) & mask:
            self.excluded["menu_or_background"] += 1
        else:
            self.times.append(t)
            self.durations.append(t - start)

    def region(self, left, right):
        # Both ends of a scored interval must be inside the requested slice.
        lo = bisect_left(self.times, left)
        hi = bisect_right(self.times, right)
        if lo < hi and self.times[lo] - self.durations[lo] < left:
            lo += 1
        return lo, hi

    def stats(self, left, right):
        lo, hi = self.region(left, right)
        return distribution(self.durations[lo:hi])


def read_capture(path, mask):
    frames, swaps = Stream(), Stream()
    marks, samples, stalls, pipelines, warnings = [], [], [], [], []
    digest = hashlib.sha256()
    header = end = None
    lost = gap_errors = generated = 0
    partial = False
    last_us = 0
    counts = Counter()
    with path.open("rb") as f:
        for line, raw in enumerate(f, 1):
            digest.update(raw)
            if not raw.endswith(b"\n"):
                partial = True
                break
            try:
                row = json.loads(raw)
                kind = row["type"]
                if line == 1:
                    if kind != "profile" or row.get("version") != 1:
                        raise ValueError("expected VINT profile version 1")
                    fields = row["fields"]
                    if (not isinstance(fields, list) or len(fields) != len(set(fields))
                            or not {"present", "first", "flags"}.issubset(fields)):
                        raise ValueError("invalid frame schema")
                    pi, fi, bi = (fields.index(k) for k in ("present", "flags", "first"))
                    header = row
                    continue
                if end is not None:
                    raise ValueError("data after end of capture")
                t = row["t_us"]
                if type(t) is not int or t < 0:
                    raise ValueError("invalid elapsed time")
                last_us = max(last_us, t)
                counts[kind] += 1
                lost = max(lost, row.get("lost", 0))
                if kind == "frame":
                    v = row["v"]
                    if len(v) != len(fields) or not all(type(x) is int and x >= 0 for x in v):
                        raise ValueError("frame does not match header")
                    frames.push(t, v[pi], v[fi], mask, reset=v[bi])
                elif kind == "swap":
                    failed = row["result"] != 0
                    gap_errors += failed
                    generated += bool(row["generated"]) and not failed
                    swaps.push(t, row["seq"], row["flags"], mask, failed=failed)
                elif kind == "mark":
                    marks.append(row)
                elif kind == "pipeline":
                    pipelines.append(row)
                elif kind == "gpu_watchdog":
                    warnings.append(t)
                elif kind in ("menu", "sample", "stall"):
                    flags = 1 if kind == "menu" else row.get("flags", 0)
                    # Include transitions observed during a long interval,
                    # even when focus returned before its closing present.
                    frames.crossed |= flags
                    swaps.crossed |= flags
                    if kind == "sample":
                        samples.append(row)
                    elif kind == "stall":
                        stalls.append(row)
                elif kind == "end":
                    if any(row[k + "s"] != counts[k] for k in ("frame", "swap", "mark")):
                        raise ValueError("footer count mismatch")
                    end = row
                else:
                    raise ValueError(f"unexpected record type {kind!r}")
            except (TypeError, ValueError, OverflowError, KeyError, IndexError) as exc:
                raise ValueError(f"line {line}: {exc}") from exc
    if not header:
        raise ValueError("missing complete VINT profile header")
    metadata = dict(sha256=digest.hexdigest(), header=header, lost=lost,
                    partial_line=partial, duration_s=last_us / SECOND,
                    status=end["reason"] if end and not partial else "incomplete",
                    swap_errors=gap_errors, generated_swaps=generated,
                    excluded={"title": dict(frames.excluded), "swap": dict(swaps.excluded)},
                    records=dict(counts), gpu_warnings=warnings)
    return metadata, frames, swaps, marks, samples, stalls, pipelines


def stall_episodes(rows):
    """A gap that never ended is still evidence. Don't invent an ending frame."""
    groups = []
    for row in rows:
        start = row["t_us"] - row["gap_us"]
        if not groups or abs(groups[-1]["start_us"] - start) > 2:
            groups.append(dict(start_us=start, gap_ms=0, wait_ms={}, flags=0,
                               submitted=row["submitted"], finished=row["finished"]))
        g = groups[-1]
        g["gap_ms"] = max(g["gap_ms"], row["gap_us"] / 1000)
        g["flags"] |= row["flags"]
        g["last"] = {k: v for k, v in row.items() if k != "waits"}
        for name, ms in row["waits"]:
            g["wait_ms"][name] = max(g["wait_ms"].get(name, 0), ms)
    return sorted(groups, key=lambda g: -g["gap_ms"])


def sample_stats(samples):
    settings = []
    last = None
    stats = {}
    for s in samples:
        current = {k: s.get(k) for k in SETTINGS}
        if current != last:
            settings.append(dict(t_us=s["t_us"], **current))
            last = current
    for key in ("process_pct", "submit_pct", "top_pct", "shared", "resident", "commit", "free"):
        values = [s[key] for s in samples if s.get(key) is not None]
        if values:
            if key.endswith("_pct"):
                stats["peak_" + key] = max(values)
            elif key == "free":
                stats["min_free_mib"] = min(values) / MIB
            else:
                stats[f"peak_{key}_mib"] = max(values) / MIB
    # A budget is the last existing DXGI reading, not a new query. Omit
    # stale readings when the title progressed more than 120 origin tokens.
    room = [(s["vram_budget"] - s["vram_used"]) / MIB for s in samples
            if s.get("vram_budget") and 0 <= s["token"] - s["vram_token"] <= 120]
    if room:
        stats["min_headroom_mib"] = min(room)
    return stats, settings


def details(path, fields, frames, lo, hi, top, digest):
    if lo >= hi:
        return [], {}, {}
    n = hi - lo
    k = (n + 99) // 100
    slow = heapq.nlargest(max(k, top), range(lo, hi), key=frames.durations.__getitem__)
    tail = {frames.times[i] for i in slow[:k]}
    worst = {frames.times[i]: frames.durations[i] for i in slow[:top]}
    rows = []
    costs = [(idx, label) for idx, label in enumerate(fields) if label in COSTS or label in TOTALS]
    clock = fields.index("clocked") if "clocked" in fields else None
    aggregates = [Counter(), Counter()]
    check = hashlib.sha256()
    i = lo
    with path.open("rb") as f:
        for raw in f:
            check.update(raw)
            if i >= hi or not raw.endswith(b"\n"):
                continue
            row = json.loads(raw)
            if row["type"] != "frame" or row["t_us"] != frames.times[i]:
                continue
            t = row["t_us"]
            v = row["v"]
            sums = aggregates[int(t in tail)]
            sums["count"] += 1
            sums["clocked"] += int(clock is not None and bool(v[clock]))
            for idx, key in costs:
                sums[key] += v[idx]
            if t in worst:
                rows.append(dict(t_us=t, interval_ms=worst[t] / 1000, frame=dict(zip(fields, v))))
            i += 1
    if i != hi or check.hexdigest() != digest:
        raise ValueError("capture changed during analysis, retry after stopping it")
    regular, outliers = aggregates
    total = regular + outliers
    combined = {name: total[name] for name in TOTALS if name in fields}
    combined["clocked"] = total["clocked"]
    means = {}
    for key in COSTS:
        denom = "clocked" if key in IDLE else "count"
        if key not in fields or not total[denom]:
            continue
        def ms(group):
            return round(group[key] / group[denom] / 1000, 4) if group[denom] else None
        means[key] = dict(mean_ms=ms(total), regular_ms=ms(regular), tail_ms=ms(outliers))
    return sorted(rows, key=lambda r: -r["interval_ms"]), means, combined


def analyze(path, *, start_s=0.0, end_s=None, mark=None, radius_s=5.0,
            include_background=False, include_menu=False, top=10):
    if not 1 <= top <= 100 or not math.isfinite(radius_s) or radius_s <= 0:
        raise ValueError("top must be 1..100 and radius must be positive")
    if (not math.isfinite(start_s) or start_s < 0 or
            (end_s is not None and (not math.isfinite(end_s) or end_s <= start_s))):
        raise ValueError("invalid time range")
    mask = (0 if include_menu else 1) | (0 if include_background else 2)
    r, frames, swaps, marks, samples, stalls, pipelines = read_capture(path, mask)
    radius = round(SECOND * radius_s)
    left = round(SECOND * start_s)
    right = round(SECOND * (end_s if end_s is not None else r["duration_s"]))
    if mark is not None:
        t = next((m["t_us"] for m in marks if m["id"] == mark), None)
        if t is None:
            raise ValueError(f"no marker {mark} in this capture")
        left, right = max(left, t - radius), min(right, t + radius)
    right = max(left, right)
    r["range_s"] = [left / SECOND, right / SECOND]
    r["excluded_flags"] = mask
    r["title"], r["swap"] = (stream.stats(left, right) for stream in (frames, swaps))
    lo, hi = frames.region(left, right)
    r["worst"], r["costs"], r["totals"] = details(
        path, r["header"]["fields"], frames, lo, hi, top, r["sha256"])
    r["marks"] = []
    for m in marks:
        t = m["t_us"]
        if left <= t <= right:
            # Use frame end times so a multi-second hitch immediately before
            # a mark survives even if it started before the context window.
            a = bisect_left(frames.times, t - radius, lo, hi)
            b = bisect_right(frames.times, t + radius, a, hi)
            hit = max(range(a, b), key=frames.durations.__getitem__, default=None)
            r["marks"].append(dict(id=m["id"], t_us=t,
                worst_ms=frames.durations[hit]/1000 if hit is not None else None,
                worst_t_us=frames.times[hit] if hit is not None else None))
    r["stalls"] = stall_episodes(s for s in stalls if left <= s["t_us"] <= right)
    r["pipelines"] = heapq.nlargest(top, (p for p in pipelines if left <= p["t_us"] <= right),
                                   key=lambda p: p["wait_us"])
    region_samples = [s for s in samples if left <= s["t_us"] <= right]
    r["system"], r["settings"] = sample_stats(region_samples)
    if not r["settings"] or r["settings"][0]["t_us"] > left:
        before = next((s for s in reversed(samples) if s["t_us"] < left), None)
        if before:
            r["settings"] = sample_stats([before] + region_samples)[1]
    r["samples"] = len(region_samples)
    r["radius_s"] = radius_s
    return r


def number(n, places=2):
    return f"{n:.{places}f}" if n is not None else "n/a"


def render(r):
    h = r["header"]
    lines = ["# VINT gameplay profile", "",
             f"Release {h.get('release') or 'unknown'}  |  {r['status']}  |  "
             f"{r['range_s'][0]:.2f} to {r['range_s'][1]:.2f} s  |  {r['lost']} lost events",
             f"SHA-256 \x60{r['sha256']}\x60", ""]
    if r["status"] == "incomplete":
        lines.append("**No complete footer.** Only complete records were read. The end may be missing.")
    if r["lost"]:
        lines.append("**Incomplete sampling.** Some events were lost. Gaps in either sequence are excluded.")
    if r["status"] == "gpu_failure" or r["gpu_warnings"]:
        lines.append(f"**GPU failure or watchdog signal.** Events at {r['gpu_warnings']} microseconds.")
    if r["swap_errors"]:
        lines.append(f"{r['swap_errors']} Present calls returned a nonzero result in the recording.")
    flags = r["excluded_flags"]
    excluded = [name for bit, name in ((1, "F10"), (2, "background")) if flags & bit]
    if excluded:
        lines.append(f"Excluded {' and '.join(excluded)} intervals. In-game pauses and loading can still contribute.")
    lines += ["", "## Frame pacing", "",
              "| Stream | Intervals | FPS | 1% low | 0.1% low | Median ms | P95 ms | P99 ms | Max ms |",
              "|---|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for key, label in [("title", "Game"), ("swap", "Swap chain")]:
        x = r[key]
        values = " | ".join(number(x.get(k)) for k in
                            ("fps", "low_1", "low_01", "median_ms", "p95_ms", "p99_ms", "max_ms"))
        lines.append(f"| {label} | {x['count']} | {values} |")
    lines += ["", "Lows use the mean time of the slowest 1% or 0.1% with at least 100 or 1,000 intervals. "
              "Swap-chain results include visible-to-VINT generated presents and measure API returns, not scanout."]
    title = r["title"]
    if title["count"]:
        lines.append(f"Game stutters above {title['stutter_threshold_ms']:.2f} ms numbered {title['stutters']}. "
                     f"Frames at least 50 / 100 / 250 / 500 ms numbered "
                     + " / ".join(str(title[f"over_{n}ms"]) for n in (50, 100, 250, 500)) + ".")
        totals = r["totals"]
        lines.append(f"Dropped draws or dispatches {totals.get('draw_drops', 0)}. "
                     f"Failed storage jobs {totals.get('io_errors', 0)}. "
                     f"Queue idle coverage {totals['clocked']}/{title['count']} intervals.")
    else:
        lines.append("No complete game intervals in this selection. Check focus, the F10 menu and the time range.")
    if r["marks"]:
        lines += ["", "## Markers", "", f"Slowest game interval ending within {r['radius_s']:g} s on either side.", ""]
        for m in r["marks"]:
            context = (f"{m['worst_ms']:.2f} ms at {m['worst_t_us']/SECOND:.3f} s"
                       if m["worst_ms"] is not None else "no scored interval nearby")
            lines.append(f"- Mark {m['id']} at {m['t_us']/SECOND:.3f} s, {context}")
    if r["stalls"]:
        lines += ["", "## Gaps without a game present", "",
                  "Each duration is a lower bound from the background writer. Menu and background gaps are retained here.", ""]
        for g in r["stalls"][:20]:
            last = g["last"]
            waits = ", ".join(f"{w} {ms} ms" for w, ms in g["wait_ms"].items()) or "no sampled waits"
            lines.append(f"- {g['start_us']/SECOND:.3f} s, at least {g['gap_ms']:.1f} ms. "
                         f"Submissions {g['submitted']} to {last['submitted']}, completions {g['finished']} to {last['finished']}. "
                         f"Flags {g['flags']}, {waits}.")
    if r["worst"]:
        lines += ["", "## Longest game intervals", "",
                  "Times are relative to recording start. Counter columns are elapsed milliseconds across contributing threads.", "",
                  "| End s | Present | Frame ms | Present path | Prep | Wait | Pipeline | Texture | Storage | Draws |",
                  "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
        for row in r["worst"]:
            v = row["frame"]
            ms = " | ".join(number(v[k]/1000) if k in v else "n/a" for k in
                            ("present_us", "prepare_us", "wait_us", "pipeline_us", "texture_us", "io_us"))
            lines.append(f"| {row['t_us']/SECOND:.3f} | {v['present']} | {row['interval_ms']:.2f} | {ms} | {v.get('draws', '-')} |")
        lines += ["", "## Work associated with the slowest 1%", "",
                  "These counters overlap and can span threads. They describe correlations. CPU waits do not measure GPU execution time.", "",
                  "| Counter | All ms | Other 99% ms | Slowest 1% ms | Difference ms |",
                  "|---|---:|---:|---:|---:|"]
        def delta(x):
            return (x["tail_ms"] - x["regular_ms"]
                    if x["regular_ms"] is not None and x["tail_ms"] is not None else None)
        for key, x in sorted(r["costs"].items(), key=lambda item: -(delta(item[1]) or 0)):
            if max(x["mean_ms"], x["tail_ms"] or 0) >= .001:
                lines.append(f"| {COSTS[key]} | {number(x['mean_ms'])} | {number(x['regular_ms'])} | "
                             f"{number(x['tail_ms'])} | {number(delta(x))} |")
    if r["pipelines"]:
        lines += ["", "## Slow pipeline requests", ""]
        for p in r["pipelines"]:
            lines.append(f"- {p['t_us']/SECOND:.3f} s, {p['kind']} {p['wait_us']/1000:.2f} ms, \x60{p['key']}\x60")
    if r["settings"]:
        lines += ["", "## Runtime samples", ""]
        for s in r["settings"][:20]:
            size = s.get("sizes") or [0] * 4
            lines.append(f"- {s['t_us']/SECOND:.2f} s, {s['upscaler']} {s['fsr'] or ''} "
                         f"{size[0]}x{size[1]} to {size[2]}x{size[3]}, "
                         f"frame generation {s['fg']} {s['multiplier']}x, Ray Regeneration requested {s['rr_requested']}")
        system = r["system"]
        lines += ["", f"Peak CPU use across logical processors {number(system.get('peak_process_pct'))}%. "
                  f"Busiest thread {number(system.get('peak_top_pct'))}% of one core. "
                  f"Minimum observed VRAM headroom {number(system.get('min_headroom_mib'))} MiB."]
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path, nargs="?", help="play-*.jsonl file or its folder")
    parser.add_argument("--json", action="store_true", help="machine-readable report")
    parser.add_argument("--include-background", action="store_true", help="include intervals out of focus")
    parser.add_argument("--include-menu", action="store_true", help="include F10 navigation")
    parser.add_argument("--start", dest="start_s", type=float, default=0, help="first second to keep")
    parser.add_argument("--end", dest="end_s", type=float, help="last second to keep")
    parser.add_argument("--mark", type=int, help="restrict the report to one marker")
    parser.add_argument("--radius", dest="radius_s", type=float, default=5, help="seconds before and after a marker")
    parser.add_argument("--top", type=int, default=10, help="1 to 100 top frames and pipeline requests")
    args = vars(parser.parse_args(argv))
    path = args.pop("path") or Path("logs/profiles")
    as_json = args.pop("json")
    try:
        if path.is_dir():
            path = max(path.glob("play-*.jsonl"), key=lambda p: p.stat().st_mtime_ns, default=None)
            if not path:
                raise ValueError("no play-*.jsonl profiles in this folder")
        result = analyze(path, **args)
    except (ValueError, OSError, KeyError, TypeError, IndexError, OverflowError) as exc:
        parser.error(str(exc))
    print(json.dumps(result, indent=2, allow_nan=False) if as_json else render(result))


if __name__ == "__main__":
    main()
