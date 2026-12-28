"""Join optional Vint copy timestamps and render audit to a GPU profile.

Read-only, Python 3.10+. A copy-only mask means the only *recorded* wait
on this send was a copy wait. It does not establish the cause of the gap.
"""
import argparse
import bisect
import json
import re
from collections import Counter, defaultdict
from pathlib import Path

from captures import log_lines
from gpu_profile import clock, profile_window, metrics, percentile, read, split_gap
from task_profile import merged, length


CLASSES = ("heap", "object", "taken", "pieces")
STATES = ("no pipeline", "ready", "unresolved", "refused", "translation", "left out")
COMMANDS = ("skip", "builder", "dispatch pipeline", "dispatch bind", "mesh", "draw",
            "indexed", "unknown", "invalid signature")


def render_audit(records, lo, hi, frames, log=()):
    """Time-window counts of successful FSR calls, distinct frames and missed work."""
    calls = [r for r in records.get("V", []) if lo < r[0] <= hi]
    misses = [r for r in records.get("E", []) if lo < r[0] <= hi]
    dimensions, commands, states, keys = Counter(), Counter(), Counter(), Counter()
    for _, _, w, h, u, v, _, _ in calls:
        dimensions[f"{w}x{h}->{u}x{v}"] += 1
    excluded = {m[1] for line in log if (m := re.search(r"pipeline: left out.*?pipeline=([0-9a-f]{32})", line))}
    for _, _, kind, state, high, low in misses:
        name = f"indirect {kind-16}" if kind >= 16 else COMMANDS[kind]
        commands[name] += 1
        states[STATES[state]] += 1
        keys[f"{high:016x}{low:016x}"] += 1
    return dict(presents=frames, evaluations=len(calls), dimensions=dimensions,
                unique_frames=len({r[1] for r in calls}), resets=sum(bool(r[7]) for r in calls),
                generation_counts=Counter(r[6] for r in calls),
                missed=len(misses), frames_with_misses=len({r[1] for r in misses}),
                commands=commands, states=states, keys=keys,
                also_logged_left_out=sum(c for key, c in keys.items() if key in excluded))


def pipeline_audit(events, lo, hi, n):
    """CPU intervals in the non-ready pipeline path. Concurrent waits can overlap."""
    by_type = defaultdict(Counter)
    ready = {"compute": set(), "quad": set()}
    spans, longest = [], []
    for stop, frame, us, kind, quad, state, high, low in events:
        start = stop-us
        if stop <= lo or start >= hi:
            continue
        if not (0 <= kind < 3 and quad in (0, 1) and 0 <= state < len(STATES)):
            raise ValueError("invalid pipeline audit")
        name = ("compute", "graphics", "mesh")[kind] + (" quad" if quad else "")
        clipped = min(hi, stop)-max(lo, start)
        spans.append((start, stop))
        bucket = by_type[name]
        bucket.update(calls=1, cpu_us=clipped, over_8ms=int(us > 8000), unresolved=int(state == 2))
        bucket["max_us"] = max(bucket["max_us"], us)
        key = f"{high:016x}{low:016x}"
        longest.append(dict(from_ms=(start-lo)/1000, frame=frame, us=us, kind=name,
                            status=STATES[state], key=key))
        # Do not train on clipped, failed or partial waits. Keep the complete
        # variant key from the trace, not a guess based on the target set.
        if (lo <= start and stop <= hi and us >= 50_000 and STATES[state] == "ready"
                and 0 <= high < 2**64 and 0 <= low < 2**64 and (high or low)):
            if kind == 0 and not quad:
                ready["compute"].add(key)
            elif kind != 0 and quad:
                ready["quad"].add(key)
    return dict(by_type=dict(by_type), wall_ms_per_present=union_us(spans, lo, hi)/1e3/n,
                ready_50ms={name: sorted(keys) for name, keys in ready.items()},
                longest=sorted(longest, key=lambda row: -row["us"])[:20])


