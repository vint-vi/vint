"""Report phase 1 GPU timestamps from a house profile. Durations in ms.

Use --set VINT_LIGHTING_PROFILE=1 with --mode profile for command boundaries
or 2 for all hardware invocation counts, 3 for draws only. Counts and
normalised times cover complete commands only.
The ordinary capture has pipeline stretches only. Never combine these modes.
"""
import argparse
from collections import Counter, defaultdict, deque
import json
import math
from pathlib import Path
import re
import subprocess

import gpu_profile

PHASES = ("phase 1: lighting", "phase 1")
COMMANDS = {
    "dispatch": "dispatch", "native-dispatch": "dispatch", "compact-dispatch": "dispatch",
    "wave-dispatch": "dispatch", "dispatch-part": "dispatch", "mesh": "draw", "resolved-dispatch": "dispatch",
    "indirect-resolved-dispatch": "dispatch", "indirect-resolved-draw": "draw",
    "indirect-control-parts": "dispatch", "indirect-resolved-parts": "dispatch",
    "draw": "draw", "indexed": "draw", "indirect-draw": "draw",
    "indirect-material-draw": "draw", "indirect-rows-draw": "draw", "indirect-paired-draw": "draw",
    "indirect-indexed": "draw", "indirect-mesh": "draw",
    "indirect-dispatch": "dispatch", "indirect-native-dispatch": "dispatch",
    "indirect-part": "dispatch", "gather": "dispatch",
}
BARRIERS = {"enhanced", "legacy", "layer-wait", "clamp-wait"}
COUNTERS = ("cs_invocations", "ps_invocations", "vs_invocations", "ia_primitives", "ms_invocations")
GATHERS = ("compute 2dc364df5d3278b8", "compute 940c2635dc1312f4")


def gather_coverage(calls):
    """Count groups in adjacent 0/1 batches. Never infer coverage from the record limit."""
    pending = None
    totals = []
    for variant, invocations in calls:
        groups, remainder = divmod(invocations, 32)  # Both kernels have 8x4 threads.
        if remainder or groups > 8 * 65535:
            raise ValueError("invalid batched gather invocation count")
        if variant == 0:
            pending = groups
        else:
            if pending is not None:
                totals.append(pending + groups)
            pending = None
    return dict(pairs=len(totals), unpaired=len(calls) - 2 * len(totals),
                min_groups=min(totals, default=None), max_groups=max(totals, default=None))


def split_coverage(parts):
    """Require all eight ordered records for each side within one lighting phase."""
    totals = []
    pending = current = None
    index = count = complete = seen = 0
    for part in parts:
        if part is None:  # phase boundary or intervening draw/dispatch
            pending = current = None
            continue
        variant, shape, n = part
        seen += 1
        if n is not None and (n < 0 or n % 32 or n > 65535 * 32):
            raise ValueError("invalid split gather invocation count")
        if shape == (0, 8, 1):
            if current is not None or variant == 0:
                pending = None
            current, index, count = variant, 0, 0
        if current != variant or shape != (index, 8, 1) or n is None:
            pending = current = None
            continue
        count += n // 32
        index += 1
        if index == 8:
            complete += 1
            if variant == 1 and pending is not None:
                totals.append(pending + count)
            pending = count if variant == 0 else None
            current = None
    return dict(pairs=len(totals), unpaired=complete - 2 * len(totals),
                discarded_parts=seen - 8 * complete,
                min_groups=min(totals, default=None), max_groups=max(totals, default=None))


GATHER_ROUTES = {(0, 0, 8): "original", (1, 0, 8): "shader", (0, 1, 8): "batch", (1, 1, 8): "both",
                 (2, 0, 8): "handwritten", (3, 0, 8): "compact"}


def gather_setup(previous, program):
    """Accept only a complete clamp, barrier and matching bind in marker order."""
    labels = ("lit/clamp/2x12x1", "lit/tail", "lit/clamp-wait/1x0", "lit/tail", program)
    if tuple(name for name, _ in previous) == labels:
        return sum(us for _, us in previous)
    return None


