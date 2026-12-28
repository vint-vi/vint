"""Compare the same metres walked in each direction, alongside the full indoor score.

Run on completed private captures. This companion never selects by frame time,
replaces the primary score or replays a route. Present ends use (start, end].
"""
import argparse
import json
import re
from pathlib import Path
import statistics as stats

from house_walk import FRONT, TOLERANCE, parse_pose, route_metrics
from route_report import house, presentation, read_csv, score, settings

# Fixed beforehand. All legal starting poses are north of the first cut.
# All legal turns are south of the final cut. Four equal sections each way.
EDGES = tuple(-5526.65 - 1.575 * i for i in range(5))


def crossing(leg, y, direction):
    for p, q in zip(leg, leg[1:]):
        if direction * (p.y-y) < 0 <= direction * (q.y-y):
            t = p.unix_s + (q.unix_s-p.unix_s) * (y-p.y)/(q.y-p.y)
            return round(t*1e6)
    raise ValueError("missing spatial boundary")


def segments(poses):
    route_metrics(poses, 1)
    turn = next(i for i, p in enumerate(poses) if p.y <= FRONT+TOLERANCE)
    result = []
    for leg, direction in ((poses[:turn+1], -1), (poses[turn:], 1)):
        times = [crossing(leg, y, direction) for y in EDGES[::-direction]]
        for a, b in zip(times, times[1:]):
            if b <= a:
                raise ValueError("nonmonotone boundary")
            result.append((a, b))
    return result


def matched(poses, records):
    cuts = segments(poses)
    rows = [presentation(a, b, records) for a, b in cuts]
    times = [d/1000 for t, d in records if any(a < t <= b for a, b in cuts)]
    return dict(presents=len(times), fps=1000/stats.mean(times), frame_ms=stats.mean(times),
                equal_section_ms=stats.mean(r["frame_ms"] for r in rows),
                median_ms=stats.median(times), p95_ms=sorted(times)[int((len(times)-1)*.95+.5)],
                meters=2*(EDGES[0]-EDGES[-1]), sections=rows)


def report(folder):
    a, b, route = house(folder)
    poses = [parse_pose(line) for line in (folder/"track.csv").read_bytes().splitlines()[1:]]
    poses = [p for p in poses if a <= round(p.unix_s*1e6) <= b]
    frames, = folder.glob("frames-*.csv")
    records = [(int(r["unix_us"]), int(r["interval_us"])) for r in read_csv(frames)]
    whole = presentation(a, b, records)
    durations = [d for t, d in records if a < t <= b]
    return dict(name=folder.name, route=route, whole=whole, matched=matched(poses, records),
                # Show the influence of a single hitch on each run symmetrically.
                leave_worst_out_fps=(len(durations)-1)*1e6/(sum(durations)-max(durations)))


def startup(folder):
    """Extract only counters. Never copy lines containing private paths into the report."""
    path = folder/"err.log"
    probe = blobs = remaining = None
    timed_out = device_error = False
    if path.is_file():
        with path.open(encoding="utf-8", errors="replace") as log:
            for line in log:
                if match := re.search(r"\bmean_ms=([0-9.]+) samples=(\d+) cold=(true|false)\b", line):
                    probe = dict(ms=float(match[1]), samples=int(match[2]), cold=match[3] == "true")
                if 'at="the end"' in line and (match := re.search(
                        r"\bloaded_with_blob=(\d+) made_without=(\d+).*?\brefused=(\d+)", line)):
                    blobs = dict(loaded=int(match[1]), made_without=int(match[2]), refused=int(match[3]))
                if match := re.search(r"\bremaining_at_release=(\d+)", line):
                    remaining = int(match[1])
                timed_out |= any(s in line for s in (
                    "pipelines: hard cap reached", "no pipeline or shader progress for 60 s",
                    "none finished for 60 s"))
                device_error |= bool(re.search(
                    r"DXGI_ERROR_DEVICE_(?:HUNG|RESET|REMOVED)|\bdevice (?:removed|reset)\b",
                    line, re.IGNORECASE))
    issues = []
    if probe is None or probe["samples"] != 256:
        issues.append("missing or incomplete driver probe")
    elif probe["cold"]:
        issues.append("cold driver probe")
    if blobs is None or not blobs["loaded"]:
        issues.append("missing final blob evidence")
    if blobs and (blobs["made_without"] or blobs["refused"]):
        issues.append("missing or refused pipeline blobs")
    if timed_out or remaining:
        issues.append("incomplete pipeline hold")
    if device_error:
        issues.append("possible device loss")
    return dict(name=folder.name, driver=probe, blobs=blobs, issues=issues)


