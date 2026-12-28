"""Summarize a VINT_GPU_PROFILE house walk or archived flight. Python 3.10+.

TSV v1. S maps a send to a clock calibration, thread, wait mask and copy value.
C is a CPU stage end and elapsed microseconds. F records the initial check,
last incomplete sample and first observed completion. R marks a reverse wait.
N assigns a scope and pipeline to a label. L holds a landed list and label:tick
durations. The list end includes a sampled readback when present. H is a
heartbeat with cumulative loss. Z carries optional copy-list and render audit
records (tools/copy_profile.py). GPU ticks and CPU microseconds are distinct.
"""
import argparse
import bisect
import csv
import json
import re
import statistics
from collections import Counter, defaultdict
from pathlib import Path

from route_report import house, presentation

STAGES = ("lock plan blocked sweep begin ask_once steps preludes flush snapshots "
          "pieces texture small_send card_before execute after sync queue join most "
          "land release present signal wait frame_wait").split()


def profile_window(folder):
    """Use the exact same indoor presentation population as the clean scorer."""
    if not any((folder / name).exists() for name in ("walk.json", "walk-start.json", "track.csv")):
        return flight(folder)
    if (folder / "fly-end.txt").exists():
        raise ValueError("mixed indoor and flight records")
    lo, hi, _ = house(folder)
    frames, = folder.glob("frames-*.csv")
    with frames.open(newline="") as f:
        records = [(int(r["unix_us"]), int(r["interval_us"])) for r in csv.DictReader(f)]
    presentation(lo, hi, records)
    ends = [(t, d) for t, d in records if lo < t <= hi]
    return frames.with_name(frames.name.replace("frames-", "gpu-")).with_suffix(".tsv"), lo, hi, ends


def flight(folder):
    log = (folder / "tp-log.txt").read_text()
    marks = re.findall(r"lap (\d+) (start|end) unix=([\d.]+)", log)
    if [m[:2] for m in marks] != [("1", "start"), ("1", "end")] or "DEATH/RESPAWN" in log:
        raise ValueError("expected one completed uninterrupted lap")
    lo, hi = [round(float(m[2]) * 1e6) for m in marks]
    frames, = folder.glob("frames-*.csv")
    with frames.open(newline="") as f:
        records = [(int(r["unix_us"]), int(r["interval_us"])) for r in csv.DictReader(f)]
    # Match the lab convention if the hook exits in a long last interval.
    nxt = next(((t, d) for t, d in records if t > hi), None)
    if nxt and nxt[1] >= 100000 and nxt[0] - hi < nxt[1] / 2:
        hi = nxt[0]
    ends = [(t, d) for t, d in records if lo < t <= hi]
    if not ends or hi <= lo:
        raise ValueError("missing presents")
    return frames.with_name(frames.name.replace("frames-", "gpu-")).with_suffix(".tsv"), lo, hi, ends


def percentile(values, p):
    return sorted(values)[int(p * (len(values) - 1))] if values else None


