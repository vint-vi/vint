"""Join Vint's opt-in producer sidecar with a graphics trace.

A prefix is the part of a pre-send gap before the sender's first timed
submission stage. The list-readiness and wait tables describe the SAME
prefixes. A last close does not prove that the rest of the inputs are ready.
Use ordinary gpu_profile.py checks first. Python 3.10+, standard library.
"""
import argparse
from bisect import bisect_left, bisect_right
from collections import Counter, defaultdict
from collections.abc import Callable
from dataclasses import dataclass, field
import json
from pathlib import Path

from gpu_profile import clock, profile_window, metrics, percentile, read, split_gap
from sync_profile import SYNC, partition
from task_profile import Tasks


@dataclass(slots=True)
class Call:
    at: int
    tid: int
    count: int
    cycles: int
    prior_exit: int
    prior_cycles: int
    members: int = 0
    unknown: int = 0
    repeated: int = 0
    last_close: int = 0
    closer: int = 0
    end: int = 0
    end_cycles: int = 0
    released: int = 0
    last_reset: int = 0
    # Per-thread latest distinct member. A list can close on a different
    # thread to its reset. Never subtract clocks across such a handoff.
    closes: dict = field(default_factory=dict)
    # Retain all members only for the optional per-thread budget.
    windows: list | None = None

    @property
    def valid(self):
        return (self.count > 0 and self.members == self.count and not self.unknown
                and 0 < self.last_close <= self.at and self.end >= self.at)


@dataclass
class Producers:
    calls: dict = field(default_factory=dict)
    sends: dict = field(default_factory=dict)
    waits: dict = field(default_factory=lambda: defaultdict(list))
    fences: list = field(default_factory=list)
    recordings: dict = field(default_factory=lambda: defaultdict(list))
    breakdowns: dict = field(default_factory=dict)
    heap: dict = field(default_factory=lambda: defaultdict(list))
    counts: Counter = field(default_factory=Counter)
    tasks: Tasks = field(default_factory=Tasks)
    # Detailed list window -> preceding time and thread cycles from C to R.
    pre_reset: dict = field(default_factory=dict)


_HEAP_TAGS = tuple(f"K{i:X}".encode() for i in range(11))
_HEAP_FIELDS = ("total_us", "logs_us", "collect_us", "watch_us", "slots_us", "publish_us",
                "entries", "changes", "written", "released", "watched", "full", "slots",
                "same", "owned", "unowned", "take_ticks", "mirror_ticks", "lookup_ticks",
                "put_ticks", "rebuilt", "empty")


