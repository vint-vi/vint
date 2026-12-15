"""Inspect a finished Vint flight capture, with bounded memory for the event log."""
import argparse
import bisect
import csv
import json
import re
from collections import defaultdict
from pathlib import Path


def union(parts):
    total = end = 0
    for a, b in sorted(parts):
        total += max(0, b - max(a, end))
        end = max(end, b)
    return total


def gaps(folder, minimum_ms):
    log = (folder / "tp-log.txt").read_text()
    times = re.findall(r"lap (\d+) (start|end) unix=([\d.]+)", log)
    if not times or times[0][1] != "start" or times[-1][1] != "end" or "DEATH/RESPAWN" in log:
        raise ValueError("need complete clean lap markers")
    start, stop = (round(float(t[2]) * 1e6) for t in (times[0], times[-1]))
    frames, = folder.glob("frames-*.csv")
    events = frames.with_name(frames.name.replace("frames-", "stream-", 1))
    slow = []
    with frames.open(newline="") as f:
        for line, r in enumerate(csv.DictReader(f), 2):
            t, dt = int(r["unix_us"]), int(r["interval_us"])
            if t <= start or dt < minimum_ms * 1000:
                continue
            # The end hook can run just before the last blocked present returns.
            if t > stop and t - dt / 2 >= stop:
                break
            tex = sum(int(v) for k, v in r.items() if k.endswith("_ns"))
            slow.append((t, dt, line, tex, defaultdict(list)))
    ends = [r[0] for r in slow]
    if ends != sorted(ends):
        raise ValueError("non-monotonic frame timestamps")
    earliest, latest = None, 0
    with events.open("rb") as f:
        if next(f).strip() != b"end_us,duration_us,thread,event,id,detail,lost":
            raise ValueError("unexpected stream header")
        for record in f:
            if not record.endswith(b"\n"):
                break  # A partial final write is allowed only beyond the measured window.
            end, dur, _, name, key, compute, lost = record.split(b",")
            if int(lost):
                raise ValueError("lost stream events")
            b = int(end)
            earliest = b if earliest is None else min(b, earliest)
            latest = max(latest, b)
            if name not in (b"pipeline_wait", b"compile", b"io", b"meter", b"relay"):
                continue
            a = b - int(dur)
            # Writers can finish out of order. Search by interval, never by CSV order.
            i = bisect.bisect_right(ends, a)
            while i < len(slow):
                t, dt, _, _, data = slow[i]
                if t - dt >= b:
                    break
                part = max(a, t - dt), min(t, b)
                if name in (b"pipeline_wait", b"compile"):
                    if compute == b"1":
                        data[name, key].append(part)
                else:
                    data[name].append(part)
                i += 1
    if earliest is None or earliest > start or latest < max(stop, max(ends, default=0)):
        raise ValueError("missing stream coverage")
    for t, dt, line, tex, data in slow:
        waits, matches, keys = [], [], []
        for k, parts in data.items():
            if not isinstance(k, tuple) or k[0] != b"pipeline_wait":
                continue
            keys.append(f"{int(k[1]):016x}")
            waits.extend(parts)
            for a, b in parts:
                for x, y in data.get((b"compile", k[1]), []):
                    if x < b and y > a:
                        matches.append((max(a, x), min(b, y)))
        yield dict(line=line, unix_us=t, ms=dt / 1000, texture_cpu_ms=tex / 1e6,
                   compute_wait_ms=union(waits) / 1000, matched_ms=union(matches) / 1000,
                   residual_ms=(dt - union(waits)) / 1000, keys=sorted(keys),
                   io_ms=union(data[b"io"]) / 1000, meter_ms=union(data[b"meter"]) / 1000,
                   relay_ms=union(data[b"relay"]) / 1000)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--min-ms", type=int, default=1000)
    args = parser.parse_args()
    if args.min_ms < 1:
        parser.error("positive --min-ms required")
    print(json.dumps(list(gaps(args.folder, args.min_ms)), indent=2))
