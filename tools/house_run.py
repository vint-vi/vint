"""Run one indoor walk or first-circuit FPS screen on the strict RX 9070 XT preset.

Pass a trusted release bench vint.exe next to its runtime files. Use one new
private folder per attempt and a dedicated cache created by this tool.
See docs/engineering/walking.md for the inputs, warm-up and comparison.
"""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time

from house_match import startup
from route_report import INDOOR_FPS_CAP, INDOOR_PRESETS, score, settings, verify_indoor_cap
from shader_tune import PASSES, TABLE_PASSES

# JOIN_EDGES, BOUNDED_BIAS and SHARE_OFFSETS are per-program only.
TUNE_PASSES = PASSES | sum(TABLE_PASSES) | 8192 | 16384 | 4194304 | (1 << 30) | (1 << 31)

ROOT = Path(__file__).resolve().parents[1]
HISTORY = ("created-pipelines.bin", "created-shaders.bin", "drawn-pipelines.txt",
           "hot-pipelines.txt", "learned-pipelines-v1.bin", "quad-pipelines.txt",
           "slow-compute-keys.txt", "used-pipelines.txt")

# Archive the effective values with every attempt. Do not inherit switches
# from an unrelated launcher, and never execute commands from a manifest.
DEFAULT_PRESET = "4k-native-pro"
# Let the runtime own Pro detail values. The copied seed must not override them.
# Keep Native AA explicit even though the console normally selects Balanced.
PRO_DETAILS = frozenset("""
    lighting_quality particle_quality subsurface_scatter_quality tessellation texture_quality
    volumetrics_quality water_quality async_compute_enabled damage_models_enabled decal_quality
    decoration_resolution_shift deepsurface_quality fur_display_quality hair_gpu_memory_budget
    hair_simulation_quality max_tex_upgrades_per_frame texture_streaming_quality
    ped_max_texture_quality ped_prop_max_texture_quality pom_quality shadow_alpha_shadow_quality
    shadow_alpha_tinted_shadows shadow_grass_shadows shadow_long_shadows shadow_particle_shadows
    vehicle_max_texture_quality vehicle_hd_count volumetrics_lighting_quality
    volumetrics_raymarch_resolution_unclamped water_lighting_quality water_simulation_quality
    water_surface_wave_sim_quality weapon_max_texture_quality map_msaa vrs_enabled
    timecycle_quality bvh_quality rt_directional_shadows rt_lod_light_shadows rt_dynamic_shadows
    global_illumination_quality reflection_quality mirror_quality directional_shadow_quality
    local_shadow_quality shadow_soft_shadows directional_screen_space_shadow_quality
""".split())

PRESET = dict(
    DRIVE_BENCH="1", DRIVE_LAPS="1", DRIVE_TAPS="0", DRIVE_GOD="0", DRIVE_MANUAL="0",
    HOUSE_WALK="1", HOUSE_REFERENCES="1", CONTROLS="pad", MNK="0", NO_MODS="1",
    UPSCALER="fsr", FSR_VERSION="4.1", FRAME_RATE=str(INDOOR_FPS_CAP),
    FRAME_GENERATOR="fsr", FRAME_GENERATION="off", FSR_FG_VERSION="4.0",
    KEPT_MIPS_ADAPTIVE="1", CARD_CLOCK="1", CARD_TIMES="0", GPU_PROFILE="0",
    PIPELINE_SMOOTH="0", SUBRENDER_WORKERS="8", PRODUCER_PROFILE="0", RENDER_AUDIT="0",
    COPY_TIMESTAMPS="0", PIPELINED_PICKS="1", PERF_LOG="1", FRAME_CSV="1", LOG="info",
    ASYNC_COMPUTE="0", MESH_WAVE32="1", RT_FAST_TRACE="1", WAIT_SPIN_US="50", JOIN_WAKE="1",
    DSTORAGE_WORKERS="8", LAZY_COMPUTE="0", COPY_ON_GRAPHICS="0", GRAPHICS_UPLOAD_KIB="16384",
    LOCAL_UPLOAD_MIB="128", UPLOAD_SPANS="1", VRAM_PACK="1", SPLIT_RECORDERS="1", PRIMARY_RECORDERS="1", DESCRIPTOR_FAST="1",
    ALIAS_SHARE="1", TITLE_PRIO_CLAMP="1", MEMORY_ORPHANS="1", ANTILAG2="1",
    DISPLAY_MODE="borderless", EVEN_PACING="1", SHADER_OPT="200959", FEED_DIRECT="1",
    HEAP_FIRST_LANE="1", MESH_COUNTS="exact", FG_TIMING="0",
    DESCRIPTOR_REINDEX="0")