class GatherSpans:
    """Contiguous phase 1 markers bounded by list start, tail and a phase change."""

    def __init__(self):
        self.times = defaultdict(list)
        self.elapsed = None
        self.variants = []
        self.tail = False

    def observe(self, phase, name, us, complete):
        if phase not in PHASES:
            if self.elapsed is not None and self.tail and len(self.variants) == 2:
                (a, route), (b, other) = self.variants
                if (a, b) == GATHERS and route == other:
                    self.times[route].append(self.elapsed / 1000)
            self.elapsed = None
            return
        if name == "list start, before a draw or dispatch":
            self.elapsed = 0
            self.variants.clear()
        if not complete:
            self.elapsed = None
        if self.elapsed is not None:
            self.elapsed += us
            self.tail = name == "lit/tail"
            if name.startswith("lit/gather/"):
                _, _, program, shape = decode(name)
                self.variants.append((program, GATHER_ROUTES[shape]))

    def report(self):
        return {route: dict(spans=len(times), mean_ms=round(sum(times) / len(times), 6))
                for route, times in self.times.items()}


def gather_comparison(calls):
    """Same marker count per route. Only pair consecutive complete, matching variants."""
    pairs = defaultdict(list)
    first = None
    for index, route, us, invocations, setup in calls:
        if invocations is not None and (invocations < 0 or invocations % 32 or invocations > 32 * 8 * 65535):
            raise ValueError("invalid gather invocations")
        if index == 0:
            first = route, us, invocations, setup
            continue
        if first is not None and first[0] == route:
            groups = None
            if invocations is not None:
                if first[2] is None:
                    raise ValueError("incomplete gather counters")
                groups = (first[2] + invocations) // 32
            extra = None if first[3] is None or setup is None else first[3] + setup
            pairs[route].append((first[1] + us, groups, extra))
        first = None

    routes = {}
    for route, samples in pairs.items():
        times = [us / 1000 for us, _, _ in samples]
        groups = [n for _, n, _ in samples if n is not None]
        inclusive = [(us + overhead) / 1000 for us, _, overhead in samples if overhead is not None]
        routes[route] = dict(pairs=len(samples), mean_ms=round(sum(times) / len(times), 6),
                             median_ms=round(gpu_profile.percentile(times, .5), 6),
                             p95_ms=round(gpu_profile.percentile(times, .95), 6),
                             setup_pairs=len(inclusive),
                             with_setup_ms=round(sum(inclusive) / len(inclusive), 6) if inclusive else None,
                             min_groups=min(groups, default=None), max_groups=max(groups, default=None))
    return dict(routes=routes, unpaired=len(calls) - 2 * sum(map(len, pairs.values())))


def decode(label):
    """Return a disjoint category, operation, program and workload tuple."""
    if label == "lit/tail":
        return "tail", "between commands", "", ()
    if not label.startswith("lit/"):
        kind = gpu_profile.category(label)
        if kind in ("dispatch", "draw"):
            return "pipeline", "pipeline", label, ()
        return kind, label, "", ()
    head, _, program = label.partition(" | ")
    match = re.fullmatch(r"lit/([a-z-]+)/([0-9]+x[0-9]+(?:x[0-9]+)?)", head)
    if match:
        op = match[1]
        shape = tuple(map(int, match[2].split("x")))
        if op == "gather" and (shape not in GATHER_ROUTES or program not in GATHERS):
            raise ValueError("invalid gather label")
        if op in COMMANDS and len(shape) == 3 and program and program != "unknown":
            return COMMANDS[op], op, program, shape
        if op in BARRIERS and len(shape) == 2 and not program:
            return "barrier", op, "", shape
        if op == "clamp" and len(shape) == 3 and not program:
            return "argument clamp", op, "", shape
    raise ValueError(f"invalid lighting label {label!r}")