def _heap_row(data, pending, t, tid, tag, key, value, detail, lo, hi):
    stop, frame, fields = pending.setdefault(tid, (t, key, []))
    if ((stop, frame) != (t, key) or tag != _HEAP_TAGS[len(fields)//2]
            or min(value, detail) < 0):
        raise ValueError("mispaired heap pass")
    fields.extend((value, detail))
    if tag != _HEAP_TAGS[-1]:
        return
    del pending[tid]
    row = dict(zip(_HEAP_FIELDS, fields, strict=True))
    row["refresh_us"] = row["total_us"] - sum(row[k] for k in
                                              ("logs_us", "collect_us", "slots_us", "publish_us"))
    if (row["refresh_us"] < 0 or row["watch_us"] > row["collect_us"]
            or row["same"]+row["empty"] > row["slots"] or row["rebuilt"] > 1
            or row["full"] > row["slots"]):
        raise ValueError("invalid heap counters")
    start = stop-row["total_us"]
    if lo <= start <= stop <= hi:
        data.heap[tid].append((stop, start, frame, row))


def sidecar(path, lo, hi, *, bound_unpaired=False, members=False):
    """Resolve list identities in channel order. A reset invalidates the prior close."""
    data = Producers(tasks=Tasks(bound_unpaired=bound_unpaired))
    closed, previous, opened, pending, extra = {}, {}, {}, {}, {}
    heap_pending, prior_close = {}, {}
    beats = []
    with path.open("rb") as f:
        if next(f).strip() != b"vint-producer-v1":
            raise ValueError("unknown producer version")
        for line in f:
            if not line.endswith(b"\n"):
                break
            ts, thread, k, a, b, c = line.split(b"\t")
            t, tid, key, value, detail = int(ts), int(thread), int(a), int(b), int(c)
            if k == b"H":
                if key:
                    raise ValueError("lost producer records")
                beats.append(t)
                continue
            if lo < t <= hi:
                data.counts[k.decode("ascii")] += 1
            if k.startswith(b"K") or tid in heap_pending:
                if tid in extra or tid in pending:
                    raise ValueError("heap row within recording detail")
                _heap_row(data, heap_pending, t, tid, k, key, value, detail, lo, hi)
                continue
            if k in (b"D0", b"D1", b"D2", b"D3", b"D4", b"D5"):
                stop, tag, fields = extra.setdefault(tid, (t, key, []))
                if ((stop, tag) != (t, key) or tid in pending or min(value, detail) < 0
                        or len(fields) != 2*int(k[1:])):
                    raise ValueError("mispaired recording breakdown")
                fields.extend((value, detail))
                continue
            if tid in extra and (extra[tid][:2] != (t, key) or len(extra[tid][2]) != 12
                                 or k not in (b"D", b"C")):
                raise ValueError("incomplete recording breakdown")
            if k == b"D":
                if tid in pending:
                    raise ValueError("duplicate recording detail")
                pending[tid] = (t, key, value, detail)
                continue
            stamp = pending.pop(tid, None)
            if stamp and (k not in (b"R", b"C") or stamp[:2] != (t, key)):
                raise ValueError("mispaired recording detail")
            if k == b"R":
                closed.pop(key, None)
                # Only the next reset on this thread can use this close.
                # Preserve channel order even for unsubmitted or nested lists.
                opened[key] = t, tid, value, detail, stamp, prior_close.pop(tid, None)
            elif k == b"C":
                if members:
                    prior_close[tid] = t, value
                began, creator, counter, cpu, reset, prior = opened.pop(key, (0, 0, 0, 0, None, None))
                if creator != tid or began > t:
                    began = 0
                if began and t >= lo and began < hi:
                    data.recordings[tid].append((t, began))
                elapsed = value-counter if began and 0 < counter <= value else None
                fraction = None
                if began and stamp and reset:
                    window = stamp[2]-reset[2]
                    body = stamp[3]-reset[3]
                    if window > 0 and 0 <= body <= window:
                        fraction = body/window
                    elif lo < t <= hi:
                        data.counts["invalid_detail_delta"] += 1
                if tid in extra:
                    _, _, fields = extra.pop(tid)
                    if (not began or not stamp or not reset or fields[0] != began
                            or t-began < 500 or fields[1] > 257 or fields[2] == 0):
                        raise ValueError("invalid recording breakdown")
                    if fraction is not None and t >= lo and began < hi:
                        key_window = (tid, began, t)
                        if key_window in data.breakdowns:
                            raise ValueError("ambiguous recording breakdown")
                        names = ("phase", "calls", "lock_us", "binds", "bind_us",
                                 "header_us", "roots_us", "stages", "tables_us", "build_us", "work_us")
                        scale = (t-began)/window
                        values = {k: v*scale if k.endswith("_us") else v
                                  for k, v in zip(names, fields[1:], strict=True)}
                        data.breakdowns[key_window] = dict(values, callback_us=body*scale)
                        if (prior and lo <= prior[0] < began and t <= hi
                                and 0 < prior[1] < counter <= value):
                            data.pre_reset[key_window] = began-prior[0], counter-prior[1]
                closed[key] = [t, tid, False, began, elapsed, cpu, detail, fraction]
                if members:
                    closed[key].extend((reset[2:] if reset and began else None,
                                        stamp[2:] if stamp else None))
            elif k == b"Q":
                if key in data.calls:
                    raise ValueError("duplicate execute")
                data.calls[key] = Call(t, tid, value, detail, *previous.get(tid, (0, 0)))
                if members:
                    data.calls[key].windows = []
            elif k == b"M":
                call = data.calls[key]
                if tid != call.tid or detail != call.members or detail >= call.count:
                    raise ValueError("invalid member order")
                call.members += 1
                stamp = closed.get(value)
                if not stamp or stamp[0] > call.at:
                    call.unknown += 1
                else:
                    if stamp[0] >= call.last_close:
                        call.last_close, call.closer = stamp[:2]
                        call.last_reset = stamp[3]
                    call.repeated += int(stamp[2])
                    if stamp[0] >= call.closes.get(stamp[1], (0,))[0]:
                        call.closes[stamp[1]] = (stamp[0], *stamp[3:8])
                    if members:
                        call.windows.append((stamp[1], detail, stamp[3], stamp[0], *stamp[8:]))
                    stamp[2] = True
            elif k == b"X":
                call = data.calls[key]
                if call.tid != tid or call.members != call.count or call.end:
                    raise ValueError("invalid execute end")
                call.end, call.end_cycles = t, detail
                previous[tid] = t, detail
            elif k == b"B":
                if (detail, value) in data.sends:
                    raise ValueError("duplicate send")
                data.sends[detail, value] = key, t, tid
            elif k == b"L":
                if key:
                    data.calls[key].released += 1
            elif k == b"W" or k == b"P":
                if t >= lo and t-detail < hi:
                    data.waits[tid].append((t, t-detail, "wait" if k == b"W" else "sleep", key))
            elif k == b"F":
                data.fences.append(t)
            elif k in (b"J", b"j", b"I"):
                data.tasks.accept(k, t, tid, key, value, detail)
            elif k != b"S":
                raise ValueError(f"bad producer event {k!r}")
    if any(start <= hi for start, *_ in pending.values()):
        raise ValueError("unpaired recording detail")
    if any(start <= hi for start, *_ in extra.values()):
        raise ValueError("unpaired recording breakdown")
    if any(t <= hi for t, *_ in heap_pending.values()):
        raise ValueError("incomplete heap pass")
    for rows in data.heap.values():
        rows.sort(key=lambda r: r[0])
    if not beats or min(beats) > lo or max(beats) <= hi:
        raise ValueError("missing producer pre-roll or post-roll")
    data.fences.sort()
    for spans in data.waits.values():
        spans.sort()
    for tid, spans in data.recordings.items():
        data.recordings[tid] = merge_recordings(spans)
    return data


def merge_recordings(spans):
    """Union of same-thread reset-to-close windows, including nested lists."""
    out = []
    for stop, start in sorted(spans, key=lambda v: v[1]):
        if out and out[-1][0] >= start:
            out[-1] = max(out[-1][0], stop), out[-1][1]
        else:
            out.append((stop, start))
    return out


def overlap(spans, start, end):
    i = bisect_left(spans, (start,))
    total = 0
    while i < len(spans) and spans[i][1] < end:
        b, a = spans[i]
        total += max(0, min(b, end) - max(a, start))
        i += 1
    return total


def clipped_waits(spans, start, end):
    """Count each microsecond of the *sender's* CPU calls once."""
    parts = Counter()
    ids = Counter()
    i = bisect_left(spans, (start,))
    pos = start
    while i < len(spans) and pos < end:
        stop, begin, kind, key = spans[i]
        if begin >= end:
            break
        delta = max(0, min(stop, end)-max(begin, pos))
        parts[kind] += delta
        if kind == "wait":
            ids[key] += delta
        pos = max(pos, stop)
        i += 1
    parts["outside"] = max(0, end-start-sum(parts.values()))
    return parts, ids


def distribution(values):
    return {"n": len(values), **{name: round(percentile(values, p), 3) if values else None
                                 for name, p in (("p50", .5), ("p95", .95), ("p99", .99))}}


def concurrent_recordings(data, left, right, closer):
    """Other open-list threads during the final closer's single-object waits.

    Windows can include stalls or work for other submissions. This is an
    upper bound on simultaneous list recording, not a running CPU count.
    """
    events = Counter()
    events[left] = events[right] = 0
    for tid, spans in data.recordings.items():
        if tid == closer:
            continue
        i = bisect_left(spans, (left,))
        while i < len(spans) and spans[i][1] < right:
            b, a = spans[i]
            events[max(left, a)] += 1
            events[min(right, b)] -= 1
            i += 1
    prev, open_threads = left, 0
    counts = Counter()
    for t, delta in sorted(events.items()):
        if t > prev:
            wait, _ = clipped_waits(data.waits[closer], prev, t)
            counts[str(open_threads)] += wait["wait"]
        open_threads += delta
        prev = t
    if open_threads:
        raise ValueError("unbalanced recording windows")
    return counts


def peer_tail(call, left, right, parts, tids, counts, rates, waits, activity, shares):
    """Partition an idle prefix by when the actual member threads finish.

    Exclude the final closer and the sender from the peer set. A later
    close order need not imply a serial dependency or continuous work.
    """
    if right <= left:
        return
    if call.repeated:
        parts["repeat"] += right-left
        return
    peers = sorted((stamp[0], tid) for tid, stamp in call.closes.items()
                   if tid != call.closer and tid != call.tid)
    if not peers:
        parts["no_peer"] += right-left
        return
    final = max(left, min(right, call.last_close))
    when, tid = peers[-1]
    last = max(left, min(final, when))
    prev = max(left, min(last, peers[-2][0])) if len(peers) > 1 else left
    parts["closed"] += right-final
    parts["last_closer"] += final-last
    if len(peers) > 1:
        parts["before_penultimate_peer"] += prev-left
        parts["last_peer"] += last-prev
    else:
        parts["only_peer"] += last-left
    if last <= prev:
        return
    tids[str(tid)] += last-prev
    counts["last"] += 1
    _, began, ticks, cpu, end_cpu, share = call.closes[tid]
    if share is not None:
        shares.append(share)
    if not began:
        activity["unknown_reset"] += last-prev
    else:
        split = min(last, max(began, prev))
        for key, a, b in (("before_reset", prev, split), ("open", split, last)):
            if b <= a:
                continue
            fields, _ = clipped_waits(waits.get(tid, ()), a, b)
            for mode, duration in fields.items():
                if duration:
                    activity[key if mode == "outside" else key+"_"+mode] += duration
    if began and when > began and ticks is not None:
        rates.append(ticks/(when-began))
        if cpu and end_cpu:
            counts["same_processor" if cpu == end_cpu else "changed_processor"] += 1


def describe(prefixes, data, n):
    duration, readiness, blocking, caller, fences = (Counter() for _ in range(5))
    handles, between_rates, active_rates, close_lead, widths, counts = Counter(), [], [], [], [], Counter()
    long = []
    windows, closers, closer_waits, last_reset, list_counts = Counter(), Counter(), Counter(), Counter(), Counter()
    concurrency, closing_handles = Counter(), Counter()
    peers, peer_ids, peer_counts, rates = Counter(), Counter(), Counter(), []
    peer_activity = Counter()
    shares = []
    for left, right, tid, serial, next_label in prefixes:
        us = right-left
        widths.append(us)
        duration[next_label] += us
        parts, ids = clipped_waits(data.waits[tid], left, right)
        blocking.update(parts)
        handles.update(ids)
        i = bisect_right(data.fences, left)
        if i < len(data.fences) and data.fences[i] < right:
            fences["any_reach_inside"] += us
        else:
            fences["none_inside"] += us
        call = data.calls.get(serial)
        if not call:
            readiness["outside_execute"] += us
            continue
        if call.tid != tid:
            raise ValueError("thread mismatch")
        before = max(0, min(right, call.at)-left)
        readiness["after_entry"] += us-before
        if not call.valid:
            readiness["unmatched"] += before
        else:
            recording = max(0, min(left+before, call.last_close)-left)
            peer_tail(call, left, left+before, peers, peer_ids, peer_counts, rates,
                      data.waits, peer_activity, shares)
            readiness["before_last_close"] += recording
            readiness["closed_before_entry"] += before-recording
            caller["sender" if call.closer == tid else "other"] += before
            counts["valid"] += 1
            counts["contains_repeat"] += int(bool(call.repeated))
            counts["with_held_release"] += int(bool(call.released))
            close_lead.append(call.at-call.last_close)
            closers[str(call.closer)] += before
            list_counts[str(call.count)] += before
            busy = overlap(data.recordings[call.closer], left, left+before)
            windows["same_thread_open"] += busy
            windows["no_observed_open"] += before-busy
            waits, ids = clipped_waits(data.waits[call.closer], left, left+before)
            closer_waits.update(waits)
            closing_handles.update(ids)
            if waits["wait"]:
                concurrency.update(concurrent_recordings(data, left, left+before, call.closer))
            if call.last_reset and not call.repeated:
                until = max(0, min(left+before, call.last_reset)-left)
                last_reset["before_reset"] += until
                last_reset["reset_to_close"] += recording-until
                last_reset["closed"] += before-recording
            else:
                last_reset["unknown_or_repeat"] += before
        if (call.prior_exit and call.prior_exit <= left and call.at > call.prior_exit
                and call.cycles >= call.prior_cycles > 0):
            between_rates.append((call.cycles-call.prior_cycles)/(call.at-call.prior_exit))
        if call.end > call.at and call.end_cycles >= call.cycles > 0:
            active_rates.append((call.end_cycles-call.cycles)/(call.end-call.at))
        if us >= 1000:
            long.append(dict(at_us=left, length_us=us, serial=serial, next=next_label,
                             closed_us=call.last_close if call.valid else None, entry_us=call.at,
                             lists=call.count, unknown=call.unknown, repeats=call.repeated, waits_us=parts,
                             closer=call.closer, last_reset_us=call.last_reset))
    total = sum(widths)
    if abs(sum(peers.values()) - readiness.get("before_last_close", 0)
           - readiness.get("closed_before_entry", 0)) > 1:
        raise ValueError("peer close times disagree with matched prefixes")
    if abs(sum(peer_activity.values()) - sum(peer_ids.values())) > 1:
        raise ValueError("peer activity disagrees with peer tail")
    if abs(sum(concurrency.values()) - closer_waits["wait"]) > 1:
        raise ValueError("concurrent window discrepancy")
    for counter in (readiness, blocking, fences):
        if abs(sum(counter.values()) - total) > 1:
            raise ValueError("partition discrepancy")
    return dict(ms_per_frame=round(total/n/1000, 6), widths_us=distribution(widths),
                readiness_ms=metrics(readiness, n), sender_wait_ms=metrics(blocking, n),
                paired_close_ms=metrics(peers, n), last_peer_ids_ms=metrics(peer_ids, n),
                last_peer_counts=peer_counts, last_peer_cycles_per_us=distribution(rates),
                last_peer_activity_ms=metrics(peer_activity, n),
                last_peer_state_share=distribution(shares),
                largest_wait_handles_ms=[round(x/n/1000, 6) for _, x in handles.most_common(4)],
                fence_coincidence_ms=metrics(fences, n), last_closer_ms=metrics(caller, n),
                matched_counts=counts, close_to_entry_us=distribution(close_lead),
                closer_ids_ms=metrics(closers, n), list_counts_ms=metrics(list_counts, n),
                closer_wait_ms=metrics(closer_waits, n), closer_open_ms=metrics(windows, n),
                closer_wait_other_open_ms=metrics(concurrency, n),
                largest_closer_handles_ms=[round(x/n/1000, 6) for _, x in closing_handles.most_common(8)],
                last_list_ms=metrics(last_reset, n),
                next_ms=metrics(duration, n), between_calls_cycles_per_us=distribution(between_rates),
                inside_calls_cycles_per_us=distribution(active_rates),
                worst=sorted(long, key=lambda p: -p["length_us"])[:15])


@dataclass
class GraphicsTrace:
    data: Producers
    batch: list
    sends: dict
    labels: dict
    stages: dict
    wall: Callable[[int], float]
    lo: int
    hi: int
    frames: int
    error: float


def graphics_trace(folder, *, bound_unpaired=False, extended=None, members=False):
    """Read once for matching the same producer events to different clock bounds."""
    path, lo, hi, frames = profile_window(folder)
    data = sidecar(path.with_name(path.name.replace("gpu-", "producer-")), lo, hi,
                   bound_unpaired=bound_unpaired, members=members)
    sends, _, labels, stages, samples, lists, _ = read(path, lo, hi, extended)
    wall, _, error = clock(samples[0])
    if error is None or error > 50:
        raise ValueError("poor clock calibration")
    batch = sorted(lists[0], key=lambda r: r[0])
    return GraphicsTrace(data, batch, sends, labels, stages, wall, lo, hi, len(frames), error)


def timeline(folder, *, bound_unpaired=False, extended=None, members=False):
    return windows(graphics_trace(folder, bound_unpaired=bound_unpaired, extended=extended,
                                  members=members))


def windows(trace, subtract_us=0, gap_parts=None):
    """Move only list timestamps. Sends, CPU events and presentation windows stay fixed."""
    data, batch, wall = trace.data, trace.batch, trace.wall
    sends, labels, stages = trace.sends, trace.labels, trace.stages
    lo, hi = trace.lo, trace.hi
    if wall(batch[0][0])-subtract_us > lo or wall(batch[-1][1])-subtract_us < hi:
        raise ValueError("incomplete graphics timeline")
    reach, prior, last = wall(batch[0][0])-subtract_us, None, None
    gaps = Counter()
    groups = {"sync": [], "other": []}
    unsent = {"sync": [], "other": []}
    for start, end, sid, labels_raw in batch:
        a, b = wall(start)-subtract_us, wall(end)-subtract_us
        left, right = max(lo, reach), min(hi, a)
        if left < right and prior is not None:
            send = sends.get((0, sid))
            if not send or not send[0] or wall(send[0]) > a+50:
                raise ValueError("missing or inverted send")
            tick, tid, mask, _ = send
            split = split_gap(left, right, wall(tick), sid == prior, mask)
            if gap_parts is not None:
                gap_parts.update(split)
            us = split.get("unsent", 0)
            if us > 0:
                if (0, sid) not in data.sends:
                    raise ValueError("missing producer send")
                serial, _, sender = data.sends[0, sid]
                if tid != sender:
                    raise ValueError("sender mismatch")
                kind = "sync" if last == SYNC else "other"
                gaps[kind] += us
                unsent[kind].append((left, left + us))
                parts = partition(stages[tid], left, left+us)
                prefix = parts["before_first"] + parts["no_stage"]
                if prefix > 0:
                    phase, name = labels[int(labels_raw.split(b":", 1)[0])]
                    dest = name if phase == "(unscoped)" else phase
                    groups[kind].append((left, left+prefix, tid, serial, dest))
        if a >= hi:
            break
        if b >= reach:
            reach, prior = b, sid
            last = labels[int(labels_raw.rsplit(b"\t", 1)[-1].split(b":", 1)[0])][1]
    return data, groups, unsent, gaps, lo, hi, trace.frames, trace.error


def report(folder, *, bound_unpaired=False):
    data, groups, unsent, gaps, lo, hi, n, error = timeline(folder, bound_unpaired=bound_unpaired)
    return dict(presents=n, calibration_p99_us=error, unsent_ms=metrics(gaps, n),
                tasks=data.tasks.describe(lo, hi, n, data.waits, unsent, groups, data.recordings),
                records=data.counts, **{k: describe(v, data, n) for k, v in groups.items()})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--bound-unpaired", action="store_true",
                        help="Exclude replaced joins and report their windows separately.")
    args = parser.parse_args()
    print(json.dumps(report(args.folder, bound_unpaired=args.bound_unpaired), indent=2))
