"""Compare the same metres walked in each direction, alongside the full indoor score.

Run on completed private captures. This companion never selects by frame time,
replaces the primary score or replays a route. Present ends use (start, end].
"""
import argparse
import json
from pathlib import Path
import statistics as stats

from house_walk import FRONT, TOLERANCE, parse_pose, route_metrics
from route_report import house, presentation, read_csv

# Fixed beforehand. All legal starting poses are north of the first cut.
# All legal turns are south of the final cut. Four equal sections each way.
EDGES = tuple(-5526.65 - 1.575 * i for i in range(5))


def crossing(leg, y, direction):
    for p, q in zip(leg, leg[1:]):
        if direction * (p.y-y) < 0 <= direction * (q.y-y):
            t = p.unix_s + (q.unix_s-p.unix_s) * (y-p.y)/(q.y-p.y)
            return round(t*1e6)
    raise ValueError("missing spatial boundary")


def segments(poses):
    route_metrics(poses, 1)
    turn = next(i for i, p in enumerate(poses) if p.y <= FRONT+TOLERANCE)
    result = []
    for leg, direction in ((poses[:turn+1], -1), (poses[turn:], 1)):
        times = [crossing(leg, y, direction) for y in EDGES[::-direction]]
        for a, b in zip(times, times[1:]):
            if b <= a:
                raise ValueError("nonmonotone boundary")
            result.append((a, b))
    return result


def matched(poses, records):
    cuts = segments(poses)
    rows = [presentation(a, b, records) for a, b in cuts]
    times = [d/1000 for t, d in records if any(a < t <= b for a, b in cuts)]
    return dict(presents=len(times), fps=1000/stats.mean(times), frame_ms=stats.mean(times),
                equal_section_ms=stats.mean(r["frame_ms"] for r in rows),
                median_ms=stats.median(times), p95_ms=sorted(times)[int((len(times)-1)*.95+.5)],
                meters=2*(EDGES[0]-EDGES[-1]), sections=rows)


def report(folder):
    a, b, route = house(folder)
    poses = [parse_pose(line) for line in (folder/"track.csv").read_bytes().splitlines()[1:]]
    poses = [p for p in poses if a <= round(p.unix_s*1e6) <= b]
    frames, = folder.glob("frames-*.csv")
    records = [(int(r["unix_us"]), int(r["interval_us"])) for r in read_csv(frames)]
    whole = presentation(a, b, records)
    durations = [d for t, d in records if a < t <= b]
    return dict(name=folder.name, route=route, whole=whole, matched=matched(poses, records),
                # Show the influence of a single hitch on each run symmetrically.
                leave_worst_out_fps=(len(durations)-1)*1e6/(sum(durations)-max(durations)))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folders", nargs="+", type=Path)
    print(json.dumps([report(f) for f in p.parse_args().folders], indent=2, allow_nan=False))
