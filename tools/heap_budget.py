"""Indexed-buffer pass costs in the flight and on qualifying late workers.

The actual pass interval and the later delay it might induce are different
questions. An earlier finish model keeps all other milestones fixed.
"""
from bisect import bisect_left
from collections import Counter

from gpu_profile import metrics
from producer_profile import distribution
from task_profile import length


def _summary(rows):
    return {k: distribution([r[k] for r in rows]) for k in rows[0]} if rows else {}


def _shares(rows):
    sums = {k: sum(r[k+"_ticks"] for r in rows) for k in ("take", "mirror", "lookup", "put")}
    total = sum(sums.values())
    return {k: round(100*v/total, 3) for k, v in sums.items()} if total else {}


def _mean_ms(rows, frames):
    return metrics(Counter({k[:-3]: sum(r[k] for r in rows)
                            for k in rows[0] if k.endswith("_us")}), frames) if rows else {}


class HeapBudget:
    def __init__(self, passes, empty):
        self.passes, self.empty = passes, empty
        self.delayed = []
        self.phases = Counter()
        self.cuts = Counter()
        self.intersect = self.ambiguous = 0

    def add(self, tid, start, stop, spans, phase, duration):
        events = self.passes.get(tid, ())
        i = bisect_left(events, (start,))
        matches = []
        while i < len(events) and events[i][0] <= stop:
            if events[i][1] >= start:
                matches.append(events[i])
            i += 1
        if len(matches) != 1:
            if matches:
                self.ambiguous += duration
            return
        end, begin, _, row = matches[0]
        self.delayed.append(row)
        self.phases[str(phase)] += duration
        self.intersect += sum(length(self.empty, max(begin, a), min(end, b)) for a, b in spans)
        for k, v in row.items():
            if k.endswith("_us"):
                self.cuts[k[:-3]] += sum(length(self.empty, max(stop-v*.2, a), b) for a, b in spans)

    def report(self, frames):
        events = [e for rows in self.passes.values() for e in rows]
        if not events:
            return {}
        rows = [e[-1] for e in events]
        return dict(pass_us=distribution([r["total_us"] for r in rows]),
                    distinct_frames=len({e[2] for e in events}),
                    all_ms=_mean_ms(rows, frames), all_passes=_summary(rows),
                    rebuilt=sum(r["rebuilt"] for r in rows),
                    slots=sum(r["slots"] for r in rows), same=sum(r["same"] for r in rows),
                    empty=sum(r["empty"] for r in rows),
                    all_sample_pct=_shares(rows), sample_pct=_shares(self.delayed),
                    delayed=_summary(self.delayed), delayed_ms=_mean_ms(self.delayed, frames),
                    delayed_tail_ms=round(sum(self.phases.values())/frames/1000, 6),
                    phases_ms=metrics(self.phases, frames), cut_20_ms=metrics(self.cuts, frames),
                    intersect_ms=round(self.intersect/frames/1000, 6),
                    ambiguous_ms=round(self.ambiguous/frames/1000, 6))
