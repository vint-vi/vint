"""Score one clean route or compare serial and pipelined runs of that route.

This reader never starts a run. It expects a private directory with the
manifest, recorder output, frame CSV and a one-second performance CSV.
"""
import argparse
import csv
import json
import math
from pathlib import Path
import re
import statistics as stats
from typing import NamedTuple

from house_walk import FRONT, TOLERANCE, parse_pose, route_metrics


def house(folder):
    if (folder / "done.txt").read_text().strip() != "house walk ended":
        raise ValueError("walk not finished")
    meta = json.loads((folder / "walk.json").read_text())
    if meta["laps"] != 1:
        raise ValueError("expected exactly one indoor circuit")
    a, b = meta["start"], meta["end"]
    points = [parse_pose(line) for line in (folder / "track.csv").read_bytes().splitlines()[1:]]
    window = [p for p in points if a <= p.unix_s <= b]
    metrics = route_metrics(window, 1)
    turn = next(p for p in window if p.y <= FRONT + TOLERANCE)
    if (window[0].unix_s != a or window[-1].unix_s != b or turn.unix_s != meta["turn"]
            or meta["route"] != metrics):
        raise ValueError("scored times or route disagree with recorder")
    return round(a * 1e6), round(b * 1e6), metrics


def presentation(lo, hi, records):
    ends = [(t, d) for t, d in records if lo < t <= hi]
    if not ends or any(t <= prev for (prev, _), (t, _) in zip(ends, ends[1:])):
        raise ValueError("missing or disordered presents")
    times = [d/1000 for _, d in ends]
    if (min(times) <= 0 or not all(map(math.isfinite, times))
            or abs(sum(times) - (hi-lo)/1000) > max(200, max(times)*1.1)):
        raise ValueError("invalid intervals or incomplete coverage")
    ordered = sorted(times)
    # 1% low is the throughput over the slowest whole frames. Keep
    # hitches in the sample and round up so short sections still have a low.
    slowest = ordered[-math.ceil(len(ordered) / 100):]

    def q(p):
        return ordered[int((len(ordered)-1)*p+.5)]
    return dict(presents=len(times), seconds=(hi-lo)/1e6, frame_ms=stats.mean(times),
                fps=1000/stats.mean(times), low_1_fps=1000/stats.mean(slowest), median_ms=stats.median(times),
                p95_ms=q(.95), p99_ms=q(.99), worst_ms=max(times),
                # Timestamps resolve whole microseconds. A perfect 60 Hz
                # sequence alternates 16666 and 16667 us intervals.
                over_60hz_pct=100*sum(t > 16.667 for t in times)/len(times),
                over_33_pct=100*sum(t>100/3 for t in times)/len(times),
                ge100ms=sum(t>=100 for t in times))


def intervals(rows):
    for prev, row in zip(rows, rows[1:]):
        a, b = (int(r["unix_ms"])*1000 for r in (prev, row))
        if a >= b:
            raise ValueError("timestamps out of order")
        yield a, b, row


def pass_totals(lo, hi, rows):
    count = worked = slots = total = joined = unowned = 0
    for start, end, row in intervals(rows):
        if start < lo or end > hi:
            continue
        n, w, s, t, j, u = (int(row["pick_"+key]) for key in
                            ("passes", "worker_passes", "slots", "total_us", "join_us", "unowned"))
        if min(n, w, s, t, j, u) < 0 or w > n or j > t or (not w and j):
            raise ValueError("invalid indexed pass counters")
        count += n
        worked += w
        slots += s
        total += t
        joined += j
        unowned += u
    if not count:
        raise ValueError("no complete bucket with an indexed pass")
    return dict(passes=count, worker_passes=worked, slots=slots/count, index_ms=total/count/1000,
                join_ms_per_worker_pass=joined/worked/1000 if worked else None, unowned=unowned)


def read_csv(path):
    with path.open(newline="", encoding="utf8") as f:
        return list(csv.DictReader(f))


class IndoorPreset(NamedTuple):
    resolution: str
    mode: str
    pacing: str
    console: str


INDOOR_FPS_CAP = 60

# The original unlabelled indoor manifests used 1440p Quality.
INDOOR_PRESETS = {
    "1440p-quality": IndoorPreset("2560x1440", "quality", "immediate", "series-x"),
    "4k-native": IndoorPreset("3840x2160", "native", "smooth", "series-x"),
    "4k-native-pro": IndoorPreset("3840x2160", "native", "smooth", "ps5-pro"),
}