def workload(op, shape):
    if not shape:
        return {}
    if op in ("dispatch", "native-dispatch", "compact-dispatch", "wave-dispatch", "resolved-dispatch", "dispatch-part", "mesh"):
        return {"groups": shape}
    if op in ("draw", "indexed"):
        return {"vertices" if op == "draw" else "indices": shape[0], "instances": shape[1]}
    if op == "gather":
        return {"route": GATHER_ROUTES[shape], "parts": shape[2]}
    if op == "indirect-part":
        return {"part_index": shape[0], "parts": shape[1]}
    if op.startswith("indirect-"):
        return {"max_records": shape[0], "stride_bytes": shape[1], "count_buffer": bool(shape[2])}
    if op == "clamp":
        return dict(zip(("kind", "stride_bytes", "records"), shape))
    if op == "legacy":
        return {"barriers": shape[0]}
    return {"globals": shape[0], "textures": shape[1]}


def named(program, names):
    """Use the last stage's optional display name and keep the full ID pair."""
    if names and program:
        name = names.get(program.split()[-1])
        if name:
            return f"{name} [{program}]"
    return program


def ray_sites(disassembly):
    """Count static sites, never declarations, comments or executed rays."""
    calls = re.findall(rb"(?m)^[^;\n]*\bcall\s+\w+\s+@dx\.op\.rayQuery_(TraceRayInline|Proceed)(?:\.i1)?\(", disassembly)
    traces, proceeds = calls.count(b"TraceRayInline"), calls.count(b"Proceed")
    if bool(traces) != bool(proceeds):
        raise ValueError("incomplete inline ray query")
    return traces


def wave32_shape(dump):
    """Require complete wave32 thread groups before dividing CS invocations by 32."""
    dims = re.search(rb"; NumThreads=\((\d+),(\d+),(\d+)\)", dump)
    return bool(dims and math.prod(map(int, dims.groups())) % 32 == 0
                and re.search(rb"; WaveSize=32\b", dump))


