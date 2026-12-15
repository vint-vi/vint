"""Attribute graphics barrier marks by adjacent stretches in the same GPU list.

Python 3.10+. A stretch can contain multiple commands. The time may include
stalls and intervening unmarked commands, not just the barrier operation.
"""
import argparse
import json
from collections import Counter, defaultdict
from pathlib import Path
from gpu_profile import clock, profile_window, metrics, read

LABEL = "title: barriers"


def neighbors(data, labels, target):
    """Stay within one list and one phase. Preserve the boundary labels."""
    parts = []
    for field in data.split(b"\t"):
        label, ticks = map(int, field.split(b":"))
        phase, name = labels[label]
        parts.append((phase, name, ticks))
    cursor = 0
    for i, (phase, name, ticks) in enumerate(parts):
        if name == target:
            def neighbor(j):
                if j < 0 or j >= len(parts):
                    return "(list boundary)"
                prev, label, _ = parts[j]
                return label if prev == phase else "(phase boundary)"
            yield cursor, ticks, phase, neighbor(i-1), neighbor(i+1)
        cursor += ticks


def report(folder, target=LABEL):
    path, lo, hi, frames = profile_window(folder)
    _, _, labels, _, samples, lists, _ = read(path, lo, hi)
    wall, scale, residual = clock(samples[0])
    if residual > 50:
        raise ValueError("calibration residual too large")
    n = len(frames)
    batch = lists[0]
    if min(wall(r[0]) for r in batch) > lo or max(wall(r[1]) for r in batch) < hi:
        raise ValueError("incomplete graphics timeline")
    wanted = [b"\t"+str(i).encode()+b":" for i, (_, name) in labels.items() if name == target]
    stats, count, pairs = defaultdict(Counter), Counter(), Counter()
    for start, end, _, data in batch:
        if wall(end) < lo or wall(start) > hi:
            continue
        if not any(k in b"\t"+data for k in wanted):
            continue
        for cursor, ticks, phase, left, right in neighbors(data, labels, target):
            a = start + cursor
            if lo <= wall(start) and wall(end) <= hi:
                us = ticks*scale
            else:
                us = max(0, min(hi, wall(a+ticks))-max(lo, wall(a)))
            if not us:
                continue
            stats["phase"][phase] += us
            stats["previous"][left] += us
            stats["next"][right] += us
            count[phase] += 1
            pairs[phase, left, right] += us
    return dict(presents=n, label=target, calibration_p99_us=residual,
                total_ms=round(sum(pairs.values())/1000/n, 6),
                stretches_per_frame={k: v/n for k, v in count.most_common()},
                breakdown_ms={k: metrics(v, n) for k, v in stats.items()},
                pairs=[dict(phase=p, previous=l, next=r, ms=round(us/1000/n, 6))
                       for (p, l, r), us in pairs.most_common()])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--target", default=LABEL)
    args = parser.parse_args()
    print(json.dumps(report(args.folder, args.target), indent=2))