def settings(folder, *, check_runtime=False, expected_mode="score"):
    data = json.loads((folder / "manifest.json").read_text())
    if data.get("mode", "score") != expected_mode or (folder/"walk.profraw").exists():
        raise ValueError("expected a scoring run without compiler training")
    env = data["env"].copy()
    for key, name in (("VINT_DATA_DIR", "data"), ("VINT_INPUT_LIVE", "pad.txt"),
                      ("VINT_DRIVE_DIR", ""), ("VINT_DRIVE_DONE", "done.txt")):
        if Path(env.pop(key)).resolve() != (folder / name).resolve():
            raise ValueError(f"mismatched run directory for {key}")
    fixed = dict(VINT_DRIVE_BENCH="1", VINT_DRIVE_LAPS="1", VINT_UPSCALER="fsr",
                 VINT_FSR_VERSION="4.1",
                 VINT_RESOLUTION="2560x1440", VINT_FRAME_GENERATION="off",
                 VINT_KEPT_MIPS_ADAPTIVE="1", VINT_CARD_CLOCK="1", VINT_CARD_TIMES="0",
                 VINT_GPU_PROFILE="0", VINT_PIPELINE_SMOOTH="0", VINT_SUBRENDER_WORKERS="8",
                 VINT_PRODUCER_PROFILE="0", VINT_RENDER_AUDIT="0", VINT_COPY_TIMESTAMPS="0")
    # The preset lives in the game's settings. A scale in the launch
    # environment says nothing about what the current runner renders.
    if env.get("VINT_HOUSE_WALK") == "1":
        game = data.get("game", {})
        preset = game.get("preset", "1440p-quality")
        if preset not in INDOOR_PRESETS:
            raise ValueError("unknown indoor preset")
        picture = INDOOR_PRESETS[preset]
        # Unlabelled historical Quality runs predate the explicit cap field.
        if "fps_cap" in data or "VINT_FRAME_RATE" in env or picture.mode == "native":
            if (data.get("fps_cap", INDOOR_FPS_CAP) != INDOOR_FPS_CAP
                    or env.get("VINT_FRAME_RATE") != str(INDOOR_FPS_CAP)
                    or env.get("VINT_TITLE_FPS", str(INDOOR_FPS_CAP)) != str(INDOOR_FPS_CAP)):
                raise ValueError("expected the 60 FPS indoor cap")
            if check_runtime and "fps_cap" in data and picture.mode != "native":
                verify_indoor_cap(folder)
        if game.get("upscaler_mode") != picture.mode or "VINT_UPSCALER_SCALE" in env:
            raise ValueError("expected the recorded indoor upscaler mode")
        fixed.update(VINT_RESOLUTION=picture.resolution)
        if picture.mode == "native":
            args = data.get("args", [])
            consoles = [value for key, value in zip(args, args[1:]) if key == "--console"]
            if consoles != [picture.console]:
                raise ValueError("wrong indoor console profile")
            if game.get("frame_pacing") != picture.pacing:
                raise ValueError("expected Smooth in the recorded game settings")
            fixed.update(VINT_FG_SCHEDULER=picture.pacing, VINT_PERF_OVERLAY="2")
            if check_runtime:
                verify_native(folder, picture.console)
    elif env.get("VINT_UPSCALER_SCALE") != "0.6667":
        # The archived flight recordings predate named presets.
        raise ValueError("unexpected historical flight scale")
    if (any(env.get(k) != v for k, v in fixed.items()) or "VINT_CAPTURE" in env
            or any(env.get(k, "0") != "0" for k in ("VINT_CPU_PROFILE", "VINT_UPLOAD_PROFILE"))):
        raise ValueError("expected the timing-off preset")
    if not re.fullmatch(r"[a-f0-9]{64}", data["sha256"]):
        raise ValueError("missing executable identity")
    mode = env.pop("VINT_PIPELINED_PICKS")
    if mode not in ("0", "1"):
        raise ValueError("expected explicit 0 or 1 for worker")
    return data["sha256"], env, mode == "1"


def verify_indoor_cap(folder):
    """Require the loaded title options, independently of measured frame times."""
    with (folder/"out.log").open(encoding="utf-8", errors="replace") as log:
        fields = next((line.partition("options set: ")[2].partition(";")[0].strip().split(", ")
                       for line in log if "options set: " in line), [])
    if ([f for f in fields if f.startswith("frame_rate=")] != [f"frame_rate={INDOOR_FPS_CAP}"]
            or [f for f in fields if f.startswith("frame_gen=")] != ["frame_gen=off"]
            or any(f.startswith("frame_generation=") and f != "frame_generation=off" for f in fields)):
        raise ValueError("runtime settings require a 60 FPS cap with frame generation off")
    return set(fields)