def upload_audit(writes, locks, lo, hi, frames, late=()):
    """Owned staging writes by read path and lock site, in ms per present.

    O is timestamped when writing finishes. W belongs to the submission
    taking the batch. A transfer can straddle the edge of a flight.
    """
    sources = ("view", "guard", None, None, "kernel_other", "kernel_remap",
               "kernel_retry", "committed", "no_read")
    objects = ("taken", "object", "readback", "readback_object")
    causes = ("first", "written", "readback")
    reasons = ("first_with_map", "existing", "submit")
    paths, roles, sizes, threads = (defaultdict(Counter) for _ in range(4))
    waits = defaultdict(Counter)
    periods = []
    late = merged(late)
    for end, tid, ns, size, local, how, role, why in writes:
        if not (lo < end <= hi):
            continue
        if (not 0 <= how < len(sources) or not sources[how] or not 0 <= role < len(objects)
                or not 0 <= why < len(causes) or local not in (0, 1) or min(ns, size) < 0):
            raise ValueError("invalid owned upload")
        start = end - ns / 1000
        periods.append((start, end))
        clipped = max(0, end - max(start, lo))
        unsent = length(late, max(start, lo), end)
        bucket = ("small" if size < 65536 else "medium" if size < 1048576 else "large")
        for row in (paths[sources[how]], roles[objects[role] + "/" + causes[why]],
                    sizes[bucket], threads[str(tid)]):
            row.update(writes=1, bytes=size, cpu_us=clipped, unsent_us=unsent)
    for end, _, *pairs in locks:
        if not lo < end <= hi:
            continue
        for i, reason in enumerate(reasons):
            count, ns = pairs[i*2:i*2+2]
            if min(count, ns) < 0 or (not count and ns):
                raise ValueError("invalid upload lock observation")
            waits[reason].update(calls=count, acquisition_us=ns/1000)

    def summarize(table):
        return {k: {name.removesuffix("_us") + ("_ms" if name.endswith("_us") else ""):
                    round(x / frames / (1000 if name.endswith("_us") else 1), 6)
                    for name, x in row.items()} for k, row in sorted(
                        table.items(), key=lambda item: -item[1]["cpu_us"])}

    return dict(by_source=summarize(paths), by_role=summarize(roles), by_size=summarize(sizes),
                threads=summarize(threads), locks=summarize(waits),
                union_ms=round(union_us(periods, lo, hi)/1000/frames, 6))


def upload_changes(records, lo, hi, frames):
    """Per present for sampled CPU objects. Misses cost a full transfer."""
    totals = defaultdict(Counter)
    for end, size, hit, dirty, span, runs in records:
        if not lo < end <= hi:
            continue
        if (hit not in (0, 1) or size <= 0 or not 0 <= dirty <= span <= size
                or runs < 0 or bool(dirty) != bool(runs) or bool(dirty) != bool(span)
                or (not hit and (dirty, span, runs) != (size, size, 1))):
            raise ValueError("invalid upload comparison")
        for group in ("all", str(size)):
            totals[group].update(writes=1, bytes=size, matched=hit, identical=int(not dirty),
                                 dirty_bytes=dirty, span_bytes=span, regions=runs)
    return {key: {unit: round(v / frames, 6) for unit, v in row.items()}
            for key, row in sorted(totals.items(), key=lambda item: -item[1]["bytes"])}


def table_audit(rows, lo, hi, frames):
    """Per present. Failed groups must use the complete shader fallback."""
    totals = Counter()
    for end, words, shifts, active in rows:
        if not lo < end <= hi:
            continue
        if not 0 <= shifts <= words <= 12 or words == 0 or active not in (0, 1):
            raise ValueError("invalid promoted table observation")
        totals.update(binds=1, direct=active, fallback=1-active,
                      words=words, shifts=shifts, direct_shifts=active*shifts)
    return {unit: round(v/frames, 6) for unit, v in totals.items()}


def upload_watch(rows, comparisons, lo, hi, frames):
    """Kernel proposals versus independent full reads. Count errors exactly."""
    remaining = Counter((t, size) for t, size, *_ in comparisons if lo < t <= hi)
    totals = Counter()
    for end, size, proposed, staged, watched, seen, missed, ok in rows:
        if not lo < end <= hi:
            continue
        remaining[end, size] -= 1
        if (remaining[end, size] < 0
                or any(v not in (0, 1) for v in (watched, seen, missed, ok))
                or not 0 < proposed <= staged <= size or staged not in (proposed, size)
                or (not (watched and seen) and proposed != size)
                or (missed and (not ok or proposed == size))
                or ((missed or not ok) and staged != size)):
            raise ValueError("invalid write-watch observation")
        totals.update(writes=1, unavailable=1-watched, fresh=watched*(1-seen),
                      tracked=watched*seen, proposed_bytes=proposed,
                      staged_bytes=staged, bytes=size, shortened=int(staged < size),
                      misses=missed, read_failures=1-ok)
    if any(remaining.values()):
        raise ValueError("incomplete write-watch observations")
    return dict(misses=totals.pop("misses", 0), read_failures=totals.pop("read_failures", 0),
                per_present={k: round(v/frames, 6) for k, v in totals.items()})


