"""Explain the monitored recording time of the last worker.

Keep cost estimates separate from the mutually exclusive idle partition.
Use only fresh groups with distinct workers, a confirmed counter window
and neither of the last two lists touching any pending pipeline event.
"""
from bisect import bisect_left
from collections import Counter, defaultdict

from gpu_profile import metrics
from heap_budget import HeapBudget
from producer_profile import distribution
from task_profile import length


def _summary(rows):
    if not rows:
        return {}
    return {key: distribution([row[key] for row in rows]) for key in rows[0]}


def _comparable(row, candidate):
    for k in ("binds", "stages", "calls"):
        if max(row[k], candidate[k]) > 1.1*min(row[k], candidate[k]):
            return False
    return True


def _pre_reset(data, call, peers, duration, pending, samples):
    """Compare each peer's latest detailed member, without workload matching.

    The preceding close may belong to any submission. The worker can be
    doing unrelated work or spinning between that close and the next reset.
    Cycles per elapsed microsecond describe relative activity only.
    """
    for stop, tid in peers:
        start = call.closes[tid][1]
        key = tid, start, stop
        if key not in data.pre_reset:
            continue
        span, cycles = data.pre_reset[key]
        phase = data.breakdowns[key]["phase"]
        if phase >= 256 or length(pending, start-span, stop):
            continue
        group = "delayed" if duration and tid == peers[-1][1] else "other"
        samples[str(phase)][group].append(dict(span_us=span, cycles=cycles,
                                               cycles_per_us=cycles/span))


def _match(samples, controls):
    """Same phase, member index and group size, within 10% on all three counts.

    Each control is used at most once. Prefer the nearest in time. This
    controls some workload variation but makes no claim of causality.
    """
    used = set()
    left, right, change = [], [], []
    for key, t, row in sorted(samples, key=lambda v: v[1]):
        pool = controls.get(key, ())
        where = bisect_left(pool, (t,))
        i, j = where-1, where
        while i >= 0 or j < len(pool):
            if j == len(pool) or (i >= 0 and t-pool[i][0] <= pool[j][0]-t):
                _, serial, other = pool[i]
                i -= 1
            else:
                _, serial, other = pool[j]
                j += 1
            if serial in used or not _comparable(row, other):
                continue
            used.add(serial)
            left.append(row)
            right.append(other)
            change.append({k: row[k]-other[k] for k in row})
            break
    return dict(paired=len(left), exposed=_summary(left), control=_summary(right),
                delta=_summary(change))


def describe(data, exposure, empty, pending, lo, hi, frames):
    if not data.breakdowns:
        return {}
    phases, positions, reductions = Counter(), Counter(), Counter()
    controls, observed = defaultdict(list), []
    dropped = Counter()
    by_phase = defaultdict(list)
    before = defaultdict(lambda: {"delayed": [], "other": []})
    heap = HeapBudget(data.heap, empty)
    for serial, call in data.calls.items():
        if (not call.windows or not call.valid or call.repeated
                or call.at <= lo or call.at > hi):
            continue
        peers = sorted((v[0], tid) for tid, v in call.closes.items()
                       if tid not in (call.closer, call.tid))
        if len(peers) < 2:
            continue
        (prev, runner_up), (stop, tid) = peers[-2:]
        start, cycles = call.closes[tid][1:3]
        other = call.closes[runner_up][1]
        spans = exposure.get(serial, ())
        duration = sum(length(empty, a, b) for a, b in spans)
        if not lo <= start < stop or not other or prev <= other:
            dropped["incomplete"] += duration
            continue
        if length(pending, start, stop) or length(pending, other, prev):
            dropped["pipeline"] += duration
            continue
        if data.pre_reset:
            _pre_reset(data, call, peers, duration, pending, before)
        detail = data.breakdowns.get((tid, start, stop))
        if not detail:
            dropped["missing"] += duration
            continue
        indices = [i for thread, i, a, b, *_ in call.windows
                   if (thread, a, b) == (tid, start, stop)]
        if len(indices) != 1 or cycles is None:
            dropped["ambiguous"] += duration
            continue
        index, phase = indices[0], detail["phase"]
        key = phase, index, call.count
        row = dict(detail, span_us=stop-start, cycles_per_us=cycles/(stop-start))
        del row["phase"]
        if not duration:
            if not length(empty, prev, stop) and phase < 256:
                controls[key].append((stop, serial, row))
            continue
        if phase < 256:
            observed.append((key, stop, row))
        phases[str(phase)] += duration
        heap.add(tid, start, stop, spans, phase, duration)
        positions[str(index)] += duration
        by_phase[str(phase)].append(row)
        for k, us in detail.items():
            if k.endswith("_us"):
                revised = max(start, stop-us*.2)
                reductions[k[:-3]] += sum(length(empty, max(revised, a), b) for a, b in spans)
    for choices in controls.values():
        choices.sort()
    return dict(covered_ms=round(sum(phases.values())/frames/1000, 6),
                excluded_ms=metrics(dropped, frames), phases_ms=metrics(phases, frames),
                indices_ms=metrics(positions, frames), cut_20_ms=metrics(reductions, frames),
                by_phase={k: _summary(by_phase[k]) for k, _ in phases.most_common()},
                **({"pre_reset": {phase: {k: _summary(v) for k, v in groups.items()}
                                  for phase, groups in before.items()}} if before else {}),
                **({"heap": heap.report(frames)} if data.heap else {}), **_match(observed, controls))
