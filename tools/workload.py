"""Run fixed VINT workloads without a title, saves, input automation or a window."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
# Bump when the input stream, timing boundary or validation contract changes.
VERSION = 10
CPU = ("descriptors", "copies", "uploads")
COPY = "host::copy_route::copy_route_device_replay"
QUEUE = "host::one_queue_device_replay"
# (label, exact Rust test, timed phases, fixed overrides)
CASES = [
    ("cpu", "workload::cpu", CPU, {}),
    ("gpu", "workload::dispatch", ("record",), {}),
    ("gather", "workload::native_gather", (), {}),
    ("handwritten", "native_pass::gather_replay::synthetic_gathers", (), {}),
    ("temporal", "native_pass::temporal_replay::synthetic_temporal", (), {}),
    ("masks", "native_pass::masks_replay::synthetic_masks", (), {}),
    ("hustler-gi", "native_pass::temporal_replay::synthetic_hustler_temporal", (), {}),
    ("hustler-masks", "native_pass::masks_replay::synthetic_hustler_masks", (), {}),
    ("hustler-constants", "draw::native_constants::hustler::tests::hustler_constants_device_replay",
     (), {"VINT_HUSTLER_CONSTANTS": "1"}),
    ("luminance", "native_pass::luminance_replay::synthetic_luminance", (), {}),
    ("blur", "native_pass::blur_replay::synthetic_blur", (), {}),
    ("radiance", "native_pass::radiance_replay::synthetic_radiance", (), {}),
    ("reconstruction", "native_pass::reconstruction_replay::synthetic_reconstruction", (), {}),
    ("bent-ao", "native_pass::bent_ao_replay::synthetic_bent_ao", (), {}),
    ("disocclusion", "native_pass::disocclusion_replay::synthetic_disocclusion", (), {}),
    ("light-records", "native_pass::light_records_replay::synthetic_light_records", (), {}),
    ("compact-temporal", "native_pass::temporal_replay::native_compact_temporal", (), {}),
    ("compact-masks", "native_pass::masks_replay::native_compact_masks", (), {}),
    ("compact-gathers", "native_pass::gather_replay::native_compact_gathers", (), {}),
    ("tiled-temporal", "native_pass::temporal_replay::native_tile_order_temporal", (), {}),
    ("tiled-masks", "native_pass::masks_replay::native_tile_order_masks", (), {}),
    ("products", "native_pass::products_replay::synthetic_products", (), {}),
    ("ray-classes", "native_pass::products_replay::synthetic_ray_classes", (), {}),
    ("plane-pair", "resource::plane_pair_replay::native_plane_pair_bitwise", (), {"VINT_NATIVE_PLANE_PAIR": "1"}),
    ("panel-source", "overlay::copy::panel_replay::native_panel_source_bitwise", (), {"VINT_NATIVE_PANEL_SOURCE": "1"}),
    ("panel-upload", "overlay::copy::panel_replay::upload_replay::native_panel_upload_bitwise", (),
     {"VINT_NATIVE_PANEL_UPLOAD": "1"}),
    ("constants", "draw::native_constants::tests::native_constants_device_replay", (), {"VINT_NATIVE_CONSTANTS": "1"}),
    ("probes", "native_pass::probes::probe_worklist", (), {}),
    ("owner", "host::native_owner::native_owner_roundtrip", (), {"VINT_NATIVE_OWNER": "1", "VINT_ONE_QUEUE": "0"}),
    ("copy", COPY, (), {"VINT_GRAPHICS_UPLOAD_KIB": "0", "VINT_UPLOAD_SPANS": "1"}),
    ("routed", COPY, (), {"VINT_GRAPHICS_UPLOAD_KIB": "16384", "VINT_UPLOAD_SPANS": "1"}),
    ("dual", QUEUE, (), {"VINT_ONE_QUEUE": "0"}),
    ("single", QUEUE, (), {"VINT_ONE_QUEUE": "1"}),
    ("picks", "draw::pick_worker::tests::pick_worker_device_replay", (), {}),
    ("readback", "copyback::readbacks::tests::readback_write_ranges_on_hardware", (), {}),
]


def build(profile, env):
    cmd = ["cargo", "test", "--locked", "-p", "vint-gpu", "--lib", "--features", "bench",
           "--profile", profile, "--no-run", "--message-format=json"]
    result = subprocess.run(cmd, cwd=ROOT, env=env, encoding="utf-8", stdout=subprocess.PIPE)
    artifacts = [json.loads(line) for line in result.stdout.splitlines()]
    if result.returncode:
        for a in artifacts:
            if a["reason"] == "compiler-message":
                print(a["message"]["rendered"], file=sys.stderr)
        result.check_returncode()
    binaries = [a["executable"] for a in artifacts if a["reason"] == "compiler-artifact"
                and a["target"]["name"] == "vint_gpu" and a["profile"]["test"] and a["executable"]]
    if len(binaries) != 1:
        raise ValueError("Expected a single vint-gpu test executable")
    return Path(binaries[0])


def parse(output, phases, samples):
    # A stale --exact filter exits successfully with zero tests.
    if "test result: ok. 1 passed; 0 failed; 0 ignored;" not in output:
        raise ValueError("Expected exactly one passing test")
    values = {name: [] for name in phases}
    for line in output.splitlines():
        if line.startswith("VINT_SAMPLE "):
            _, name, index, ns = line.split()
            if name not in values or int(index) != len(values[name]) + 1 or int(ns) <= 0:
                raise ValueError(f"Unexpected sample {line}")
            values[name].append(int(ns))
    if any(len(v) != samples for v in values.values()):
        raise ValueError("Incomplete sample sequence")
    return values


def run_case(binary, folder, case, samples, env):
    label, test, phases, switches = case
    cwd = folder / label
    cwd.mkdir()
    child = dict(env, VINT_WORKLOAD_SAMPLES=str(samples), VINT_CACHE_DIR=str(cwd / "cache"),
                 VINT_DATA_DIR=str(cwd / "data"), TEMP=str(cwd), TMP=str(cwd), **switches)
    cmd = [binary, "--exact", test, "--ignored", "--test-threads=1", "--nocapture", "--color=never"]
    try:
        result = subprocess.run(cmd, cwd=cwd, env=child, timeout=60, encoding="utf-8",
                                errors="replace", stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    except subprocess.TimeoutExpired as exc:
        raise ValueError(f"{label} exceeded 60 seconds") from exc
    if result.returncode:
        raise ValueError(f"{label} failed ({result.returncode})\n{result.stdout[-3000:]}")
    try:
        values = parse(result.stdout, phases, samples)
    except ValueError as exc:
        raise ValueError(f"{label}: {exc}\n{result.stdout[-1000:]}") from exc
    adapter = [s.removeprefix("VINT_ADAPTER ").strip() for s in result.stdout.splitlines()
               if s.startswith("VINT_ADAPTER ")]
    if label == "gpu" and (len(adapter) != 1 or not adapter[0]):
        raise ValueError("Missing GPU identity")
    return values, adapter


def run(profile, gpu, samples):
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith(("VINT_", "RUST_TEST_"))}
    binary = build(profile, env)
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    cases = CASES if gpu else CASES[:1]
    rustc = subprocess.check_output(["rustc", "-V"], cwd=ROOT, encoding="utf-8").strip()
    settings = dict(version=VERSION, profile=profile, rustc=rustc, samples=samples, warmups=1,
                    cpu=platform.processor(), threads=os.cpu_count(), os=platform.platform(),
                    checks={label: switches for label, _, _, switches in cases})
    timings = {}
    with tempfile.TemporaryDirectory(prefix="vint-workload-") as temp:
        folder = Path(temp).absolute()
        subprocess.run(["cargo", "run", "--locked", "--offline", "--quiet", "-p", "vint-core",
                        "--example", "walk_build", "--", "guard", folder],
                       cwd=ROOT, env=env, check=True, stdout=sys.stderr)
        start = time.perf_counter()
        for case in cases:
            values, adapter = run_case(binary, folder, case, samples, env)
            timings.update(values)
            if adapter:
                settings["adapter"] = adapter[0]
        seconds = time.perf_counter() - start
    if digest != hashlib.sha256(binary.read_bytes()).hexdigest():
        raise ValueError("Test executable changed during run")
    return dict(settings=settings, binary_sha256=digest, samples_ns=timings,
                suite_seconds=round(seconds, 3))


def compare(report, baseline):
    if not isinstance(baseline, dict) or report["settings"] != baseline.get("settings"):
        raise ValueError("Baseline workload, sample count, profile or machine differs")
    if not re.fullmatch("[0-9a-f]{64}", str(baseline.get("binary_sha256"))):
        raise ValueError("Missing or invalid baseline executable digest")
    old = baseline.get("samples_ns")
    if not isinstance(old, dict) or old.keys() != report["samples_ns"].keys():
        raise ValueError("Baseline phases differ")
    delta = {}
    for name, values in report["samples_ns"].items():
        before = old[name]
        if (not isinstance(before, list) or len(before) != len(values)
                or any(type(t) is not int or t <= 0 for t in before)):
            raise ValueError(f"Invalid baseline samples for {name}")
        delta[name] = round(100 * (statistics.median(values) / statistics.median(before) - 1), 2)
    return delta


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpu", action="store_true", help="include offscreen D3D12 and hardware checks")
    parser.add_argument("--samples", type=int, default=7, help="timed samples per phase (1-100)")
    parser.add_argument("--release", action="store_true", help="use the release profile instead of iterate")
    parser.add_argument("--json", action="store_true", help="write machine-readable results to stdout")
    parser.add_argument("--compare", type=Path, help="compare phase medians to a saved JSON run")
    args = parser.parse_args()
    if not 1 <= args.samples <= 100:
        parser.error("--samples must be between 1 and 100")
    try:
        report = run("release" if args.release else "iterate", args.gpu, args.samples)
        if args.compare:
            baseline = json.loads(args.compare.read_text(encoding="utf-8-sig"))
            report["median_change_pct"] = compare(report, baseline)
            report["baseline_sha256"] = baseline["binary_sha256"]
    except (ValueError, OSError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))
    if args.json:
        print(json.dumps(report, indent=2))
        return
    settings = report["settings"]
    print(f"VINT workload v{VERSION} | {settings['profile']} | {settings.get('adapter', 'CPU only')}")
    print(f"Passed {', '.join(settings['checks'])} in {report['suite_seconds']:.3f} s excluding build")
    for name, values in report["samples_ns"].items():
        mid = statistics.median(values)
        mad = statistics.median(abs(v - mid) for v in values)
        delta = f"  {report['median_change_pct'][name]:+.2f}%" if args.compare else ""
        print(f"{name:12} {mid / 1e6:9.3f} ms median  {mad / 1e6:7.3f} ms MAD  n={len(values)}{delta}")


if __name__ == "__main__":
    main()
