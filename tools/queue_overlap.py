"""Disjoint wall-time coverage for marked graphics, compute and optional copy lists.

A timestamp span may contain stalls. Overlap need not mean simultaneous ALU
use. Omit conclusions about the copy engine when no copy queries were recorded.
"""
import argparse
import json
import math
from pathlib import Path

from copy_profile import packets
from gpu_profile import clock, profile_window, read

GRAPHICS, COMPUTE, COPY = 1, 2, 4


def partition(spans, lo, hi):
    """Sweep half-open intervals. Overlapping lists on a queue count once."""
    if not (math.isfinite(lo) and math.isfinite(hi) and lo < hi):
        raise ValueError("empty or invalid time window")
    events = []
    for queue, ranges in spans.items():
        if queue not in (GRAPHICS, COMPUTE, COPY):
            raise ValueError("unexpected queue mask")
        for a, b in ranges:
            if not (math.isfinite(a) and math.isfinite(b) and a <= b):
                raise ValueError("invalid queue interval")
            a, b = max(lo, a), min(hi, b)
            if a < b:
                events.append((a, queue, 1))
                events.append((b, queue, -1))
    result = dict.fromkeys(range(8), 0)
    live = dict.fromkeys(spans, 0)
    last, mask = lo, 0
    for t, queue, delta in sorted(events):
        result[mask] += t - last
        live[queue] += delta
        if live[queue]:
            mask |= queue
        else:
            mask &= ~queue
        last = t
    result[0] += hi - last
    if any(live.values()) or not math.isclose(sum(result.values()), hi-lo, abs_tol=.001):
        raise ValueError("inconsistent queue partition")
    return result


def totals(bands, n):
    if n <= 0:
        raise ValueError("no presents")

    def covered(bits):
        return sum(amount for mask, amount in bands.items() if (mask & bits) == bits)

    both = covered(GRAPHICS | COMPUTE)
    g, c = covered(GRAPHICS), covered(COMPUTE)
    us = dict(graphics=g, compute=c, graphics_and_compute=both, graphics_or_compute=g+c-both,
              copy=covered(COPY), copy_only=bands[COPY], unmarked=bands[0])
    return {name: round(t / n / 1000, 6) for name, t in us.items()}


def report(folder):
    path, lo, hi, frames = profile_window(folder)
    extra = {}
    sends, _, _, _, samples, lists, _ = read(path, lo, hi, extra)
    spans, errors, counts = {}, {}, {}
    for q, batch in lists.items():
        if q not in (0, 1):
            raise ValueError("unknown host queue")
        wall, _, residual = clock(samples[q])
        errors[q] = residual
        spans[1 << q] = ranges = []
        counts[q] = 0
        for start, end, sid, _ in batch:
            a, b = wall(start), wall(end)
            ranges.append((a, b))
            if a < hi and b > lo:
                tick = sends.get((q, sid), (0,))[0]
                if not tick or wall(tick) > a + 50:
                    raise ValueError(f"missing or inverted send on queue {q}")
                counts[q] += 1
    if min(a for a, _ in spans[GRAPHICS]) > lo or max(b for _, b in spans[GRAPHICS]) < hi:
        raise ValueError("graphics coverage incomplete")
    if any(key in extra for key in ("K", "D", "T")):
        if not all(key in extra for key in ("K", "D", "T")):
            raise ValueError("incomplete copy records")
        wall, _, residual = clock(extra["K"])
        errors[2] = residual
        windows, _, _, _ = packets(extra, wall, lo, hi)
        spans[COPY] = [interval for lists in windows.values() for interval in lists]
        counts[2] = sum(a < hi and b > lo for a, b in spans[COPY])
    if any(error is None or error > 50 for error in errors.values()):
        raise ValueError("clock residual too large")
    bands = partition(spans, lo, hi)
    n = len(frames)
    result = totals(bands, n)
    if COPY not in spans:
        result.update(copy=None, copy_only=None)
    return dict(presents=n, lists=counts, copy_observed=COPY in spans,
                calibration_p99_us=errors, ms=result, masks_ms={
                    key: round(amount / n / 1000, 6) for key, amount in bands.items()
                    if COPY in spans or not key & COPY})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    print(json.dumps(report(args.folder), indent=2))