def launch_sizes(invocations):
    """One wave per CU on a 64-CU RX 9070 XT needs at least 2,048 threads."""
    active = [n // 32 for n in invocations if n]
    if any(n % 32 for n in invocations):
        raise ValueError("inconsistent wave32 invocation count")
    return dict(calls=len(invocations), empty_calls=len(invocations)-len(active),
                active_below_64_waves=sum(w < 64 for w in active),
                active_median_waves=gpu_profile.percentile(active, .5),
                max_waves=max(active, default=0))


def ray_report(folder, result, dxc, replacements, dispatch_sizes=None):
    """Join only replacements logged by this process, checking the loaded bytes."""
    if result["mode"] == "stretches":
        raise ValueError("ray attribution needs lighting command boundaries")
    loaded = defaultdict(set)
    with (folder / "err.log").open(encoding="utf8", errors="replace") as log:
        for line in log:
            if "shader replaced hash=" not in line:
                continue
            match = re.search(r'shader replaced hash="([0-9a-f]{16})" stage="(\w+)" .*?'
                              r' vkd3d_hash=([0-9a-f]{16}) ', line)
            if not match:
                raise ValueError("unrecognized shader replacement record")
            key, stage, digest = match.groups()
            loaded[stage, key].add(digest)
    if not loaded:
        raise ValueError("missing shader replacement records")
    evidence, programs, launches = {}, {}, {}
    for label, ms in result["programs_ms"].items():
        for stage, key in re.findall(r"\b(\w+) ([0-9a-f]{16})\b", label):
            if (stage, key) not in loaded:
                continue
            stem = f"{key}.{stage}"
            if len(loaded[stage, key]) != 1:
                raise ValueError(f"ambiguous lighting shader replacement for {stem}")
            if stem not in evidence:
                path = replacements / (stem + ".dxil")
                # Same FNV-1 used by shader_replace.rs for the loaded container.
                value = 0xcbf29ce484222325
                for byte in path.read_bytes():
                    value = (value * 0x100000001b3 & 0xffffffffffffffff) ^ byte
                if f"{value:016x}" not in loaded[stage, key]:
                    raise ValueError(f"runtime shader mismatch for {stem}")
                dump = subprocess.check_output([dxc, "-dumpbin", path])
                evidence[stem] = dict(vkd3d_hash=f"{value:016x}", trace_sites=ray_sites(dump),
                                      full_wave32_groups=wave32_shape(dump))
            if evidence[stem]["trace_sites"]:
                programs[label] = ms
                if (dispatch_sizes is not None and result["mode"] == "counters"
                        and stage == "compute" and evidence[stem]["full_wave32_groups"]):
                    launches[label] = launch_sizes(dispatch_sizes.get(label, ()))
    return dict(command_ms=round(sum(programs.values()), 6), programs_ms=programs,
                wave32_launches=launches,
                inspected_replacements=evidence,
                scope="Whole commands with confirmed inline queries in loaded replacements. "
                      "Site counts are static. Other code is unclassified. No RT busy percentage.")


def tiled_materials(rows, presents):
    """Group labelled material draws only. Keep empty submissions in the total."""
    programs = Counter()
    marks = with_pixels = invocations = 0
    counted = True
    pixel_ms = no_pixel_ms = 0.0
    for row in rows:
        if row["category"] != "draw" or not row["program"].startswith("TL_PS_"):
            continue
        programs[row["program"]] += row["ms_per_present"]
        marks += row["complete_marks"]
        if "work" not in row:
            counted = False
            continue
        with_pixels += row["marks_with_pixels"]
        invocations += row["work"].get("ps_invocations", 0)
        pixel_ms += row["complete_ms_with_pixels"]
        no_pixel_ms += row["complete_ms_without_pixels"]
    if not programs:
        return None
    result = dict(ms_per_present=round(sum(programs.values()), 6),
                  complete_draws_per_present=round(marks/presents, 4),
                  programs_ms=dict(programs.most_common()))
    if counted:
        result.update(ps_invocations_per_present=round(invocations/presents, 4),
                      draws_with_pixels_per_present=round(with_pixels/presents, 4),
                      complete_ms_without_pixels_per_present=round(no_pixel_ms/presents, 6),
                      ms_per_million_ps_invocations=round(pixel_ms*1e6/invocations, 6) if invocations else None)
    return result


DIRECT_OPS = {"dispatch": "control", "native-dispatch": "native", "compact-dispatch": "compact"}
CLASSIFIED_OPS = {"indirect-dispatch": "control", "indirect-native-dispatch": "native"}
CLASSIFIED_RECORDS = {"compute 982f3cccd5c04294": (1, 12, 0),
                      "compute 87df99711607dd60": (1, 12, 0),
                      "compute 915ed81ea580a276": (1, 12, 0)}
SPLIT_RECORDS = {"compute " + ident: (8, 12, 0) for ident in
                 ("2dc364df5d3278b8", "f22a76fcb967ee59", "660814153af43185")}
RESOLVED_GRIDS = {"compute 5cf00dc39042edaf": (480, 270, 1),
                  "compute 39f0e9aeb156a61c": (8160, 1, 1),
                  "compute 8cb27ccf2d50c606": (32640, 1, 1)}
MATERIAL_PS = ("48e74d16cbfa45e3", "21e71a8255a23fba", "e3bcc5316b65b7b0",
               "a944b2f732760372", "1702071f810bed34", "1cd9bc634417a981")
MATERIAL_OPS = {"indirect-draw": "control", "indirect-material-draw": "decoded",
                "indirect-resolved-draw": "resolved", "indirect-rows-draw": "rows",
                "indirect-paired-draw": "paired"}
DEFERRED = "compute 577248728544d74b"
DIRECT_GRIDS = {"compute 34fb51b8a0312e82": (480, 540, 1),
                DEFERRED: (480, 270, 1),
                "compute f0c91b4d2578f5bf": (480, 270, 1),
                "compute 8cb27ccf2d50c606": (32640, 1, 1),
                "compute 117143a278e9a631": (240, 270, 1),
                "compute 488b12f581b37bfc": (480, 270, 1),
                "compute fd46520032208bed": (60, 34, 1)}
BLUR = ("compute 3d002bca51069e01", "compute f753697c1c03772b")
BLUR_GRIDS = ((240, 135, 1), (120, 68, 1), (60, 34, 1), (30, 17, 1), (15, 9, 1))


def direct_grid(program, shape):
    if program in BLUR:
        return shape in BLUR_GRIDS
    return program in DIRECT_GRIDS and DIRECT_GRIDS[program] == shape


def kernel_route(program, op, shape):
    if op == "wave-dispatch":
        if program in BLUR and shape in BLUR_GRIDS:
            return "wave"
        raise ValueError("invalid wave blur dispatch")
    if op in DIRECT_OPS and direct_grid(program, shape):
        # The one-mip companion always shares the original root signature.
        if program == DEFERRED and op == "compact-dispatch":
            raise ValueError("invalid direct dispatch for deferred")
        return DIRECT_OPS[op]
    if op in ("dispatch", "resolved-dispatch") and RESOLVED_GRIDS.get(program) == shape:
        return "control" if op == "dispatch" else "resolved"
    if CLASSIFIED_RECORDS.get(program) == shape:
        if program == "compute 982f3cccd5c04294" and op in CLASSIFIED_OPS:
            return CLASSIFIED_OPS[op]
        if op == "indirect-dispatch":
            return "control"
        if op == "indirect-resolved-dispatch" and program != "compute 982f3cccd5c04294":
            return "resolved"
    if op in ("indirect-control-parts", "indirect-resolved-parts") and SPLIT_RECORDS.get(program) == shape:
        return "resolved" if op == "indirect-resolved-parts" else "control"
    if op in ("indirect-control-parts", "indirect-resolved-parts", "resolved-dispatch", "indirect-resolved-dispatch"):
        raise ValueError("invalid resolved dispatch")
    if op == "indirect-native-dispatch":
        raise ValueError("invalid native indirect dispatch")
    return None


def direct_comparison(samples):
    """Times per complete dispatch. Avoid treating alternate frames as full-frame savings."""
    result = {}
    for (program, shape, route), calls in samples.items():
        key = program.split()[-1]
        if program in BLUR:
            key += "/" + "x".join(map(str, shape))
        indirect = program in CLASSIFIED_RECORDS or program in SPLIT_RECORDS
        layout = workload("indirect-dispatch" if indirect else "dispatch", shape)
        row = result.setdefault(key, dict(**layout, delta_ms=None))
        times = [us for us, _ in calls]
        work = [n for _, n in calls if n is not None]
        if work and len(work) != len(times):
            raise ValueError("missing direct dispatch counters")
        row[route] = dict(
            marks=len(times), mean_ms=round(sum(times)/len(times)/1000, 8),
            p95_ms=round(gpu_profile.percentile(times, .95)/1000, 8),
            cs_invocations_range=(min(work), max(work)) if work else None)
        if "control" in row and "resolved" in row:
            row["resolved_delta_ms"] = round(row["resolved"]["mean_ms"] - row["control"]["mean_ms"], 8)
        if "control" in row and "native" in row:
            row["delta_ms"] = round(row["native"]["mean_ms"] - row["control"]["mean_ms"], 8)
        if "native" in row and "wave" in row:
            row["wave_delta_ms"] = round(row["wave"]["mean_ms"] - row["native"]["mean_ms"], 8)
        if "native" in row and "compact" in row:
            row["compact_delta_ms"] = round(row["compact"]["mean_ms"] - row["native"]["mean_ms"], 8)
        if "control" in row and "compact" in row:
            row["combined_delta_ms"] = round(row["compact"]["mean_ms"] - row["control"]["mean_ms"], 8)
    return result


def material_route(program, op, shape):
    if op not in MATERIAL_OPS:
        return None
    prefix = "draws: vertex 25ebc92075b62822 + pixel "
    ident = program.removeprefix(prefix)
    allowed = MATERIAL_PS[:3] if op == "indirect-material-draw" else MATERIAL_PS
    if shape == (1, 16, 0) and program.startswith(prefix) and ident in allowed:
        return ident, MATERIAL_OPS[op]
    if op != "indirect-draw":
        raise ValueError("invalid material draw")
    return None


def material_comparison(samples):
    """Complete draws, including any decode, barrier and state restoration."""
    result = {}
    for (ident, route), calls in samples.items():
        row = result.setdefault(ident, {})
        times = [us for us, _ in calls]
        counts = [work for _, work in calls if work is not None]
        if counts and len(counts) != len(times):
            raise ValueError("missing material draw counters")
        row[route] = dict(marks=len(times), mean_ms=round(sum(times)/len(times)/1000, 8),
                          p95_ms=round(gpu_profile.percentile(times, .95)/1000, 8),
                          ps_invocations_range=(min(w[1] for w in counts), max(w[1] for w in counts)) if counts else None,
                          decode_invocations_range=(min(w[0] for w in counts), max(w[0] for w in counts)) if counts else None)
        for arm in ("decoded", "resolved", "rows", "paired"):
            if arm in row and "control" in row:
                row[arm + "_delta_ms"] = round(row[arm]["mean_ms"] - row["control"]["mean_ms"], 8)
        if "paired" in row and "resolved" in row:
            row["paired_vs_resolved_ms"] = round(row["paired"]["mean_ms"] - row["resolved"]["mean_ms"], 8)
    return result


def analyze(folder, names=None, *, dispatch_sizes=None):
    totals, samples = Counter(), defaultdict(list)
    decoded = {}
    work = defaultdict(Counter)
    empty_us = Counter()
    measured = Counter()
    manifest = folder / "manifest.json"
    info = json.loads(manifest.read_text(encoding="utf8")) if manifest.exists() else None
    draws_only = info is not None and info["env"].get("VINT_LIGHTING_PROFILE") == "3"
    pixel_us = Counter()
    pixel_marks = Counter()
    batches = []
    parts = []
    comparison = []
    spans = GatherSpans()
    direct = defaultdict(list)
    materials = defaultdict(list)
    previous = deque(maxlen=5)

    def observe(label, us, complete, counts):
        phase, name = label
        spans.observe(phase, name, us, complete)
        if not complete or phase not in PHASES:
            previous.clear()
        if phase not in PHASES:
            if parts and parts[-1] is not None:
                parts.append(None)
            if name.startswith("direct/") and name != "direct/tail":
                _, op, program, shape = decode("lit/" + name[7:])
                route = kernel_route(program, op, shape)
                if not route:
                    raise ValueError("invalid direct dispatch outside lighting")
                if program in CLASSIFIED_RECORDS:
                    unit = 64 if program == "compute 982f3cccd5c04294" else 32
                    if counts is not None and (draws_only or min(counts) < 0 or counts[0] % unit or any(counts[1:])):
                        raise ValueError("invalid classified dispatch count")
                    if counts is None and info and info["env"].get("VINT_LIGHTING_PROFILE") == "2":
                        raise ValueError("missing classified dispatch count")
                elif counts is not None:
                    raise ValueError("unexpected direct dispatch count")
                if complete:
                    direct[program, shape, route].append((us, counts[0] if counts else None))
            elif counts is not None:
                raise ValueError("lighting count outside lighting")
            return
        if name not in decoded:
            kind, op, program, shape = decode(name)
            decoded[name] = (kind, op, named(program, names), shape), program
        key, program = decoded[name]
        if key[1] == "indirect-part" and program in GATHERS and counts is not None:
            parts.append((GATHERS.index(program), key[3], counts[0] if complete else None))
        elif key[1] in COMMANDS and parts and parts[-1] is not None:
            parts.append(None)
        totals[key] += us
        expected = key[1] in COMMANDS and (not draws_only or key[0] == "draw")
        if counts is not None:
            if not expected or min(counts) < 0:
                raise ValueError("lighting counter does not match a command")
            measured[key] += 1
            if complete:
                work[key].update(dict(zip(COUNTERS, counts)))
                if key[1] == "indirect-dispatch" and key[3] == (8, 16, 0) and program in GATHERS:
                    batches.append((GATHERS.index(program), counts[0]))
                if dispatch_sizes is not None and key[0] == "dispatch":
                    dispatch_sizes.setdefault(key[2], []).append(counts[0])
                empty = not any(counts[i] for i in (0, 1, 2, 4))
                work[key]["no_shader_invocations"] += int(empty)
                if empty:
                    empty_us[key] += us
                if key[0] == "draw" and counts[1]:
                    pixel_us[key] += us
                    pixel_marks[key] += 1
        elif expected:
            measured["missing"] += 1
        material = material_route(program, key[1], key[3])
        if complete:
            if material:
                materials[material].append((us, counts))
            route = kernel_route(program, key[1], key[3])
            if route:
                direct[program, key[3], route].append((us, counts[0] if counts else None))
            if key[1] == "gather":
                comparison.append((GATHERS.index(program), GATHER_ROUTES[key[3]], us,
                                   counts[0] if counts is not None else None, gather_setup(previous, program)))
            previous.append((name, us))
            samples[key].append(us)

    data = gpu_profile.analyze(folder, observe=observe)
    graphics = data["queues"][0]
    if graphics["missing_sends"] or graphics["starts_before_send_50us"]:
        raise ValueError("incomplete graphics submissions or clock mismatch")
    n = data["presents"]
    phase = sum(graphics["phases_ms"].get(name, 0) for name in PHASES)
    if not phase or not math.isclose(sum(totals.values()) / n / 1000, phase, abs_tol=1.1e-6):
        raise ValueError("missing or inconsistent lighting phase")
    detail = any(op in COMMANDS for _, op, _, _ in totals)
    missing = measured.pop("missing", 0)
    if (measured or draws_only) and missing:
        raise ValueError("missing lighting counter")
    mode = "counters" if measured else "commands" if detail else "stretches"
    settings = {}
    if draws_only and measured:
        mode = "draw counters"
    if info is not None:
        env = info["env"]
        modes = {"stretches": "0", "commands": "1", "counters": "2", "draw counters": "3"}
        if env.get("VINT_LIGHTING_PROFILE", "0") != modes[mode]:
            raise ValueError("lighting mode differs from captured marks")
        settings = dict(sha256=info["sha256"], game=info.get("game"), history=info["history"],
                        seed_sha256=info.get("seed_sha256"),
                        env={k: v for k, v in env.items() if k not in {
                            "VINT_DATA_DIR", "VINT_INPUT_LIVE", "VINT_DRIVE_DIR", "VINT_DRIVE_DONE",
                            "VINT_CACHE_DIR", "VINT_GAME_DIR", "VINT_FSR_PATH"}})
    categories, programs, rows = Counter(), Counter(), []
    for key, us in totals.most_common():
        kind, op, program, shape = key
        if detail and kind == "pipeline":
            kind = "bind and setup"
        categories[kind] += us
        if program and (not detail or op in COMMANDS):
            programs[program] += us
        times = samples[key]
        p95 = gpu_profile.percentile(times, .95)
        rows.append(dict(category=kind, operation=op, program=program, workload=workload(op, shape),
                         ms_per_present=round(us/n/1000, 8), complete_marks=len(times),
                         marks_per_present=round(len(times)/n, 4),
                         mean_mark_ms=round(sum(times)/len(times)/1000, 8) if times else None,
                         p95_mark_ms=None if p95 is None else round(p95/1000, 8),
                         max_mark_ms=round(max(times)/1000, 8) if times else None))
        if key in measured:
            rows[-1]["work"] = dict(work[key])
            rows[-1]["work_per_present"] = {k: round(v/n, 4) for k, v in work[key].items()}
            rows[-1]["no_shader_invocations_ms_per_present"] = round(empty_us[key]/n/1000, 8)
            if kind == "draw":
                # Duration includes any waits in the draw. Never divide clipped
                # timestamps by full-command counts or charge empty draws to pixels.
                rows[-1]["marks_with_pixels"] = pixel_marks[key]
                rows[-1]["complete_ms_with_pixels"] = round(pixel_us[key]/1000, 8)
                rows[-1]["complete_ms_without_pixels"] = round((sum(times)-pixel_us[key])/1000, 8)
                rows[-1]["ms_per_million_ps_invocations"] = (
                    round(pixel_us[key]*1000/work[key]["ps_invocations"], 6) if pixel_marks[key] else None)
    return dict(mode=mode, presents=n, tiled_materials=tiled_materials(rows, n),
                direct_comparison=direct_comparison(direct),
                material_comparison=material_comparison(materials),
            gather_batches=gather_coverage(batches) if batches else None,
                gather_parts=split_coverage(parts) if parts else None,
                gather_comparison=gather_comparison(comparison) if comparison else None,
                gather_spans=spans.report() if comparison else None,
                active_graphics_ms=graphics["active_ms"], lighting_ms=phase,
                separate_phase_78_ms=sum(v for k, v in graphics["phases_ms"].items()
                                         if k.partition(":")[0] == "phase 78"),
                categories_ms=gpu_profile.metrics(categories, n),
                programs_ms=gpu_profile.metrics(programs, n), detail=rows, settings=settings)


def compare(control, trial):
    if control["mode"] != trial["mode"]:
        raise ValueError("compare matching detail modes")
    a, b = control["settings"], trial["settings"]
    if not a or not b or any(a[k] != b[k] for k in ("sha256", "game", "history")):
        raise ValueError("comparison requires matching build, game settings and history manifests")
    checked_seed = bool(a.get("seed_sha256") and b.get("seed_sha256"))
    if checked_seed and a["seed_sha256"] != b["seed_sha256"]:
        raise ValueError("comparison requires matching save seeds")
    changes = sorted(k for k in a["env"].keys() | b["env"].keys()
                     if a["env"].get(k) != b["env"].get(k))
    if set(changes) - {"VINT_SHADER_TUNE"}:
        raise ValueError(f"unexpected settings differences: {changes}")
    def delta(key):
        a, b = control[key], trial[key]
        values = {k: round(b.get(k, 0) - a.get(k, 0), 6) for k in a.keys() | b.keys()}
        return dict(sorted(values.items(), key=lambda item: (-abs(item[1]), item[0])))
    return dict(changes=changes, seed_hash_verified=checked_seed,
                lighting_ms=round(trial["lighting_ms"] - control["lighting_ms"], 6),
                categories_ms=delta("categories_ms"), programs_ms=delta("programs_ms"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--compare", type=Path, help="control capture, reports trial minus control")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--names", type=Path, help="optional VINT_SHADER_NAMES hash-tab-name file")
    parser.add_argument("--dxc", type=Path, help="SDK dxc for verifying inline queries")
    parser.add_argument("--replacements", type=Path, help="matching frozen shader-replace directory")
    args = parser.parse_args()
    names = {}
    if args.names:
        for line in args.names.read_text(encoding="utf-8-sig").splitlines():
            key, sep, name = line.partition("\t")
            if sep and name:
                names[key] = name
    if bool(args.dxc) != bool(args.replacements):
        parser.error("use --dxc and --replacements together")
    sizes = {} if args.dxc else None
    result = analyze(args.folder, names, dispatch_sizes=sizes)
    if args.dxc:
        result["inline_queries"] = ray_report(args.folder, result, args.dxc, args.replacements, sizes)
    if args.compare:
        control = analyze(args.compare, names)
        result["delta"] = compare(control, result)
        if args.dxc:
            before = ray_report(args.compare, control, args.dxc, args.replacements)
            result["delta"]["inline_command_ms"] = round(
                result["inline_queries"]["command_ms"] - before["command_ms"], 6)
    text = json.dumps(result, indent=2, allow_nan=False)
    if args.output:
        args.output.write_text(text + "\n", encoding="utf8")
    else:
        print(text)
