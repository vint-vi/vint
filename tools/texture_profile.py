"""Summarise CPU texture work on indoor walks and archived flights."""
import argparse
import csv
import json
import re
import statistics
from collections import Counter
from pathlib import Path

CLEANUP = ("tex_clear", "tex_linger_add", "tex_release", "tex_mirror",
           "tex_due", "tex_flip", "tex_linger_scan", "tex_unmake")
DESCRIPTORS = ("desc_total", "desc_lock", "desc_view", "desc_hold",
               "desc_event", "desc_keep", "desc_same", "desc_registry", "desc_reused")
COUNTS = {
    "texture": "operations",
    "tex_setup": "setup_operations",
    "tex_upload": "event_uploads",
    "tex_execute": "lists",
    "mip_publish": "shows",
    "mip_retire": "textures",
    "mip_remake": "slot_remakes",
    "mip_plan": "mip_operations",
    "mip_retained": "retained_regions",
    "mip_lookup_sum": "new_textures",
    "mip_barrier": "transitions_before",
    "mip_restore": "transitions_after",
    "mip_regions": "uploaded_regions",
    **{k: k + "_items" for k in CLEANUP},
    **{k: k + "_calls" for k in DESCRIPTORS},
    "kept_trim": "trim_entries",
}
CACHE = ("kept_limit", "kept_size", "kept_budget", "kept_used", "kept_requests",
         "kept_hits", "kept_live", "kept_evictions", "kept_evicted_bytes")
MB = 1 << 20


def cache_stats(samples):
    # Boundary frames can straddle the route markers. Never pair different frames.
    valid = [s for s in samples.values() if all(k in s for k in CACHE)]
    if not valid:
        return None

    def mib(field):
        values = [s[field] / MB for s in valid]
        return [round(f(values), 2) for f in (min, statistics.median, max)]

    total = Counter()
    room = []
    for sample in valid:
        total.update(sample)
        budget = sample["kept_budget"]
        reserve = min(512 * MB, max(256 * MB, budget // 16))
        room.append(budget - sample["kept_used"] - max(256 * MB, budget // 16) - reserve)
    req = total["kept_requests"]
    hits, live = total["kept_hits"], total["kept_live"]
    return dict(samples=len(valid), incomplete=len(samples) - len(valid),
                limit_mib_min_median_max=mib("kept_limit"), size_mib_min_median_max=mib("kept_size"),
                min_budget_free_mib=round(min(s["kept_budget"] - s["kept_used"] for s in valid) / MB, 2),
                min_after_reserve_mib=round(min(room) / MB, 2),
                requests=req, kept_hits=hits, live_hits=live, misses=req - hits - live,
                kept_fraction=round(hits / req, 5) if req else None,
                evictions=total["kept_evictions"], evicted_mib=round(total["kept_evicted_bytes"] / MB, 2))


def report(folder):
    if (folder / "walk.json").exists() or (folder / "walk-start.json").exists():
        from gpu_profile import profile_window
        _, lo, hi, _ = profile_window(folder)
    else:
        log = (folder / "tp-log.txt").read_text()
        markers = re.findall(r"lap (\d+) (start|end) unix=([\d.]+)", log)
        if not markers or markers[0][1] != "start" or markers[-1][1] != "end" or "DEATH/RESPAWN" in log:
            raise ValueError("incomplete or interrupted route")
        lo, hi = (round(float(m[2]) * 1e6) for m in (markers[0], markers[-1]))
    frames, = folder.glob("frames-*.csv")
    frame_ns = Counter()
    n = 0
    with frames.open(newline="") as f:
        for r in csv.DictReader(f):
            if lo < int(r["unix_us"]) <= hi:
                n += 1
                for k in ("mips_take_ns", "events_take_ns", "submit_ns", "slots_ns"):
                    if k in r:
                        frame_ns[k[:-3]] += int(r[k])
    if not n:
        raise ValueError("no frames during route")
    path = frames.with_name(frames.name.replace("frames-", "stream-", 1))
    totals, counts = Counter(), Counter()
    samples = {}
    no_budget = 0
    first, last = None, 0
    with path.open("rb") as f:
        if next(f).strip() != b"end_us,duration_us,thread,event,id,detail,lost":
            raise ValueError("unexpected trace schema")
        fields = {s.encode(): s for s in COUNTS}
        cache = {s.encode(): s for s in CACHE}
        for line in f:
            if not line.endswith(b"\n"):
                break
            t, d, _, stage, key, detail, lost = line.split(b",")
            if int(lost):
                raise ValueError("lost events")
            t = int(t)
            first = t if first is None else min(first, t)
            last = max(last, t)
            if not lo < t <= hi:
                continue
            name = fields.get(stage)
            if name:
                totals[name] += int(d)
                counts[COUNTS[name]] += int(detail)
            elif stage in cache:
                samples.setdefault(key, {})[cache[stage]] = int(detail)
            elif stage == b"kept_no_budget":
                no_budget += 1
    if first is None or first > lo or last < hi or "mip_plan" not in totals:
        raise ValueError("missing texture breakdown or incomplete trace")
    regions = counts["uploaded_regions"] + counts["retained_regions"]
    # Descriptor timing overlaps remake, mirror and flip. Plan includes its
    # lookup, barriers and regions. Trim can overlap the initial drain.
    outer = ("tex_setup", "tex_upload", "tex_execute", "mip_plan",
             "mip_publish", "mip_retire", "mip_remake") + CLEANUP
    return {
        "presents": n,
        "frame_ms_per_present": {k: round(v / n / 1e6, 5) for k, v in frame_ns.items()},
        "cache": cache_stats(samples),
        "no_budget_events": no_budget,
        "cpu_ms_per_frame": {k: round(v / n / 1000, 5) for k, v in totals.items()},
        "counts_per_frame": {k: round(v / n, 3) for k, v in counts.items()},
        "copy_loop_us_per_region": round(totals["mip_regions"] / regions, 3) if regions else None,
        "unassigned_ms_per_frame": round((totals["texture"] - sum(totals[k] for k in outer)) / n / 1000, 5),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    print(json.dumps(report(args.folder), indent=2))