def verify_native(folder, console):
    """Check the loaded settings too. An older executable may ignore expanded F9."""
    required = {"resolution=3840x2160", "fsr_version=4.1", "upscaler_mode=native", "frame_pacing=smooth"}
    if console == "ps5-pro":
        # Distinctive Pro defaults overridden by the original Series X seed.
        required.update({"vrs_enabled=off", "timecycle_quality=medium",
                         "volumetrics_lighting_quality=medium", "bvh_quality=ultra"})
    if not required <= verify_indoor_cap(folder):
        raise ValueError("runtime settings disagree with the 4K Native AA preset")
    expanded = False
    with (folder/"err.log").open(encoding="utf-8", errors="replace") as log:
        for line in log:
            expanded |= "F9 performance panel initial state 2 (expanded)" in line
            if "cannot start Smooth" in line or "reverting to Immediate" in line:
                raise ValueError("Smooth pacer fell back to Immediate")
    if not expanded:
        raise ValueError("missing expanded F9 startup confirmation")


def score(folder):
    digest, env, worker = settings(folder, check_runtime=True)
    route = None
    if env.get("VINT_HOUSE_WALK") == "1":
        workload = "house"
        if (env.get("VINT_DRIVE_MANUAL") != "0" or env.get("VINT_DRIVE_GOD") != "0"
                or "VINT_DRIVE_NODE" in env or (folder/"fly-end.txt").exists()):
            raise ValueError("unexpected road or flight mode")
        lo, hi, route = house(folder)
        path, = folder.glob("frames-*.csv")
        frames = [(int(r["unix_us"]), int(r["interval_us"])) for r in read_csv(path)]
    else:
        from gpu_profile import flight
        workload = "flight"
        _, lo, hi, frames = flight(folder)
        report = (folder/"fly-end.txt").read_text()
        if ("4698.6 of 4698.6 m" not in report or "deaths/respawns seen 0" not in report
                or env.get("VINT_DRIVE_SPEED") != "45" or env.get("VINT_DRIVE_UP") != "3"
                or not 104e6 < hi-lo < 105e6):
            raise ValueError("incomplete or different flight")
        focus = re.search(r"focus from the player .*?mean ([\d.]+) m, most ([\d.]+) m", report)
        if not focus:
            raise ValueError("missing streaming focus")
        route = dict(focus_mean_m=float(focus[1]), focus_max_m=float(focus[2]))
    result = score_window(folder, workload, digest, worker, route, lo, hi, frames)
    if workload == "house" and "VINT_FRAME_RATE" in env:
        result.update(fps_cap=INDOOR_FPS_CAP, near_cap=result["fps"] >= INDOOR_FPS_CAP - 1)
    return result


def score_window(folder, workload, digest, worker, route, lo, hi, frames):
    path, = (folder / "logs").glob("perf-*.csv")
    rows = read_csv(path)
    d = dict(workload=workload, digest=digest, route=route, **presentation(lo, hi, frames),
             **pass_totals(lo, hi, rows))
    if bool(d["worker_passes"]) != worker:
        raise ValueError("observed index worker usage disagrees with request")
    d["flagged_rows"] = sum(1 for a, b, r in intervals(rows)
                            if a < hi and b > lo and (float(r["dropped"]) or float(r["indirect"])))
    timed = [(round(float(r["fps"])*(b-a)/1e6), r) for a, b, r in intervals(rows)
             if lo <= a < b <= hi]
    coverage = sum(n for n, r in timed)
    if not .78*d["presents"] < coverage < d["presents"]+3:
        raise ValueError("too few or inconsistent performance intervals")
    d["bucket_frames"] = coverage
    for k in ("card_idle_ms", "draws", "preparing_ms", "vram_used_mb"):
        d[k] = sum(n*float(r[k]) for n, r in timed)/coverage
    return d


def compare(a, b):
    if (a["workload"] != b["workload"] or a["digest"] != b["digest"] or a["worker_passes"]
            or not b["worker_passes"] or a["flagged_rows"] or b["flagged_rows"]):
        raise ValueError("expected a clean same-build pair in control, worker order")
    keys = ("fps", "low_1_fps", "frame_ms", "p95_ms", "p99_ms", "index_ms", "draws", "card_idle_ms")
    return {k: b[k]-a[k] for k in keys if k in a and k in b}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path)
    parser.add_argument("worker", type=Path, nargs="?")
    args = parser.parse_args()
    a = score(args.first)
    if not args.worker:
        print(json.dumps(a, indent=2, allow_nan=False))
        return
    if (settings(args.first)[1] != settings(args.worker)[1] or
            (args.first/"history.json").read_bytes() != (args.worker/"history.json").read_bytes()):
        raise ValueError("unequal settings or warm history")
    b = score(args.worker)
    print(json.dumps(dict(control=a, candidate=b, delta=compare(a, b)),
                     indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