def abba(folders):
    """Summarise one ordered pair and its reversal without picking best runs."""
    if len(folders) != 4 or len({p.resolve() for p in folders}) != 4:
        raise ValueError("pass four independent folders in control, trial, trial, control order")
    arms, inputs, runs = [], [], []
    for folder in folders:
        digest, env, worker = settings(folder)
        env["VINT_PIPELINED_PICKS"] = str(int(worker))
        if env.get("VINT_HOUSE_WALK") != "1" or any(
                env.get(k, "0") != "0" for k in ("VINT_CPU_PROFILE", "VINT_UPLOAD_PROFILE")):
            raise ValueError("only clean indoor walks are comparable")
        manifest = json.loads((folder/"manifest.json").read_text())
        inputs.append((manifest["game"], manifest.get("history"), manifest.get("args"),
                       (folder/"walk-setup.json").is_file()))
        arms.append((digest, env))
        whole, walk = score(folder), report(folder)
        if whole["flagged_rows"] or whole["presents"] != walk["whole"]["presents"]:
            raise ValueError(f"{folder.name} has flagged or inconsistent work")
        m = walk["matched"]
        runs.append(dict(name=folder.name, digest=digest, presents=whole["presents"],
                         **{k: whole[k] for k in ("fps", "frame_ms", "p95_ms", "p99_ms",
                                                 "low_1_fps", "over_60hz_pct", "over_33_pct", "draws", "card_idle_ms",
                                                 "vram_used_mb")},
                         matched_fps=m["fps"], matched_p95_ms=m["p95_ms"],
                         sections_ms=[r["frame_ms"] for r in m["sections"]]))
    if any(v != inputs[0] for v in inputs):
        raise ValueError("different game settings, history, launch arguments or unscored approach")
    if arms[0] != arms[3] or arms[1] != arms[2]:
        raise ValueError("settings or digest drifted within an arm")
    a, b = arms[0][1], arms[1][1]
    changed = sorted(k for k in a.keys() | b.keys() if a.get(k) != b.get(k))

    def pair(i, j):
        x, y = runs[i], runs[j]
        means = {k: (x[k] + y[k])/2 for k in x
                 if k not in ("name", "digest", "presents", "sections_ms")}
        return dict(means, presents=x["presents"]+y["presents"],
                    fps_spread=abs(x["fps"]-y["fps"]),
                    sections_ms=[(u+v)/2 for u, v in zip(x["sections_ms"], y["sections_ms"], strict=True)])

    control, trial = pair(0, 3), pair(1, 2)
    sections = [v-u for u, v in zip(control["sections_ms"], trial["sections_ms"], strict=True)]
    return dict(control=control, trial=trial, changed_variables=changed,
                build_changed=arms[0][0] != arms[1][0], settled=inputs[0][-1],
                history_recorded=bool(inputs[0][1]),
                vram_saved_mb=control["vram_used_mb"]-trial["vram_used_mb"],
                fps_gain_pct=100*(trial["fps"]/control["fps"]-1),
                section_deltas_ms=sections, sections_faster=sum(x < 0 for x in sections),
                startup=[startup(f) for f in folders], runs=runs)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folders", nargs="+", type=Path)
    p.add_argument("--abba", action="store_true", help="compare four clean runs in A B B A order")
    args = p.parse_args()
    result = abba(args.folders) if args.abba else [report(f) for f in args.folders]
    print(json.dumps(result, indent=2, allow_nan=False))
