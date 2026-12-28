"""Check the first indoor circuit against the later scored walk. Never launches VINT."""
import argparse
from collections import Counter, defaultdict
import hashlib
import json
import math
from pathlib import Path
import statistics

from house_match import abba, startup
from house_walk import FRONT, LIVING, SETUP_COAST, TOLERANCE, at_start, parse_pose, route_metrics
from route_report import INDOOR_FPS_CAP, read_csv, score, score_window, settings


def first_circuit(folder):
    marker = json.loads((folder/"walk-setup.json").read_text())
    a, turn, b = (marker[k] for k in ("start", "turn", "end"))
    points = [parse_pose(line) for line in (folder/"track.csv").read_bytes().splitlines()[1:]]
    leg = [p for p in points if a <= p.unix_s <= b]
    route = route_metrics(leg, 1, setup=True)
    # The first return releases the stick 25 cm earlier to allow for coasting.
    crossing = next(p for p in leg if p.y <= FRONT + TOLERANCE)
    end = next(p for p in leg if p.unix_s > crossing.unix_s and p.y >= LIVING - SETUP_COAST - TOLERANCE)
    if (not at_start(leg[0]) or leg[0].unix_s != a or crossing.unix_s != turn
            or end.unix_s != b or leg[-1] != end or leg[-1].frame <= leg[0].frame):
        raise ValueError("first circuit disagrees with tracked crossings")
    return round(a*1e6), round(b*1e6), route


def screen(folder, *, archived=False):
    mode = "score" if archived else "screen"
    digest, env, worker = settings(folder, check_runtime=True, expected_mode=mode)
    if (env.get("VINT_HOUSE_WALK") != "1" or env.get("VINT_DRIVE_MANUAL") != "0"
            or env.get("VINT_DRIVE_GOD") != "0" or "VINT_DRIVE_NODE" in env
            or (folder/"fly-end.txt").exists() or (folder/"done.txt").read_text().strip() != "house walk ended"
            or (folder/"verified").read_text().strip() != "source and seed unchanged"):
        raise ValueError("incomplete or unverified indoor run")
    if not archived and any((folder/name).exists() for name in
                            ("walk-before", "walk-after", "walk-start.json", "walk.json")):
        raise ValueError("unexpected second circuit or reference")
    lo, hi, route = first_circuit(folder)
    if archived and hi >= round(json.loads((folder/"walk.json").read_text())["start"]*1e6):
        raise ValueError("first and scored circuits overlap")
    path, = folder.glob("frames-*.csv")
    frames = [(int(r["unix_us"]), int(r["interval_us"])) for r in read_csv(path)]
    result = score_window(folder, "house-screen", digest, worker, route, lo, hi, frames)
    if "VINT_FRAME_RATE" in env:
        result.update(fps_cap=INDOOR_FPS_CAP, near_cap=result["fps"] >= INDOOR_FPS_CAP - 1)
    result["startup"] = startup(folder)
    if result["startup"]["issues"] or result["flagged_rows"]:
        raise ValueError("startup or workload warnings on first circuit")
    if not math.isfinite(result["draws"]) or result["draws"] <= 0:
        raise ValueError("missing rendering work")
    return result


def compare_inputs(baseline, folder):
    """Check the new manifest before spending a launch. Read only data from the control."""
    def inputs(path):
        manifest = json.loads((path/"manifest.json").read_text())
        _, env, worker = settings(path, expected_mode="screen")
        env["VINT_PIPELINED_PICKS"] = str(int(worker))
        fixed = (manifest["seed_sha256"], manifest["game"], manifest["history"],
                 manifest["args"][1:], env["VINT_CACHE_DIR"])
        return fixed, env

    a, before = inputs(baseline)
    b, after = inputs(folder)
    if a != b or not all(a):
        raise ValueError("different seed, settings, pipeline history, launch arguments or cache")
    return sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))


def comparison(control, trial, changed):
    return dict(control_digest=control["digest"], control_fps=control["fps"],
                changed_variables=changed, fps_change_pct=100*(trial["fps"]/control["fps"]-1),
                p95_change_ms=trial["p95_ms"]-control["p95_ms"],
                draws_change_pct=100*(trial["draws"]/control["draws"]-1),
                near_cap=max(control["fps"], trial["fps"]) >= INDOOR_FPS_CAP - 1)


def summarize(pairs):
    """Signed bias and absolute disagreement of paired measurements, never an FPS conversion."""
    errors = [100*(early["fps"]-full["fps"])/full["fps"] for early, full in pairs]
    ordered = sorted(map(abs, errors))
    return dict(pairs=len(pairs), median_bias_pct=statistics.median(errors),
                median_following_seconds=statistics.median(a["following_seconds"] for a, _ in pairs),
                median_abs_pct=statistics.median(ordered),
                p90_abs_pct=ordered[math.ceil(.9*len(ordered))-1], worst_abs_pct=max(ordered),
                within_5_pct=sum(x <= 5 for x in ordered))


def check_gain(folders):
    """Use exactly the arms and validation of the settled comparison."""
    full = abba(folders)
    a, b, c, d = [screen(f, archived=True)["fps"] for f in folders]
    first = 100*((b+c)/(a+d)-1)
    return dict(first_gain_pct=first, settled_gain_pct=full["fps_gain_pct"],
                difference_pp=first-full["fps_gain_pct"])


def calibrate(roots):
    markers = sorted({file.resolve() for root in roots for file in root.glob("*/walk-setup.json")})
    if not markers:
        raise ValueError("no first circuits under the supplied run roots")
    groups = defaultdict(list)
    rejected = Counter()
    evidence = hashlib.sha256()
    for marker in markers:
        folder = marker.parent
        if not (folder/"walk.json").is_file():
            rejected["no completed walk"] += 1
            continue
        try:
            full = score(folder)
            if full["flagged_rows"]:
                raise ValueError("flagged walk")
            early = screen(folder, archived=True)
            early["following_seconds"] = (json.loads((folder/"walk.json").read_text())["end"]
                                          - json.loads(marker.read_text())["end"])
            preset = json.loads((folder/"manifest.json").read_text())["game"].get("preset", "1440p-quality")
        except (ValueError, OSError, KeyError, TypeError, StopIteration):
            rejected["invalid, diagnostic or cold"] += 1
            continue
        groups[preset].append((early, full))
        for path in (folder/"manifest.json", marker, folder/"walk.json", folder/"track.csv",
                     next(folder.glob("frames-*.csv")), next((folder/"logs").glob("perf-*.csv")),
                     folder/"out.log", folder/"err.log", folder/"verified", folder/"done.txt"):
            evidence.update(hashlib.sha256(path.read_bytes()).digest())
    if not groups:
        raise ValueError(f"no comparable first circuits: {dict(rejected)}")
    return dict(attempts=len(markers), rejected=dict(rejected), evidence_sha256=evidence.hexdigest(),
                presets={name: summarize(rows) for name, rows in sorted(groups.items())})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("roots", type=Path, nargs="+", help="parents of archived settled walk folders")
    parser.add_argument("--abba", action="store_true", help="instead pass four settled folders A B B A")
    args = parser.parse_args()
    result = check_gain(args.roots) if args.abba else calibrate(args.roots)
    print(json.dumps(result, indent=2, allow_nan=False))
