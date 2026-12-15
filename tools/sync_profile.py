"""Where is the next sender during pre-send gaps after repeated sync lists?

This is a partition of wall time from gpu_profile, not a second set of costs
to add to it. A send is sampled just before ExecuteCommandLists. Unmarked
time can include recording, title work, descheduling or missing probes.
"""
import argparse
import bisect
import json
from collections import Counter
from pathlib import Path

from gpu_profile import clock, profile_window, metrics, percentile, read, split_gap

SYNC = "layer: title's waits for earlier work, recorded again"


def partition(events, left, right):
    """Partition a sender's wall time, including the prefix before any stage."""
    result = Counter()
    pos = left
    first = True
    i = bisect.bisect_left(events, (left,))
    while i < len(events) and pos < right:
        end, start, stage = events[i]
        i += 1
        if start >= right:
            break
        if end <= pos or start >= end:
            continue
        if start > pos:
            result["before_first" if first else "between_stages"] += start - pos
            pos = start
        first = False
        result[stage] += min(end, right) - pos
        pos = min(end, right)
    if right > pos:
        result["no_stage" if first else "after_last"] += right - pos
    return result


def report(folder):
    path, lo, hi, frames = profile_window(folder)
    sends, _, labels, stages, samples, lists, _ = read(path, lo, hi)
    wall, _, error = clock(samples[0])
    if error is None or error > 50:
        raise ValueError("poor clock calibration")
    batch = sorted(lists[0], key=lambda row: row[0])
    reach = wall(batch[0][0])
    if reach > lo:
        raise ValueError("missing pre-roll")
    previous = None
    totals, where, destinations, threads, unmarked = (Counter() for _ in range(5))
    edges, widths = Counter(), []
    for start, end, sid, data in batch:
        a, b = wall(start), wall(end)
        left, right = max(lo, reach), min(hi, a)
        if left < right and previous is not None:
            prior, last = previous
            send = sends.get((0, sid))
            if not send or not send[0] or wall(send[0]) > a + 50:
                raise ValueError("missing or inverted send")
            sent, tid, mask, _ = send
            us = split_gap(left, right, wall(sent), sid == prior, mask).get("unsent", 0)
            if us > 0:
                totals["all"] += us
                if last == SYNC:
                    totals["sync"] += us
                    phase, program = labels[int(data.split(b":", 1)[0])]
                    dest = program if phase == "(unscoped)" else phase
                    destinations[dest] += us
                    origin = sends.get((0, prior))
                    relation = "unknown" if not origin else "same" if tid == origin[1] else "changed"
                    threads[relation] += us
                    parts = partition(stages[tid], left, left + us)
                    where.update(parts)
                    prefix = parts["before_first"] + parts["no_stage"]
                    unmarked[dest] += prefix
                    if prefix > 0:
                        widths.append(prefix)
                        events = stages[tid]
                        i = bisect.bisect_right(events, (left, float("inf")))
                        before = events[i-1][2] if i else "unknown"
                        after = events[i][2] if i < len(events) and parts["before_first"] else "unknown"
                        edges[before + " -> " + after] += prefix
        if a >= hi:
            break
        if b >= reach:
            reach = b
            last = int(data.rsplit(b"\t", 1)[-1].split(b":", 1)[0])
            previous = sid, labels[last][1]
    if wall(batch[-1][1]) < hi:
        raise ValueError("missing post-roll")
    if abs(sum(where.values()) - totals["sync"]) > 1:
        raise ValueError("partition mismatch")
    n = len(frames)
    return dict(presents=n, calibration_p99_us=error, unsent_ms=metrics(totals, n),
                sync_sender_ms=metrics(where, n), sync_next_ms=metrics(destinations, n),
                sync_thread_ms=metrics(threads, n), sync_prefix_ms=metrics(unmarked, n),
                prefix_neighbors_ms=metrics(edges, n), prefix_count=len(widths),
                prefix_p50_us=percentile(widths, .5), prefix_p95_us=percentile(widths, .95))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    print(json.dumps(report(parser.parse_args().folder), indent=2))