def unsent_windows(sends, samples, lists, lo, hi):
    """Pre-send portion only, using the normal graphics clock split."""
    wall, _, error = clock(samples[0])
    if error is None or error > 50:
        raise ValueError("bad graphics clock for uploads")
    reach, prior = None, None
    for start, end, sid, _ in sorted(lists[0], key=lambda row: row[0]):
        a, b = wall(start), wall(end)
        if reach is not None and reach < a and reach < hi and a > lo:
            left, right = max(reach, lo), min(a, hi)
            tick, _, mask, _ = sends.get((0, sid), (0, 0, 0, 0))
            parts = split_gap(left, right, wall(tick) if tick else None,
                              bool(sid and sid == prior), mask)
            if parts.get("unsent", 0) > 0:
                yield left, left + parts["unsent"]
        if a >= hi:
            break
        if reach is None or b >= reach:
            reach, prior = b, sid


def class_name(mask):
    return "+".join(n for i, n in enumerate(CLASSES) if mask & (1 << i)) or "empty"


def union_us(intervals, left, right):
    """Union length of the supplied intervals clipped to the gap."""
    cursor = left
    total = 0
    for a, b in sorted(intervals):
        if a >= right:
            break
        total += max(0, min(b, right) - max(cursor, a))
        cursor = max(b, cursor)
    return total


def partition(left, right, current, prior):
    """Include earlier outstanding copies without double counting the current ones."""
    if not current:
        return {"missing": right - left}
    first = min(a for a, _ in current)
    last = max(b for _, b in current)
    start, end = (min(right, max(left, t)) for t in (first, last))
    active = union_us(current, left, right)
    earlier = union_us(prior, left, start)
    return {"before": start-left-earlier, "prior": earlier, "marked": active,
            "between": end-start-active, "after": right-end}


def packets(records, wall, lo, hi):
    """A signal may cover several submissions, each with multiple lists."""
    meta, seen = {}, set()
    windows, masks, launched = defaultdict(list), defaultdict(int), {}
    expected, observed, totals = Counter(), Counter(), defaultdict(Counter)
    for batch, _, fence, lists, send in records["T"]:
        if batch in meta or lists < 1 or fence < 1:
            raise ValueError("invalid copy batch")
        meta[batch] = (fence, lists, send)
        expected[fence] += lists
        launched[fence] = min(send, launched.get(fence, send))
    for batch, ordinal, fence, mask, copies, size, t0, t1 in records["D"]:
        if (batch, ordinal) in seen or batch not in meta:
            raise ValueError("duplicate or unknown copy list")
        seen.add((batch, ordinal))
        value, lists, send = meta[batch]
        if value != fence or not 0 <= ordinal < lists or mask & ~15 or t1 < t0 or not t0:
            raise ValueError("invalid copy list")
        a, b = wall(t0), wall(t1)
        observed[fence] += 1
        windows[fence].append((a, b))
        masks[fence] |= mask
        if lo < a <= hi:
            if a + 50 < send:
                raise ValueError("copy list precedes its submission")
            totals[class_name(mask)].update(lists=1, regions=copies, bytes=size, us=b-a)
    incomplete = set(expected-observed)
    for fence in incomplete:
        if lo <= launched[fence] <= hi:
            raise ValueError("incomplete copy batch inside flight")
        windows.pop(fence, None)
    return windows, masks, totals, launched


def graphics_gaps(batch, sends, wall, labels, lo, hi):
    """Mirror the graphics coverage and send boundaries in gpu_profile.analyze."""
    reach, prev = None, None
    for t0, t1, sid, data in sorted(batch, key=lambda r: r[0]):
        a, b = wall(t0), wall(t1)
        if reach is not None and reach >= hi:
            break
        left, right = max(lo, reach if reach is not None else a), min(a, hi)
        if left < right:
            tick, _, mask, value = sends.get((0, sid), (0, 0, 0, 0))
            sent = wall(tick) if tick else None
            parts = split_gap(left, right, sent, bool(sid and sid == prev), mask)
            width = parts.get("copy", 0)
            if width:
                scope, name = labels[int(data.split(b":", 1)[0])]
                target = scope if scope != "(unscoped)" else name
                yield right-width, right, value, target
        if reach is None or b >= reach:
            reach, prev = b, sid