PROFILE = dict(GPU_PROFILE="1", CARD_TIMES="1", CPU_PROFILE="1", PRODUCER_PROFILE="1",
               RENDER_AUDIT="1", UPLOAD_PROFILE="1", COPY_TIMESTAMPS="1")
ALTERNATING_KERNELS = ("TEMPORAL", "MASKS", "LUMINANCE", "BLUR", "RADIANCE", "RECONSTRUCTION", "BENT_AO", "DISOCCLUSION", "DEFERRED", "LIGHT_RECORDS", "LIGHT_ROWS", "RESOLVED", "COMPACT")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def check_path(path):
    # Never traverse a reparse point when copying seeds or refreshing the
    # eight disposable history files. stat follows links by default.
    meta = path.lstat()
    if stat.S_ISLNK(meta.st_mode) or getattr(meta, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError(f"link in private inputs or outputs: {path.name}")
    return meta


def snapshot(root):
    check_path(root)
    files = {}
    for path in root.rglob("*"):
        meta = check_path(path)
        if not stat.S_ISDIR(meta.st_mode):
            require(stat.S_ISREG(meta.st_mode), "unexpected file in save directory")
            files[path.relative_to(root).as_posix()] = digest(path)
    require(files, f"empty {root.name}")
    return files


def guard(outputs, inputs):
    folder, cache = outputs
    require(folder != cache, "overlapping private paths")
    for p in outputs:
        require(p.is_absolute() and p.resolve() == p, "expected a direct absolute output path")
        for q in (*inputs, *(v for v in outputs if v is not p)):
            require(not (p.is_relative_to(q) or q.is_relative_to(p)), "overlapping private paths")
    subprocess.run(["cargo", "run", "--locked", "--offline", "--quiet", "-p", "vint-core",
                    "--example", "walk_build", "--", "guard", *outputs, cache/"pipelines"],
                   cwd=ROOT, check=True)


@contextmanager
def use_cache(cache, history):
    # Only refresh our own comparison cache. Never adopt an existing
    # launcher cache, or write back a single file into the training source.
    marker = cache/".vint-house-cache"
    if not cache.exists():
        cache.mkdir()
        with marker.open("x", encoding="utf-8") as f:
            f.write(str(cache))
    check_path(cache)
    require(marker.is_file(), "use a new dedicated cache")
    check_path(marker)
    require(marker.read_text(encoding="utf-8") == str(cache), "use a new dedicated cache")
    lock = cache/".walk-in-progress"
    with lock.open("x") as f:
        f.write(str(os.getpid()))
    try:
        target = cache/"pipelines"
        target.mkdir(exist_ok=True)
        check_path(target)
        sources = [history/name for name in HISTORY]
        for source in sources:
            require(stat.S_ISREG(check_path(source).st_mode), f"invalid {source.name}")
        hashes = {src.name: digest(src) for src in sources}
        with tempfile.TemporaryDirectory(dir=target, prefix=".incoming-") as staging:
            for source in sources:
                temp = Path(staging)/source.name
                shutil.copyfile(source, temp)
                require(digest(temp) == hashes[source.name], "changed history input")
            for source in sources:
                (Path(staging)/source.name).replace(target/source.name)
        yield hashes
    finally:
        lock.unlink()


def prepare_settings(data, preset):
    path, = data.glob("*/settings.ini")
    raw = path.read_bytes()
    # Edit the copy only. Require an existing preset field.
    picture = INDOOR_PRESETS[preset]
    fields = dict(frame_rate=str(INDOOR_FPS_CAP), frame_gen="off", frame_generation="off",
                  resolution=picture.resolution, upscaler_mode=picture.mode, fsr_version="4.1")
    if picture.console == "ps5-pro":
        def profile_default(match):
            return match[1] + b"default" if match[2].decode() in PRO_DETAILS else match[0]
        raw = re.sub(rb"(?m)^([ \t]*([a-z0-9_]+)[ \t]*=[ \t]*)[^\r\n]*", profile_default, raw)
    # Older seeds lack the pacing key. Keep historical Quality copies byte-identical.
    if re.search(rb"(?m)^[ \t]*frame_pacing[ \t]*=", raw):
        fields["frame_pacing"] = picture.pacing
    elif picture.mode == "native":
        newline = b"\r\n" if b"\r\n" in raw else b"\n"
        raw = re.sub(rb"(?m)^(?=[ \t]*frame_gen[ \t]*=)", b"frame_pacing = " + picture.pacing.encode() + newline, raw)
    for key, value in fields.items():
        pattern = rb"(?m)^([ \t]*" + key.encode() + rb"[ \t]*=[ \t]*)[^\r\n]*"
        raw, n = re.subn(pattern, lambda m: m[1] + value.encode(), raw)
        require(n == 1 or n == 0 and key == "frame_generation", f"missing or duplicate {key}")
    path.write_bytes(raw)
    return digest(path)


def switches(mode, options, preset=DEFAULT_PRESET):
    env = {f"VINT_{k}": v for k, v in PRESET.items()}
    picture = INDOOR_PRESETS[preset]
    env.update(VINT_RESOLUTION=picture.resolution, VINT_FG_SCHEDULER=picture.pacing)
    if picture.mode == "native":
        # Both reference frames are outside the measured interval.
        env.update(VINT_PERF_OVERLAY="2", VINT_OSD_REFERENCES="1")
    if mode == "pictures":
        env.update(VINT_PICTURE_CAPTURES="1", VINT_PERF_OVERLAY="0",
                   VINT_OSD_REFERENCES="0", VINT_HOUSE_REFERENCES="0")
    if mode == "train":
        env.update(VINT_HOLD_MAX_S="600", VINT_DRIVE_BOOT="840")
    if mode == "profile":
        env.update({f"VINT_{k}": v for k, v in PROFILE.items()})
    seen = set()
    for item in options:
        key, _, value = item.partition("=")
        require(key not in seen, "duplicate switch")
        seen.add(key)
        require(key != "VINT_PICTURE_CAPTURES", "use pictures mode for image sequences")
        if key == "VINT_DRAW_WORK":
            require(mode == "profile" and value in ("0", "1"), "draw work requires profile mode and 0 or 1")
        elif key == "VINT_LIGHTING_PROFILE":
            require(mode == "profile" and value in ("0", "1", "2", "3"), "lighting detail requires profile mode and 0 to 3")
        elif key == "VINT_NATIVE_MATERIAL_AUDIT":
            require(mode == "profile" and value in ("0", "1"), "material readback requires profile mode")
        elif key == "VINT_NATIVE_OVERLAP_AUDIT":
            require(mode == "profile" and value in ("0", "1"), "queue overlap diagnostics require profile mode")
        elif key == "VINT_PRECOMPILE_IDLE_SECONDS":
            require(mode == "precompile" and re.fullmatch("[0-9]{2,3}", value)
                    and 60 <= int(value) <= 600, "use 60 to 600 seconds during precompile only")
        elif key in ("VINT_ANALYSE_COMPUTE", "VINT_ANALYSE_PIXEL"):
            programs = value.split(",")
            require(mode == "precompile" and len(set(programs)) == len(programs) <= 32
                    and all(re.fullmatch("[0-9a-f]{16}", p) for p in programs),
                    "shader capture needs precompile and 1 to 32 distinct lowercase IDs")
        elif key == "VINT_MESH_TRIM" and value not in ("0", "1"):
            pairs = value.split(",")
            require(len(value) <= 32760 and len(set(pairs)) == len(pairs)
                    and all(re.fullmatch("[0-9a-f]{16}:[0-9a-f]{16}", p) for p in pairs),
                    "use distinct lowercase mesh:pixel pairs")
        elif key == "VINT_SHADER_TUNE":
            ids = set()
            for pair in value.split(","):
                m = re.fullmatch(r"([a-fA-F0-9]{16})=([0-9]+|0x[0-9a-fA-F]+)", pair)
                require(m and m[1].lower() not in ids, "invalid or duplicate shader selection")
                ids.add(m[1].lower())
                bits = int(m[2], 16 if m[2].startswith("0x") else 10)
                require(bits & ~TUNE_PASSES == 0, "unknown shader pass")
        else:
            require(re.fullmatch(r"VINT_[A-Z0-9_]+", key) and re.fullmatch("[0-9]+", value),
                    "use VINT_NAME=number or a VINT_SHADER_TUNE selection")
            require(not key.startswith(("VINT_DRIVE_", "VINT_HOUSE_", "VINT_INPUT_", "VINT_FRAME_"))
                    and not key.endswith(("_DIR", "_PATH", "_FILE"))
                    and key not in ("VINT_CAPTURE", "VINT_NO_MODS", "VINT_CONTROLS", "VINT_MNK",
                                    "VINT_PERF_OVERLAY", "VINT_OSD_REFERENCES", "VINT_FG_SCHEDULER",
                                    "VINT_UPSCALER_SCALE", "VINT_TITLE_FPS",
                                    "VINT_RESOLUTION", "VINT_UPSCALER", "VINT_FSR_VERSION",
                                    "VINT_KEPT_MIPS_ADAPTIVE", "VINT_FRAME_CSV", "VINT_PERF_LOG"),
                    "switch conflicts with the indoor setup")
            if key[5:] in PROFILE:
                require(mode == "profile", "use profile mode for diagnostic switches")
        env[key] = value
    require(env.get("VINT_LIGHTING_PROFILE") not in ("2", "3") or env.get("VINT_DRAW_WORK") != "1",
            "capture lighting and sampled draw statistics separately")
    if env.get("VINT_NATIVE_MATERIAL_AUDIT") == "1":
        require(env.get("VINT_NATIVE_RESOLVED") == "7", "material readback needs direct constant views")
    if (env.get("VINT_NATIVE_RESOLVED") in ("4", "6", "8") or env.get("VINT_NATIVE_BLUR") == "4"
            or any(env.get("VINT_NATIVE_" + name) == "2" for name in ALTERNATING_KERNELS)):
        require(mode == "profile" and env.get("VINT_LIGHTING_PROFILE") in ("1", "2"),
                "alternating native kernels require a lighting command or counter profile")
    return env


def drive(child, folder, *, screen=False):
    deadline = time.monotonic() + 900
    track = folder/"track.csv"
    while child.poll() is None and not (folder/"done.txt").exists():
        if track.is_file() and track.stat().st_size > 240:
            with (folder/"walk.log").open("xb") as log:
                subprocess.run([sys.executable, "-B", ROOT/"tools/house_walk.py", folder,
                                "--start", "auto", "--screen" if screen else "--settle-route"], check=True,
                               stdout=log, stderr=subprocess.STDOUT, timeout=175)
            return
        require(time.monotonic() < deadline, "world did not start")
        time.sleep(.5)
    raise RuntimeError("VINT exited before tracking started")


def finish(child, folder):
    # Request normal bench shutdown. Only the process we started can
    # receive a window close request. Never kill by process name.
    if child.poll() is None:
        (folder/"finish").touch()
        try:
            child.wait(timeout=3)
        except subprocess.TimeoutExpired:
            subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                            f"(Get-Process -Id {int(child.pid)} -ErrorAction Stop).CloseMainWindow()"],
                           stdout=subprocess.DEVNULL, timeout=15)
    require(child.wait(timeout=60) == 0, "VINT exited with an error")


