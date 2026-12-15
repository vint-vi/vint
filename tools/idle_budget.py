"""Reconcile empty-queue observations with matched late member lists.

All durations in the partition are intersections with the independent
graphics/compute clock. They do not measure a completely idle adapter.
The smaller tables overlap that partition. No predicted FPS is reported.
"""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path

from gpu_profile import metrics
from producer_profile import distribution, timeline
from record_budget import describe
from task_profile import intersections, length, merged


def callback_overlap(span, overlap, share):
    """Extremes if the body ticks lie first outside or first inside the overlap."""
    if not 0 <= overlap <= span or share is not None and not 0 <= share <= 1:
        raise ValueError("invalid callback span")
    if share is None:
        return 0, overlap
    body = span * share
    return max(0, body - (span - overlap)), min(overlap, body)


def _late(call, left, right):
    if not call or not call.valid or call.repeated:
        return
    peers = sorted((stamp[0], tid) for tid, stamp in call.closes.items()
                   if tid not in (call.closer, call.tid))
    if len(peers) < 2:
        return
    (previous, prior), (finish, tid) = peers[-2:]
    a = max(left, previous)
    b = min(right, finish, call.at)
    if b <= a:
        return
    return a, b, prior, tid


def _accumulate(peer, empty, a, b, prior, final, duration):
    previous, first = prior[:2]
    finish, start, ticks, cpu, end_cpu, share = final
    if not start or not first:
        peer["unknown_start"] += duration
    elif start <= first:
        peer["longer"] += duration
    elif finish - start <= previous - first:
        peer["later"] += duration
    else:
        peer["both"] += duration
    if not start or start >= b:
        return
    span = finish - start
    observed = length(empty, max(a, start), b)
    peer["open"] += observed
    if cpu and end_cpu:
        peer["same_processor" if cpu == end_cpu else "changed_processor"] += observed
    if ticks is not None and span:
        # Relative rates for this host only. No conversion to CPU uptime.
        rate = ticks / span
        name = "below_1000" if rate < 1000 else "1000_to_3000" if rate < 3000 else "at_least_3000"
        peer["cycles_per_us_" + name] += observed
    if share is None:
        peer["unmeasured"] += observed
        return
    peer["measured"] += observed
    low, high = callback_overlap(span, observed, share)
    peer["callback_lower"] += low
    peer["callback_upper"] += high
    for pct in (10, 20, 50, 100):
        # Only advance this worker's final close. Hold the other peer,
        # earlier dispatch, waits, clocks and all other milestones fixed.
        # Count only observed idle within the vacated end of the interval.
        revised = finish - span * share * pct / 100
        peer[f"callback_cut_{pct}"] += length(empty, max(a, revised), b)


def _compare(pairs):
    """Use the runner-up within the same call, pairing each metric separately."""
    def describe(which):
        changes, rates, durations, shares = [], [], [], []
        for pair in pairs:
            stop, start, cycles, cpu, end_cpu, share = pair[which]
            durations.append(stop-start)
            if all(s[4] and s[3] for s in pair):
                changes.append(cpu != end_cpu)
            if all(s[2] is not None for s in pair):
                rates.append(cycles/(stop-start))
            if all(s[5] is not None for s in pair):
                shares.append(share)
        return dict(processor_pairs=len(changes),
                    processor_change_pct=round(sum(changes)*100/len(changes), 3) if changes else None,
                    span_us=distribution(durations), cycles_per_us=distribution(rates),
                    callback_share=distribution(shares))

    return dict(matched_pairs=len(pairs), previous=describe(0), last=describe(1))


def _worker(call, tid):
    if not call.windows or len(call.windows) != call.count:
        return
    parts = [row for row in call.windows if row[0] == tid]
    if not parts or any(not start or stop < start for _, _, start, stop, *_ in parts):
        return
    _, _, start, _, before, _ = min(parts, key=lambda row: row[2])
    _, index, _, stop, _, after = max(parts, key=lambda row: row[3])
    opened = merged((a, b) for _, _, a, b, *_ in parts)
    span = stop-start
    if span <= 0:
        return
    callbacks = None
    if before and after:
        ticks, body = after[0]-before[0], after[1]-before[1]
        if ticks > 0 and 0 <= body <= ticks:
            callbacks = span * (body/ticks)
    return len(parts), span, length(opened, start, stop), callbacks, index


