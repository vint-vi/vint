"""Cross-reference bench main-thread joins, observed card idle and unsent work.

All input times are integer wall microseconds in a single process. The
calibrated GPU intervals may have fractional endpoints. A main-thread
join can overlap useful work elsewhere. Report intersections, not savings.
"""
from bisect import bisect_left
from collections import Counter, defaultdict
from dataclasses import dataclass, field

from gpu_profile import metrics, percentile


def pool(bits):
    """Workers, marked busy, queued. Zero is an absent pool."""
    n, busy, queued = bits & 127, bits >> 7 & 127, bits >> 14 & 65535
    if not n and not busy and not queued:
        return None
    if n > 64 or busy > n or not n or queued > 32768:
        raise ValueError("bad pool snapshot")
    return n, busy, queued


def merged(spans):
    """Return disjoint (end, begin) pairs to allow binary search by end."""
    out = []
    for a, b in sorted(spans):
        if a >= b:
            continue
        if out and out[-1][0] >= a:
            out[-1] = max(out[-1][0], b), out[-1][1]
        else:
            out.append((b, a))
    return out


def intersections(spans, a, b):
    if b <= a:
        return
    i = bisect_left(spans, (a,))
    while i < len(spans) and spans[i][1] < b:
        right, left = spans[i]
        if right > a:
            yield max(a, left), min(b, right)
        i += 1


def length(spans, a, b):
    return sum(y - x for x, y in intersections(spans, a, b))


def idle_recorders(empty, joins, recordings, waits, main, lo, hi, frames):
    """Partition card-clock idle by list windows and observed worker waits.

    Same-thread windows must already be merged. Only whole, matched
    reset-to-close intervals can be located. An open list with no wait
    recorded does not imply that the thread actually ran.
    """
    blocked = {tid: merged((a, b) for b, a, *_ in rows) for tid, rows in waits.items()
               if tid in recordings}
    bands = defaultdict(Counter)
    for left, right in intersections(empty, lo, hi):
        points = defaultdict(Counter)
        points[left]
        points[right]

        def mark(name, start, end):
            points[start][name] += 1
            points[end][name] -= 1

        for a, b in intersections(joins, left, right):
            mark("join", a, b)
        for tid, windows in recordings.items():
            for a, b in intersections(windows, left, right):
                mark("open", a, b)
                if tid == main:
                    mark("main", a, b)
                for x, y in intersections(blocked.get(tid, ()), a, b):
                    mark("wait", x, y)
        active = Counter()
        at = left
        for now, change in sorted(points.items()):
            if now > at:
                opened = active["open"]
                possible = opened - active["wait"]
                if not 0 <= possible <= opened or active["join"] not in (0, 1):
                    raise ValueError("overlapping recording windows")
                band = "join" if active["join"] else "outside"
                kind = ("none" if not opened else "all_waiting" if not possible
                        else "one" if possible == 1 else "two_to_four" if possible <= 4 else "five_plus")
                bands[band][kind] += now-at
                bands["open_threads"][str(opened)] += now-at
                if active["main"]:
                    bands["main_open"][band] += now-at
            active.update(change)
            at = now
        if any(active.values()):
            raise ValueError("unbalanced recording intervals")
    if sum(bands["open_threads"].values()) != length(empty, lo, hi):
        raise ValueError("card-clock idle partition mismatch")
    return {k: metrics(v, frames) for k, v in bands.items()}