def report(folder):
    path, lo, hi, frames = profile_window(folder)
    records = {}
    sends, fences, labels, _, samples, lists, _ = read(path, lo, hi, records)
    # Old flights redirected stderr to run.log.err. house_run.py writes err.log.
    log = next((p for p in (folder/"err.log", folder/"run.log.err") if p.is_file()), None)
    result = {"render": render_audit(records, lo, hi, len(frames), log_lines(log) if log else ())}
    routed = defaultdict(Counter)
    for at, _, mask, count, size in records.get("U", []):
        if lo < at <= hi:
            routed[class_name(mask)].update(batches=1, regions=count, bytes=size)
    result["graphics_routes"] = dict(routed)
    if "P" in records:
        result["pipeline"] = pipeline_audit(records["P"], lo, hi, len(frames))
    if "B" in records:
        if "O" not in records:
            raise ValueError("missing owned upload observations")
        result["changed_per_present"] = upload_changes(records["B"], lo, hi, len(frames))
    if "J" in records:
        result["tables_per_present"] = table_audit(records["J"], lo, hi, len(frames))
    if "Q" in records:
        result["watch"] = upload_watch(records["Q"], records.get("B", []), lo, hi, len(frames))
    if "O" in records or "W" in records:
        if not all(k in records for k in ("A", "O", "W")):
            raise ValueError("incomplete owned upload report")
        late = list(unsent_windows(sends, samples, lists, lo, hi))
        result["owned"] = upload_audit(records["O"], records["W"], lo, hi, len(frames), late)
        result["owned"]["unsent_ms"] = sum(b-a for a, b in late) / len(frames) / 1000
    if "A" in records:
        writes = [r for r in records["A"] if lo < r[0] <= hi]
        result["staging_per_present"] = {
            name: {unit: sum(r[col + i] for r in writes) / len(frames)
                   for i, unit in enumerate(("writes", "bytes", "cpu_ns"))}
            for name, col in (("local", 2), ("system", 5))}
    if not any(k in records for k in ("T", "K", "D")):
        result["copy"] = None
        return result
    if not all(k in records for k in ("T", "K", "D")):
        raise ValueError("partial copy probe")
    n = len(frames)
    gw, _, ge = clock(samples[0])
    cw, _, ce = clock(records["K"])
    if max(ce, ge) > 50:
        raise ValueError(f"clock residual p99 too large (copy {ce}, graphics {ge})")
    if min(gw(r[0]) for r in lists[0]) > lo or max(gw(r[1]) for r in lists[0]) < hi:
        raise ValueError("incomplete graphics timeline")
    windows, masks, totals, launched = packets(records, cw, lo, hi)
    spans = sorted((b, a, v) for v, w in windows.items() for a, b in w)
    longest = max(b-a for b, a, _ in spans)
    reverse = defaultdict(list)
    for q, _, at in records.get("R", []):
        reverse[q].append(at)
    all_sends = sorted((at, v) for v, at in launched.items())
    # Use only reverse waits between the previous fence's last packet and this
    # fence's last packet. No inference that a particular resource was consumed.
    last = {}
    for _, _, v, _, at in records["T"]:
        last[v] = max(at, last.get(v, at))
    by_reverse = {}
    for q in reverse:
        reverse[q].sort()
    for at, v in all_sends:
        found = [str(q) for q, times in sorted(reverse.items())
                 if bisect.bisect_right(times, last[v]) > bisect.bisect_right(times, last.get(v-1, 0))]
        by_reverse[v] = "+".join(found) or "none"
    gap, counts = Counter(), Counter()
    grouped = {s: defaultdict(Counter) for s in ("class", "destination", "reverse")}
    delays, late, observer_diffs = [], 0, []
    for left, right, value, target in graphics_gaps(lists[0], sends, gw, labels, lo, hi):
        current = windows.get(value, [])
        i, j = bisect.bisect_left(spans, (left,)), bisect.bisect_right(spans, (right+longest, float("inf")))
        prior = [(a, b) for b, a, f in spans[i:j] if f < value and a < right]
        parts = partition(left, right, current, prior)
        gap.update(parts)
        name = class_name(masks[value]) if current else "missing"
        counts[name] += 1
        for field, group in (("class", name), ("destination", target), ("reverse", by_reverse.get(value, "?"))):
            grouped[field][group].update(parts)
        if current:
            end = max(b for _, b in current)
            delays.append(right-end)
            late += int(end > right+50)
            obs = fences.get((0, value))
            if obs and obs[2]:
                observer_diffs.append(obs[2]-end)
    def summary(seq):
        return [percentile(seq, p) for p in (.01, .5, .95, .99)]
    result["copy"] = dict(
        calibration_p99_us={"copy": ce, "graphics": ge}, gaps=sum(counts.values()),
        parts_ms=metrics(gap, n), gaps_by_class=counts, end_after_consumer_50us=late,
        graphics_minus_end_us=summary(delays), observed_minus_end_us=summary(observer_diffs),
        by_group_ms={k: {s: metrics(v, n) for s, v in groups.items()} for k, groups in grouped.items()},
        per_present={name: {k: v/n for k, v in totals[name].items()} for name in totals})
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    print(json.dumps(report(args.folder), indent=2))