def launch(args, env, hashes, config, seed_sha256=None):
    d = args.folder
    (d/"pad.txt").touch(exist_ok=False)
    (d/"logs").mkdir()
    env.update(VINT_CACHE_DIR=str(args.cache),
               VINT_FSR_PATH=str(args.exe.parent/"fsr"), VINT_DATA_DIR=str(d/"data"),
               VINT_INPUT_LIVE=str(d/"pad.txt"), VINT_DRIVE_DIR=str(d),
               VINT_DRIVE_DONE=str(d/"done.txt"))
    picture = INDOOR_PRESETS[args.preset]
    if args.mode == "precompile":
        cmd = [str(args.exe), "precompile"]
    else:
        env["VINT_GAME_DIR"] = str(args.game.parent)
        cmd = [str(args.exe), "run", str(args.game), "--execute", "--console", picture.console]
        if args.card_budget is not None:
            cmd.extend(["--card-budget", str(args.card_budget)])
        cmd.extend(["--", "-skipToIIS"])
    manifest = dict(env=env, args=cmd, sha256=digest(args.exe), history=hashes,
                    mode=args.mode, fps_cap=INDOOR_FPS_CAP)
    if args.mode in ("screen", "profile", "pictures"):
        manifest["seed_sha256"] = seed_sha256
    if config is not None:
        manifest["game"] = dict(upscaler_mode=picture.mode, settings_sha256=config)
        if picture.mode == "native":
            manifest["game"].update(preset=args.preset, frame_pacing=picture.pacing)
    (d/"manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    if args.mode in ("score", "screen"):
        settings(d, expected_mode=args.mode)
    changed = []
    if args.mode == "screen" and args.compare:
        from house_screen import compare_inputs
        changed = compare_inputs(args.compare, d)
    inherited = {k: v for k, v in os.environ.items() if not k.upper().startswith("VINT_")}
    inherited["LLVM_PROFILE_FILE"] = str(d/"discard-%p-%m.profraw")
    print(d.name, args.mode, manifest["sha256"], flush=True)
    with (d/"out.log").open("xb") as out, (d/"err.log").open("xb") as err:
        child = subprocess.Popen(cmd, cwd=d, env={**inherited, **env}, stdout=out, stderr=err)
        try:
            (d/"pid").write_text(str(child.pid))
            if args.mode == "precompile":
                require(child.wait() == 0, "precompile failed")
            else:
                drive(child, d, screen=args.mode == "screen")
        finally:
            finish(child, d)
    if args.mode == "precompile":
        require("precompile: done" in (d/"out.log").read_text(errors="replace"),
                "precompile deferred work")
        return
    if args.mode == "screen":
        return changed
    if args.mode == "pictures":
        require((d/"pictures.json").is_file(), "missing image sequence")
        return
    require((d/"walk.json").is_file(), "incomplete walk")
    if args.mode in ("profile", "train"):
        verify_indoor_cap(d)
    if args.mode == "train":
        require((d/"walk.profraw").stat().st_size, "missing training snapshot")
    if args.mode == "score":
        result = score(d)
        result["startup"] = startup(d)
        (d/"score.json").write_text(json.dumps(result, indent=2, allow_nan=False))
        print(f"{result['presents']} presents, {result['fps']:.3f} FPS, p95 {result['p95_ms']:.3f} ms, "
              f"cap {result['fps_cap']} FPS, FG off")
        if result["near_cap"]:
            print("Near the 60 FPS cap. Headroom is unknown.")
        require(not result["flagged_rows"] and not result["startup"]["issues"],
                "review work or startup warnings in score.json")


def run(args):
    d = args.folder
    if args.mode == "screen":
        require(args.card_budget is None, "screening excludes diagnostic VRAM limits")
        if args.compare:
            from house_screen import screen
            control = screen(args.compare)
    env = switches(args.mode, args.set, args.preset)
    if args.mode == "screen":
        require("VINT_PURGE_FRAME" not in env, "screening excludes manual VRAM recovery")
    require(args.exe.name.lower() == "vint.exe" and args.exe.is_file(), "expected a staged vint.exe")
    inputs = [args.exe.parent, args.history]
    if args.mode == "precompile":
        guard([d, args.cache], inputs)
        d.mkdir()
        (d/"data").mkdir()
        with use_cache(args.cache, args.history) as hashes:
            launch(args, env, hashes, None)
        return
    require(all((args.game, args.seed, args.saves)), "supply --game, --seed and --saves for a walk")
    require(args.game.is_file() and (args.exe.parent/"fsr").is_dir(), "missing game or staged FSR files")
    guard([d, args.cache], inputs + [args.game.parent, args.seed, args.saves])
    require(not args.seed.is_relative_to(args.saves) and not args.saves.is_relative_to(args.seed),
            "use an independent seed, separate from the original saves")
    before = snapshot(args.saves), snapshot(args.seed)
    d.mkdir()
    try:
        shutil.copytree(args.seed, d/"data")
        require(snapshot(d/"data") == before[1], "incomplete seed copy")
        config = prepare_settings(d/"data", args.preset)
        with use_cache(args.cache, args.history) as hashes:
            seed_sha256 = hashlib.sha256(json.dumps(before[1], sort_keys=True).encode()).hexdigest()
            changed = launch(args, env, hashes, config, seed_sha256)
    finally:
        require(before == (snapshot(args.saves), snapshot(args.seed)), "original saves or seed changed")
        (d/"verified").write_text("source and seed unchanged")
    if args.mode == "screen":
        from house_screen import comparison, screen
        result = screen(d)
        if args.compare:
            delta = comparison(control, result, changed)
            result["comparison"] = delta
            print(f"Screen delta {delta['fps_change_pct']:+.2f}% FPS, "
                  f"{delta['draws_change_pct']:+.2f}% draws, {delta['p95_change_ms']:+.2f} ms p95")
        if result["near_cap"] or (args.compare and result["comparison"]["near_cap"]):
            print("Near the 60 FPS cap. Headroom is unknown.")
        (d/"screen.json").write_text(json.dumps(result, indent=2, allow_nan=False))
        print(f"First circuit only (cap {result['fps_cap']} FPS, FG off): {result['presents']} presents, {result['fps']:.2f} FPS, "
              f"1% low {result['low_1_fps']:.2f}, p95 {result['p95_ms']:.2f} ms")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folder", type=Path, help="a new private run folder")
    p.add_argument("--exe", type=Path, required=True, help="trusted staged release bench vint.exe")
    p.add_argument("--game", type=Path, help="Series X title executable")
    p.add_argument("--saves", type=Path, help="original saves, read for verification only")
    p.add_argument("--seed", type=Path, help="independent data tree including settings.ini")
    p.add_argument("--history", type=Path, required=True, help="private trained pipelines directory")
    p.add_argument("--cache", type=Path, required=True, help="a new or runner-owned comparison cache")
    p.add_argument("--preset", choices=INDOOR_PRESETS, default=DEFAULT_PRESET,
                   help="4k-native-pro (default) uses PS5 Pro. Both 4K presets use Smooth and expanded F9.")
    p.add_argument("--mode", choices=("precompile", "screen", "score", "profile", "train", "pictures"), default="score",
                   help="screen measures one circuit, score runs a settled walk, pictures saves untimed PNG sequences")
    p.add_argument("--card-budget", type=int, metavar="MIB",
                   help="diagnostic cap on VINT's effective VRAM budget, recorded in the manifest")
    p.add_argument("--set", action="append", default=[], metavar="VINT_NAME=VALUE")
    p.add_argument("--compare", type=Path, help="compare with an earlier --mode screen folder")
    args = p.parse_args()
    if args.compare and args.mode != "screen":
        p.error("--compare requires --mode screen")
    if args.card_budget is not None:
        require(args.mode != "precompile" and 0 < args.card_budget <= (2**64 - 1) >> 20,
                "use a positive card budget in MiB for a gameplay check")
    for name in ("folder", "exe", "game", "saves", "seed", "history", "cache", "compare"):
        path = getattr(args, name)
        if path is None:
            continue
        require(path.is_absolute() and path.resolve() == path, "pass direct absolute paths")
    run(args)


if __name__ == "__main__":
    main()