def _batch(pairs, frames):
    def describe(i):
        views = [pair[i] for pair in pairs]
        return dict(members=distribution([r[0] for r in views]),
                    span_us=distribution([r[1] for r in views]),
                    open_us=distribution([r[2] for r in views]),
                    callback_us=distribution([pair[i][3] for pair in pairs
                                              if all(row[3] is not None for row in pair[:2])]))
    indices = Counter()
    for _, last, duration in pairs:
        indices[str(last[4])] += duration
    return dict(matched_pairs=len(pairs), previous=describe(0), last=describe(1),
                last_indices_ms=metrics(indices, frames))


def budget(data, groups, unsent, lo, hi, frames, *, pipelines=()):
    if hi <= lo or frames <= 0:
        raise ValueError("empty window")
    observed = [(max(a, lo), min(b, hi)) for a, b, *_ in data.tasks.idle if a < hi and b > lo]
    empty = merged(observed)
    idle = length(empty, lo, hi)

    def inside(spans):
        return sum(length(empty, a, b) for b, a in merged(spans))

    gap = inside(part for group in unsent.values() for part in group)
    prefix = inside((a, b) for group in groups.values() for a, b, *_ in group)
    matched, counts, peer, tails = Counter(), Counter(), Counter(), []
    pending = merged((end-us, end) for end, _, us, *_ in pipelines)
    pairs, clean_pairs, clean, workers = [], [], Counter(), []
    exposure = defaultdict(list)
    for group, windows in groups.items():
        spans = merged(unsent[group])
        for left, right, _, serial, _ in windows:
            if left >= right or length(spans, left, right) < right - left:
                raise ValueError("prefix outside pre-send gap")
            call = data.calls.get(serial)
            pair = _late(call, left, right)
            if not pair:
                continue
            a, b, runner_up, last = pair
            prior, final = call.closes[runner_up], call.closes[last]
            duration = length(empty, a, b)
            if duration <= 0:
                continue
            tails.append((a, b))
            exposure[serial].append((a, b))
            matched[group] += duration
            counts[group] += 1
            _accumulate(peer, empty, a, b, prior, final, duration)
            early, late = _worker(call, runner_up), _worker(call, last)
            if early and late:
                workers.append((early, late, duration))
            # Pipeline rows are global. Exclude the entire pair even when
            # another thread may have been responsible for the wait.
            peer["pipeline_overlap"] += sum(length(pending, x, y)
                                            for x, y in intersections(empty, a, b))
            if all(s[0] > s[1] > 0 for s in (prior, final)):
                pairs.append((prior, final))
                if not any(length(pending, s[1], s[0]) for s in (prior, final)):
                    clean_pairs.append((prior, final))
                    _accumulate(clean, empty, a, b, prior, final, duration)
    total = sum(matched.values())
    if abs(inside(tails) - total) > 1 or not 0 <= total <= prefix <= gap <= idle:
        raise ValueError("overlapping or invalid idle windows")
    parts = Counter(final_peer=total, other_prefix=prefix-total, after_prefix=gap-prefix,
                    outside_unsent=idle-gap)
    return dict(observations=len(observed), idle_ms=round(idle/frames/1000, 6),
                partition_ms=metrics(+parts, frames),
                peer_counts=counts, peer_by_gap_ms=metrics(matched, frames),
                peer_ms=metrics(peer, frames), peers=_compare(pairs), batch_peers=_batch(workers, frames),
                no_pipeline=_compare(clean_pairs), no_pipeline_ms=metrics(clean, frames),
                recording=describe(data, exposure, empty, pending, lo, hi, frames))


def report(folder, *, bound_unpaired=False):
    extended = {}
    data, groups, unsent, _, lo, hi, frames, error = timeline(
        folder, bound_unpaired=bound_unpaired, extended=extended, members=True)
    return dict(presents=frames, calibration_p99_us=error, records=data.counts,
                pipeline_rows=len(extended.get("P", ())),
                **budget(data, groups, unsent, lo, hi, frames, pipelines=extended.get("P", ())))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--bound-unpaired", action="store_true")
    args = parser.parse_args()
    print(json.dumps(report(args.folder, bound_unpaired=args.bound_unpaired), indent=2))