@dataclass
class Tasks:
    joins: list = field(default_factory=list)
    idle: list = field(default_factory=list)
    opened: tuple | None = None
    main: int | None = None
    bound_unpaired: bool = False
    unpaired: list = field(default_factory=list)

    def accept(self, kind, t, tid, key, value, detail):
        if kind == b"I":
            if detail <= 0 or key not in (0, 1):
                raise ValueError("bad card clock row")
            self.idle.append((t-detail, t, value, key))
            return
        if self.main is None:
            self.main = tid
        if tid != self.main:
            raise ValueError("multiple main threads")
        if kind == b"J":
            if self.opened is not None:
                if not self.bound_unpaired or self.opened[0] > t:
                    raise ValueError("overlapping graph joins")
                # The single main-thread timer was replaced without an end
                # event. Never assign the interval to the preceding graph.
                # Keep the window until replacement as a sensitivity check.
                self.unpaired.append((self.opened[0], t))
            pools = pool(value), pool(value >> 32)
            self.opened = t, key, bool(value >> 63), detail & 0xffffffff, detail >> 32, pools
        elif kind == b"j":
            if self.opened is None or self.opened[1] != key or self.opened[0] > t:
                raise ValueError("unmatched graph join")
            self.joins.append((*self.opened, t, value))
            self.opened = None
        else:
            raise ValueError("unknown task event")

    def describe(self, lo, hi, n, waits, gaps, prefixes, recordings=None):
        if self.opened is not None and self.opened[0] < hi:
            raise ValueError("incomplete graph interval")
        jobs = [job for job in self.joins if job[-2] > lo and job[0] < hi]
        idle = [(a, b, w, q) for a, b, w, q in self.idle if b > lo and a < hi]
        joins = merged((row[0], row[-2]) for row in jobs)
        empty = merged((a, b) for a, b, _, _ in idle)
        unresolved = [(max(a, lo), min(b, hi)) for a, b in self.unpaired if b > lo and a < hi]
        blocking = merged((left, right) for right, left, kind, _ in waits.get(self.main, [])
                          if kind == "wait")
        spans = {"clock_idle": empty, "main_wait": blocking, "join": joins}
        for name, events in gaps.items():
            spans[name + "_unsent"] = merged(events)
            spans[name + "_prefix"] = merged((a, b) for a, b, *_ in prefixes[name])
        times, by_site, labels = Counter(), defaultdict(Counter), {}
        for name, events in spans.items():
            times[name] = length(events, lo, hi)
        lengths = []
        for start, key, world, unfinished, nodes, pools, end, cycles in jobs:
            a, b = max(start, lo), min(end, hi)
            if a >= b:
                continue
            asleep = any(p and p[1] < p[0] and p[2] for p in pools)
            queued = any(p and p[2] for p in pools)
            label = "world" if world else labels.setdefault(key, f"site {len(labels)+1}")
            entry = by_site[label]
            entry["calls"] += 1
            entry["us"] += b-a
            entry["queued"] += int(queued)
            entry["sleeping_with_work"] += int(asleep)
            entry["over_12ms"] += int(end-start >= 12000)
            lengths.append(end-start)
            for name, events in spans.items():
                if name == "join":
                    continue
                shared = length(events, a, b)
                entry[name + "_us"] += shared
                times["join_and_" + name] += shared
            overlap = length(empty, a, b)
            times["idle_in_join_with_sleepers" if asleep else "idle_in_join_other"] += overlap
            times["idle_in_join_with_work" if queued else "idle_in_join_no_work"] += overlap
            for x, y in intersections(empty, a, b):
                times["idle_in_join_main_wait"] += length(blocking, x, y)
            if cycles and start >= lo and end <= hi:
                entry["thread_cycles"] += cycles
                entry["timed_us"] += end-start
        # The clock only counts how much submit work happened during each
        # empty interval. Its location inside that interval is unknown.
        for start, end, working, queue in idle:
            a, b = max(lo, start), min(hi, end)
            width = end-start
            inside = length(joins, a, b)
            budget = min(working, width)
            times["clock_observations"] += b-a
            times["clock_work_excess"] += max(0, working-width)
            times["idle_return_queue_" + str(queue)] += b-a
            times["join_idle_outside_submit_lower"] += max(0, inside-budget)
            times["join_idle_outside_submit_upper"] += min(inside, width-budget)
        sites = []
        for label, totals in sorted(by_site.items(), key=lambda t: -t[1]["clock_idle_us"]):
            durations = Counter({"total" if k == "us" else k.removesuffix("_us"): v
                                 for k, v in totals.items() if k.endswith("us")})
            sites.append(dict(site=label, counts={k: v for k, v in totals.items() if not k.endswith("us")},
                              ms=metrics(durations, n)))
        uncertainty = dict(total=len(self.unpaired), in_window=len(unresolved),
                           window_ms=sum(b-a for a, b in unresolved) / n / 1000,
                           idle_ms=sum(length(empty, a, b) for a, b in unresolved) / n / 1000)
        return dict(join_count=len(jobs), idle_count=len(idle), times_ms=metrics(times, n),
                    unpaired=uncertainty,
                    idle_recorders_ms=idle_recorders(empty, joins, recordings, waits, self.main, lo, hi, n)
                    if recordings is not None else None,
                    p95_join_us=percentile(lengths, .95) if lengths else None, sites=sites)