def clock(samples):
    """Piecewise offsets prevent accumulated drift. Reject unusable calibrations."""
    if not samples or len({s[1] for s in samples}) != 1 or samples[0][1] <= 0:
        raise ValueError("invalid GPU frequency")
    scale = 1e6 / samples[0][1]
    # Interpolate elapsed time before adding the Unix epoch. Rounding a
    # Unix-scale value twice can put the end of a short list before its start.
    origin, _, epoch, _ = samples[0]
    buckets = defaultdict(list)
    for tick, hz, a, b in samples:
        if tick and 0 <= b-a <= 100:
            offset = ((a-epoch)+(b-epoch))/2 - (tick-origin)*scale
            buckets[a // 1000000].append((tick, offset))
    if not buckets:
        raise ValueError("no bounded clock calibration")
    points = sorted((statistics.median(t for t, _ in s), statistics.median(o for _, o in s))
                    for s in buckets.values())
    ticks, offsets = zip(*points)

    def wall(t):
        i = bisect.bisect_right(ticks, t)
        elapsed = (t-origin)*scale
        if not i or i == len(ticks):
            return epoch + (elapsed + (offsets[0] if not i else offsets[-1]))
        w = (t-ticks[i-1]) / (ticks[i]-ticks[i-1])
        return epoch + (elapsed + offsets[i-1] + w*(offsets[i]-offsets[i-1]))

    errors = [abs(wall(t)-(a+b)/2) for t, _, a, b in samples if t]
    return wall, scale, percentile(errors, .99)


EXTRA_WIDTH = {b"K": 4, b"T": 5, b"D": 8, b"V": 8, b"E": 6, b"U": 5, b"P": 8,
               b"A": 8, b"O": 8, b"W": 8, b"B": 6, b"Q": 8, b"J": 4, b"G": 11, b"L": 8}


def read(path, lo, hi, extended=None, *, lighting=None):
    sends, fences, labels = {}, {}, {}
    stages, samples, lists = defaultdict(list), defaultdict(list), defaultdict(list)
    beats, reverse = [], Counter()
    with path.open("rb") as f:
        if next(f).strip() != b"vint-gpu-v1":
            raise ValueError("unknown capture schema")
        for line in f:
            if not line.endswith(b"\n"):
                break
            kind = line[:1]
            if kind == b"L":
                _, q, sid, start, end, data = line.rstrip(b"\r\n").split(b"\t", 5)
                lists[int(q)].append((int(start), int(end), int(sid), data))
            elif kind == b"N":
                _, label, scope, name = line.rstrip(b"\r\n").decode().split("\t")
                labels[int(label)] = (scope or "(unscoped)", name)
            elif kind == b"Z":
                _, code, *values = line.split(b"\t")
                if len(values) != EXTRA_WIDTH.get(code):
                    raise ValueError(f"invalid GPU extension {code!r}")
                fields = tuple(map(int, values))
                if lighting is not None and code == b"L":
                    key = fields[:3]
                    if key in lighting:
                        raise ValueError("duplicate lighting counter")
                    lighting[key] = fields[3:]
                if extended is not None:
                    extended.setdefault(code.decode("ascii"), []).append(fields)
            else:
                fields = map(int, line.split(b"\t")[1:])
                if kind == b"S":
                    q, sid, tick, hz, a, b, tid, mask, value = fields
                    sends[q, sid] = tick, tid, mask, value
                    samples[q].append((tick, hz, a, b))
                elif kind == b"C":
                    tid, stage, end, duration = fields
                    if end >= lo and end-duration < hi:
                        stages[tid].append((end, end-duration, STAGES[stage]))
                elif kind == b"F":
                    q, value, check, a, b = fields
                    fences[q, value] = check, a, b
                elif kind == b"R":
                    q, value, t = fields
                    if extended is not None:
                        extended.setdefault("R", []).append((q, value, t))
                    if lo < t <= hi:
                        reverse[q] += 1
                elif kind == b"H":
                    t, lost = fields
                    if lost:
                        raise ValueError(f"lost {lost} records")
                    beats.append(t)
                else:
                    raise ValueError(f"unknown record {kind!r}")
    if not beats or min(beats) > lo or max(beats) <= hi or not lists[0]:
        raise ValueError("missing graphics lists or post-roll")
    for s in stages.values():
        s.sort()
    return sends, fences, labels, stages, samples, lists, reverse


def cpu_overlap(stages, start, end):
    """Clip same-thread stage intervals, avoiding rounded boundary overlaps."""
    out = Counter()
    pos = start
    i = bisect.bisect_left(stages, (start,))
    while i < len(stages) and pos < end:
        b, a, name = stages[i]
        if a >= end:
            break
        out[name] += max(0, min(end, b) - max(pos, a))
        pos = max(pos, b)
        i += 1
    out["unattributed"] += max(0, end-start-sum(out.values()))
    return out


def split_gap(start, end, sent, same, mask):
    if same:
        return {"inside": end-start}
    if sent is None:
        return {"unknown": end-start}
    cut = min(end, max(sent, start))
    cause = {0: "none", 1: "copy", 2: "other", 4: "fetch"}.get(mask, "mixed")
    return {"unsent": cut-start, cause: end-cut}


def fence_split(start, end, obs):
    """Visibility windows partition only the post-send, copy-only part."""
    if not obs or not obs[2] or obs[2] < obs[1]:
        return {"unobserved": end-start}
    _, a, b = obs
    left, right = (min(end, max(start, t)) for t in (a, b))
    return {"through_incomplete": left-start, "uncertain": right-left, "after_complete": end-right}


def category(name):
    if name.startswith("draws"):
        return "draw"
    if name.startswith(("compute ", "dispatches")):
        return "dispatch"
    if name.startswith("layer:"):
        return "layer"
    if name.startswith("title:"):
        return "title"
    return "other"


def metrics(counter, frames):
    return {k: round(v/frames/1000, 6) for k, v in counter.most_common()}


def analyze(folder, *, observe=None):
    path, lo, hi, frames = profile_window(folder)
    lighting = {} if observe is not None else None
    sends, fences, labels, stages, samples, lists, reverse = read(path, lo, hi, lighting=lighting)
    n = len(frames)
    result = dict(presents=n, seconds=(hi-lo)/1e6, reverse_waits=dict(reverse), queues={})
    for q, batch in lists.items():
        wall, scale, error = clock(samples[q])
        batch.sort(key=lambda r: r[0])
        if q == 0 and (wall(batch[0][0]) > lo or wall(batch[-1][1]) < hi):
            raise ValueError("incomplete graphics timeline")
        reach, prev, last = None, None, ""
        gaps, by_fence, cpu, destinations = Counter(), Counter(), Counter(), Counter()
        before_send, after_copy, ahead, long_parts = Counter(), Counter(), Counter(), Counter()
        ticks, counts, maxima = Counter(), Counter(), Counter()
        kinds, phases, programs = Counter(), Counter(), Counter()
        long_gaps, widths, leads = [], [], []
        readback = overlap = covered = 0
        missing = timed = inverted = 0
        for t0, t1, sid, data in batch:
            a, b = wall(t0), wall(t1)
            if b < lo:
                if reach is None or b >= reach:
                    reach, prev = b, sid
                    last = labels[int(data.rsplit(b"\t", 1)[-1].split(b":", 1)[0])][1]
                continue
            if a > hi and reach is not None and reach >= hi:
                break
            send = sends.get((q, sid))
            sent = wall(send[0]) if send and send[0] else None
            tid, mask, value = send[1:] if send else (0, 0, 0)
            left = max(lo, reach if reach is not None else a)
            right = min(a, hi)
            if left < right:
                parts = split_gap(left, right, sent, bool(sid and sid == prev), mask)
                gaps.update(parts)
                first = int(data.split(b":", 1)[0])
                phase, name = labels[first]
                target = phase if phase != "(unscoped)" else name
                destinations[target] += right-left
                if right-left >= 100000:
                    long_parts.update(parts)
                unsent = parts.get("unsent", 0)
                if unsent:
                    before_send[last] += unsent
                    cpu.update(cpu_overlap(stages[tid], left, left+unsent))
                copy = parts.get("copy", 0)
                if copy:
                    obs = fences.get((q, value))
                    bounds = fence_split(right-copy, right, obs)
                    by_fence.update(bounds)
                    after_copy[target] += copy
                    if left-sent >= 1000:
                        ahead.update(bounds)
                    if obs and obs[2]:
                        widths.append(obs[2]-obs[1])
                    leads.append(left-sent)
                if right-left >= 1000:
                    long_gaps.append(dict(at_ms=round((left-lo)/1000, 3), ms=round((right-left)/1000, 3),
                                          send=sid, fence=value, previous=last, parts_us=parts))
            if a >= hi:
                break
            timed += 1
            missing += int(sent is None)
            inverted += int(sent is not None and sent > a+50)
            overlap += max(0, min(b, hi, left)-max(a, lo))
            covered += max(0, min(b, hi)-max(a, left))
            inside = lo <= a and b <= hi
            cursor = t0
            for mark, part in enumerate(data.split(b"\t")):
                index, delta = map(int, part.split(b":"))
                duration = delta * scale
                if not inside:
                    duration = max(0, min(hi, wall(cursor+delta))-max(lo, wall(cursor)))
                if observe is not None and q == 0 and (inside or duration > 0 or lo <= wall(cursor) < hi):
                    # Use exactly the phase budget's clipping. A partial
                    # segment contributes time but isn't a complete sample.
                    complete = inside or (lo <= wall(cursor) and wall(cursor+delta) <= hi)
                    observe(labels[index], duration, complete, lighting.get((sid, t0, mark)))
                ticks[index] += duration
                counts[index] += 1
                if duration > maxima[index]:
                    maxima[index] = duration
                cursor += delta
            if cursor > t1:
                raise ValueError("nonmonotonic list timestamps")
            readback += max(0, min(b, hi)-max(lo, wall(cursor)))
            if reach is None or b >= reach:
                reach, prev, last = b, sid, labels[index][1]
        for index, us in ticks.items():
            phase, name = labels[index]
            phases[phase] += us
            programs[name] += us
            kinds[category(name)] += us
        details = [dict(phase=labels[i][0], program=labels[i][1], ms_per_frame=round(us/n/1000, 7),
                        stretches=counts[i], max_ms=round(maxima[i]/1000, 5)) for i, us in ticks.most_common()]
        result["queues"][q] = dict(
            lists=timed, missing_sends=missing, starts_before_send_50us=inverted, calibration_p99_us=error,
            active_ms=sum(ticks.values())/n/1000, readback_probe_ms=readback/n/1000,
            covered_ms=covered/n/1000, overlap_ms=overlap/n/1000, between_ms=sum(gaps.values())/n/1000,
            gaps_ms=metrics(gaps,n), unsent_stages_ms=metrics(cpu,n), copy_visibility_ms=metrics(by_fence,n),
            unsent_previous_ms=metrics(before_send,n), copy_next_ms=metrics(after_copy,n),
            copy_early_send_ms=metrics(ahead,n), gaps_ge100_ms=metrics(long_parts,n),
            fence_observations=len(widths), fence_bracket_median_us=percentile(widths,.5),
            fence_bracket_p95_us=percentile(widths,.95), copy_send_lead_median_us=percentile(leads,.5),
            categories_ms=metrics(kinds,n), phases_ms=metrics(phases,n), programs_ms=metrics(programs,n),
            next_work_ms=metrics(destinations,n), largest_gaps=sorted(long_gaps,key=lambda g:-g["ms"])[:30],
            detail=details)
    return result


def mesh_pairs(graphics, count):
    """Select observed pairs by draw time. A draw contributes once to the pair."""
    from shader_tune import DRAW

    if count < 1 or graphics["missing_sends"] or graphics["starts_before_send_50us"]:
        raise ValueError("expected a positive pair count and complete graphics trace")
    pairs = []
    for name, cost in graphics["programs_ms"].items():
        hit = DRAW.fullmatch(name)
        if hit and hit[1] == "mesh" and hit[3] and cost > 0:
            pairs.append((-cost, hit[2] + ":" + hit[3]))
    selection = ",".join(sorted(pair for _, pair in sorted(pairs)[:count]))
    if not selection or len(selection) > 32760:
        raise ValueError("expected a nonempty selection that fits VINT_MESH_TRIM")
    return selection


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Summarize one indoor walk or historical flight capture.")
    parser.add_argument("folder", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--mesh-pairs", type=int, metavar="N",
                        help="emit VINT_MESH_TRIM for the N costliest observed mesh and pixel pairs")
    args = parser.parse_args()
    report = analyze(args.folder)
    if args.mesh_pairs is None:
        text = json.dumps(report, indent=2)
    else:
        text = mesh_pairs(report["queues"][0], args.mesh_pairs)
    if args.output:
        args.output.write_text(text+"\n", encoding="utf8")
    else:
        print(text)
