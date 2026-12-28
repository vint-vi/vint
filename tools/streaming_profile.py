"""Screen a completed play capture for streaming load. No speed or path is recorded.

Use non-overlapping runs of at least one second, ending at whole title frames.
Compare <=10 and >=100 MiB/s of completed destination data, including cache hits.
Worker times overlap. Queue age is added on start, bytes and service on finish.
All medians weight windows equally. GPU/relay waits are not storage waits.
"""
import argparse
from bisect import bisect_left, bisect_right
import hashlib
import json
import math
from pathlib import Path
from statistics import median

from play_profile import MIB, SECOND, read_capture, sample_stats


FIELDS = ("draws", "dispatches", "draw_drops", "pipeline_requests", "pipeline_us",
          "io_requests", "io_bytes", "io_errors", "io_refused", "io_us", "io_queue_us",
          "texture_us", "slots_us", "prepare_us", "wait_us", "idle_us", "clocked")
METRICS = ("frame_ms", "draws", "dispatches", "output_mib_s", "requests_s", "worker_s_per_s",
           "queue_age_s_per_s", "texture_ms", "slots_ms", "prepare_ms", "wait_ms", "idle_ms")


def windows(rows):
    """A gap discards the preceding fragment. A hitch stays in its window."""
    last = None
    for end, dt, values in rows:
        if last != end - dt:
            start = end - dt
            frames = 0
            totals = dict.fromkeys(FIELDS, 0)
        last = end
        frames += 1
        for key in FIELDS:
            totals[key] += values[key]
        elapsed = end - start
        if elapsed < SECOND:
            continue
        yield dict(start_s=start / SECOND, end_s=end / SECOND, frames=frames,
                   frame_ms=elapsed / frames / 1000, draws=totals["draws"] / frames,
                   dispatches=totals["dispatches"] / frames,
                   output_mib_s=totals["io_bytes"] / MIB * SECOND / elapsed,
                   requests_s=totals["io_requests"] * SECOND / elapsed,
                   worker_s_per_s=totals["io_us"] / elapsed,
                   queue_age_s_per_s=totals["io_queue_us"] / elapsed,
                   idle_ms=totals["idle_us"] / frames / 1000 if totals["clocked"] == frames else None,
                   **{k + "_ms": totals[k + "_us"] / frames / 1000
                      for k in ("texture", "slots", "prepare", "wait")},
                   flagged=any(totals[k] for k in
                               ("draw_drops", "pipeline_requests", "pipeline_us", "io_errors", "io_refused")))
        last = None


def accepted(path, fields, frames, digest):
    check = hashlib.sha256()
    i = 0
    indexes = {k: fields.index(k) for k in FIELDS}
    with path.open("rb") as f:
        for raw in f:
            check.update(raw)
            if i >= len(frames.times) or not raw.endswith(b"\n"):
                continue
            row = json.loads(raw)
            if row["type"] == "frame" and row["t_us"] == frames.times[i]:
                yield frames.times[i], frames.durations[i], {k: row["v"][j] for k, j in indexes.items()}
                i += 1
    if i != len(frames.times) or check.hexdigest() != digest:
        raise ValueError("capture changed during analysis")


def summary(group):
    return dict(windows=len(group), intervals=sum(w["frames"] for w in group),
                peak_worker_s_per_s=max((w["worker_s_per_s"] for w in group), default=None),
                medians={k: median(w[k] for w in group) for k in METRICS} if group else {})


def match(light, heavy):
    """Greedy disjoint pairs within 60 s and 10% of the smaller draw and dispatch counts."""
    starts = [w["start_s"] for w in heavy]
    candidates = []
    for i, a in enumerate(light):
        lo = bisect_left(starts, a["start_s"] - 60)
        hi = bisect_right(starts, a["start_s"] + 60)
        for j in range(lo, hi):
            b = heavy[j]
            counts = [(a[k], b[k]) for k in ("draws", "dispatches")]
            if all(min(x, y) > 0 and max(x, y) <= 1.1 * min(x, y) for x, y in counts):
                cost = sum(abs(math.log(x / y)) for x, y in counts)
                candidates.append((cost, abs(a["start_s"] - b["start_s"]), i, j))
    used_light, used_heavy = set(), set()
    for _, _, i, j in sorted(candidates):
        if i not in used_light and j not in used_heavy:
            used_light.add(i)
            used_heavy.add(j)
            yield light[i], heavy[j]


def memory(samples, active):
    """Estimate room after target and reserve from raw DXGI budgets, before any manual cap."""
    starts = [w["start_s"] for w in active]
    room = []
    for s in samples:
        t = s["t_us"] / SECOND
        i = bisect_left(starts, t) - 1
        if i < 0 or t > active[i]["end_s"] or not s.get("vram_budget"):
            continue
        if not 0 <= s["token"] - s["vram_token"] <= 120:
            continue
        budget = s["vram_budget"]
        margin = max(256 * MIB, budget // 16)
        reserve = min(512 * MIB, margin)
        room.append((budget - s["vram_used"] - margin - reserve) / MIB)
    return dict(samples=len(room), minimum=min(room), median=median(room),
                below_256_mib=sum(v < 256 for v in room)) if room else None


def analyze(path, include_windows=False):
    meta, frames, _, _, samples, *_ = read_capture(path, 3)
    if meta["status"] == "incomplete" or meta["lost"] or meta["swap_errors"] or meta["gpu_warnings"]:
        raise ValueError("expected a complete recording without losses or presentation failures")
    all_windows = list(windows(accepted(path, meta["header"]["fields"], frames, meta["sha256"])))
    # Require active rendering and full clock coverage. Load screens can still pass.
    active = [w for w in all_windows if w["draws"] >= 3000 and w["idle_ms"] is not None and not w["flagged"]]
    light = [w for w in active if w["output_mib_s"] <= 10]
    heavy = [w for w in active if w["output_mib_s"] >= 100]
    pairs = list(match(light, heavy))
    paired = dict(pairs=len(pairs), slower_heavy=sum(a["frame_ms"] < b["frame_ms"] for a, b in pairs),
                  median_heavy_minus_light={k: median(b[k] - a[k] for a, b in pairs)
                                            for k in METRICS} if pairs else {})
    result = dict(sha256=meta["sha256"], release=meta["header"].get("release"),
                  accepted_intervals=len(frames.times), windows=len(all_windows),
                  active=summary(active), le10_mib_s=summary(light), ge100_mib_s=summary(heavy),
                  matched=paired, heavy_room_mib=memory(samples, heavy),
                  active_room_mib=memory(samples, active), sample_peaks=sample_stats(samples)[0])
    if include_windows:
        result["active_windows"] = active
        result["matched_starts_s"] = [(a["start_s"], b["start_s"]) for a, b in pairs]
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("--windows", action="store_true", help="include all eligible window metrics")
    args = parser.parse_args()
    print(json.dumps(analyze(args.capture, args.windows), indent=2, allow_nan=False))
