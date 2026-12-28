"""Rank non-lighting draws and dispatches by observed GPU time and sampled D3D12 work.

Each graphics list samples one offset out of 16 eligible marks. Work estimates
expand the corresponding counters, never the timestamps. A stretch starts at
the pipeline mark and may cover several draws or dispatches, setup or no shader work.
PS invocations include offscreen targets. Clipper counts precede visibility
tests. Neither is a count of visible pixels. Use samples, distinct lists
and largest sample share to judge coverage. Estimates for rare programs can
vary substantially between runs, especially with few sampled lists.
Use --reference with an ordinary timestamp profile for independent costs.
The reference and probe should use the same build, route and settings.
"""
import argparse
import json
import re
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path

from gpu_profile import clock, profile_window, read

STRIDE = 16
COUNTERS = ("ps_invocations", "vs_invocations", "ia_primitives",
            "ms_invocations", "ms_primitives", "clipper_invocations", "clipper_primitives",
            "cs_invocations")


class Samples:
    """Keep only G rows from gpu_profile.read's extension stream."""

    def __init__(self):
        self.lists = defaultdict(dict)

    def setdefault(self, code, default):
        # The reader appends to this result. Discard unrelated extension
        # payloads immediately, including the much larger upload stream.
        if code == "L":
            raise ValueError("use a separate profile for lighting counters")
        return self if code == "G" else default

    def append(self, record):
        if len(record) != 3 + len(COUNTERS):
            raise ValueError("unexpected work counter schema")
        sid, start, mark, *values = record
        if any(v < 0 or v >= 1 << 64 for v in record):
            raise ValueError("invalid unsigned work counter or key")
        group = self.lists[sid, start]
        if mark in group:
            raise ValueError("duplicate work counter sample")
        group[mark] = values


@dataclass
class Work:
    us: float = 0
    marks: int = 0
    complete: int = 0
    samples: int = 0
    empty: int = 0
    geometry_without_ps: int = 0
    mesh_invocations_without_ps: int = 0
    mesh_invocations_without_ps_or_clip_output: int = 0
    sampled_us: float = 0
    sampled_lists: int = 0
    last_sampled_list: int = -1
    totals: list = field(default_factory=lambda: [0] * len(COUNTERS))
    peak_ps: int = 0
    peak_cs: int = 0

    def record(self, number, us, complete, sample):
        self.us += us
        self.marks += 1
        self.complete += complete
        if complete and sample is not None:
            self.samples += 1
            self.empty += not any(sample)
            if not sample[0] and (sample[1] or sample[3]):
                self.geometry_without_ps += 1
                self.mesh_invocations_without_ps += sample[3]
                if not sample[6]:
                    self.mesh_invocations_without_ps_or_clip_output += sample[3]
            self.sampled_us += us
            if self.last_sampled_list != number:
                self.sampled_lists += 1
                self.last_sampled_list = number
            for i, value in enumerate(sample):
                self.totals[i] += value
            self.peak_ps = max(self.peak_ps, sample[0])
            self.peak_cs = max(self.peak_cs, sample[-1])

    def summary(self, n, total):
        raw = dict(zip(COUNTERS, self.totals))
        mesh = raw["ms_invocations"]
        no_ps = self.mesh_invocations_without_ps
        no_clip = self.mesh_invocations_without_ps_or_clip_output
        return dict(ms_per_present=round(self.us / n / 1000, 7),
                    work_time_pct=round(100 * self.us / total.us, 4),
                    marks=self.marks, complete_marks=self.complete,
                    samples=self.samples, sampled_lists=self.sampled_lists,
                    sampled_time_pct=round(100 * self.sampled_us / self.us, 4) if self.us else None,
                    zero_counter_samples=self.empty,
                    geometry_without_ps_samples=self.geometry_without_ps,
                    ms_invocations_without_ps_pct=round(100 * no_ps / mesh, 3) if mesh else None,
                    ms_invocations_without_ps_or_clip_output_pct=round(100 * no_clip / mesh, 3) if mesh else None,
                    sampled_ps_share_pct=(round(100 * self.totals[0] / total.totals[0], 4)
                                          if self.samples and total.totals[0] else None),
                    largest_ps_sample_pct=(round(100 * self.peak_ps / self.totals[0], 3)
                                           if self.totals[0] else None),
                    sampled_cs_share_pct=(round(100 * self.totals[-1] / total.totals[-1], 4)
                                          if self.samples and total.totals[-1] else None),
                    largest_cs_sample_pct=(round(100 * self.peak_cs / self.totals[-1], 3)
                                           if self.totals[-1] else None),
                    sampled=raw if self.samples else None,
                    mean_per_sample=({k: round(v / self.samples, 3) for k, v in raw.items()}
                                     if self.samples else None),
                    estimated_per_present=({k: round(v * STRIDE / n, 3) for k, v in raw.items()}
                                           if self.samples else None))


def read_names(path):
    names = {}
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        key, _, name = line.partition("\t")
        if not re.fullmatch("[a-f0-9]{16}", key) or key in names or not name or "\t" in name:
            raise ValueError("expected distinct 16-digit program IDs and tab-separated names")
        names[key] = re.sub(r"_[a-fA-F0-9]{8}_Wrapped$", "", name)
    if not names:
        raise ValueError("empty program names")
    return names


class MeshRecurrence:
    """Later uses of a mesh program inside complete GPU present intervals.

    A shared shader ID is only a prerequisite for exact-program reuse.
    Nothing here establishes matching arguments, buffers or transforms.
    """
    def __init__(self, labels, eligible):
        self.boundaries = {i for i, (_, name) in labels.items() if name == "layer: the present's copy"}
        self.mesh = {}
        for i in eligible:
            phase, name = labels[i]
            match = re.match(r"draws: mesh ([a-f0-9]{16})\b", name)
            if match:
                self.mesh[i] = (match[1], phase)
        self.intervals = 0
        self.previous = None
        self.current = defaultdict(float)
        self.elapsed = defaultdict(float)

    def mark(self, label, us):
        if label in self.boundaries:
            if self.previous is not None:
                self.intervals += 1
                for key, value in self.current.items():
                    self.elapsed[key] += value
                self.current.clear()
            self.previous = {}
        elif self.previous is not None and label in self.mesh:
            program, phase = self.mesh[label]
            last, other = self.previous.get(program, (None, None))
            if phase != last:
                other = last
                self.previous[program] = phase, other
            # Charge each later stretch once, to the most recent distinct
            # phase if one exists. Returning to the first phase also counts.
            category = "other_phase" if other else "same_phase" if last else "first"
            self.current[category, other, phase] += us

    def summary(self):
        if not self.intervals:
            return None
        def ms(us):
            return round(us / self.intervals / 1000, 7)

        return dict(intervals=self.intervals,
                    ms_per_interval={kind: ms(sum(v for (k, _, _), v in self.elapsed.items() if k == kind))
                                     for kind in ("first", "same_phase", "other_phase")},
                    phase_pairs=[dict(source=src, destination=dst, ms_per_interval=ms(us))
                                 for (kind, src, dst), us in sorted(self.elapsed.items(), key=lambda r: -r[1])
                                 if kind == "other_phase"])


def collect(folder, *, probe, names):
    path, lo, hi, frames = profile_window(folder)
    stats = Samples()
    sends, _, labels, _, samples, lists, _ = read(path, lo, hi, stats)
    if probe and not stats.lists:
        raise ValueError("missing work counters")
    if not probe and stats.lists:
        raise ValueError("reference includes work counters")
    wall, scale, error = clock(samples[0])
    if error > 50:
        raise ValueError("unreliable graphics clock calibration")
    batch = lists[0]
    if wall(min(t[0] for t in batch)) > lo or wall(max(t[1] for t in batch)) < hi:
        raise ValueError("incomplete graphics timeline")

    eligible = {index: "draw" if name.startswith("draws: ") else "compute"
                for index, (phase, name) in labels.items()
                if phase not in ("phase 1", "phase 1: lighting")
                and name.startswith(("draws: ", "compute "))}
    total = Work()
    kinds, phases, programs = defaultdict(Work), defaultdict(Work), defaultdict(Work)
    producers = defaultdict(Work)
    families = defaultdict(Work)
    pipelines = defaultdict(Work)
    members = defaultdict(set)
    family_keys = {}
    # Keep mesh/vertex pipelines together across phases and pixel variants.
    # Each stretch belongs to exactly one producer including compute.
    groups = {}
    for label, kind in eligible.items():
        phase, name = labels[label]
        producer = name.removeprefix("draws: ").split(" + ", 1)[0]
        groups[label] = (total, kinds[kind], phases[phase], programs[phase, name], producers[producer])
        if names:
            # Stage views overlap. Charge the full stretch to each stage
            # separately, never apportion elapsed time using invocations.
            family_keys[label] = []
            for stage, key in re.findall(r"\b(mesh|vertex|pixel|compute) ([a-f0-9]{16})\b", name):
                family = stage, names.get(key, key)
                groups[label] += (families[family],)
                family_keys[label].append((family, key))
            # Exactly one bucket per mark, even for depth-only pipelines
            # and unrecognised stages. Preserve the producer/consumer pair.
            pair = tuple(f"{stage} {family}" for (stage, family), _ in family_keys[label])
            groups[label] += (pipelines[pair or (name,)],)
    joined = set()
    recurrence = MeshRecurrence(labels, eligible)
    # Readback order can differ from execution order on the graphics queue.
    for number, (start, end, sid, data) in enumerate(sorted(batch, key=lambda row: row[0])):
        key = sid, start
        if key in joined:
            raise ValueError("ambiguous sampled list")
        marks = stats.lists.pop(key, None)
        if marks is not None:
            joined.add(key)
        a, b = wall(start), wall(end)
        if b <= lo or a >= hi:
            continue
        send = sends.get((0, sid))
        if not send or not send[0] or wall(send[0]) > a + 50:
            raise ValueError("missing or late graphics submission")
        inside = lo <= a and b <= hi
        cursor = start
        positions = []
        for index, part in enumerate(data.split(b"\t")):
            label, ticks = map(int, part.split(b":"))
            if ticks < 0 or cursor + ticks > end or label not in labels:
                raise ValueError("invalid work timeline")
            if label in eligible:
                positions.append(index)
                if inside:
                    us, complete = ticks * scale, True
                else:
                    left, right = wall(cursor), wall(cursor + ticks)
                    us = min(hi, right) - max(lo, left)
                    complete = lo <= left and right <= hi
                # A boundary can split time but cannot split invocations.
                if us > 0 or complete:
                    sample = marks.get(index) if marks else None
                    if label in family_keys:
                        for family, key in family_keys.pop(label):
                            members[family].add(key)
                    if complete and label in recurrence.mesh:
                        recurrence.mark(label, us)
                    for row in groups[label]:
                        row.record(number, us, complete, sample)
            elif label in recurrence.boundaries and (inside or lo <= wall(cursor) <= hi):
                recurrence.mark(label, 0)
            cursor += ticks
        if marks:
            first = min(marks)
            if (first not in positions[:STRIDE]
                    or set(positions[positions.index(first)::STRIDE]) != marks.keys()):
                raise ValueError("work counter on wrong mark or incomplete sampling")
        elif probe and len(positions) >= STRIDE:
            raise ValueError("missing samples on graphics list")
    if stats.lists:
        raise ValueError("orphan work counter sample")
    if (probe and not total.samples) or not total.us:
        raise ValueError("no complete work samples in window")

    n = len(frames)

    def ranked(groups):
        return sorted(((k, row) for k, row in groups.items() if row.marks),
                      key=lambda item: (-item[1].us, item[0]))

    return dict(presents=n, sample_stride=STRIDE, calibration_p99_us=error,
                mesh_recurrence=recurrence.summary(),
                total=total.summary(n, total),
                kinds=[dict(kind=k, **v.summary(n, total)) for k, v in ranked(kinds)],
                phases=[dict(phase=k, **v.summary(n, total)) for k, v in ranked(phases)],
                producers=[dict(producer=k, **v.summary(n, total)) for k, v in ranked(producers)],
                families=[dict(stage=k[0], family=k[1], ids=sorted(members[k]), **v.summary(n, total))
                          for k, v in ranked(families)],
                pipelines=[dict(stages=list(k), **v.summary(n, total)) for k, v in ranked(pipelines)],
                programs=[dict(phase=k[0], program=k[1], **v.summary(n, total))
                          for k, v in ranked(programs)])


def match_profiles(folder, reference):
    # Archived raw traces can be inspected without manifests. Never pair
    # such a trace with a verified walk, or ignore a conflicting manifest.
    paths = [p / "manifest.json" for p in (folder, reference)]
    if not any(p.exists() for p in paths):
        return False
    runs = []
    for path, flag in zip(paths, ("1", "0")):
        if not path.is_file() or not (path.parent / "verified").is_file():
            raise ValueError("missing profile manifest or save verification")
        data = json.loads(path.read_text(encoding="utf8"))
        env = data["env"]
        if (data["mode"] != "profile" or env.pop("VINT_DRAW_WORK", "0") != flag
                or env.get("VINT_LIGHTING_PROFILE", "0") != "0"):
            raise ValueError("expected sampled and ordinary profiles")
        for key in ("VINT_DATA_DIR", "VINT_INPUT_LIVE", "VINT_DRIVE_DIR", "VINT_DRIVE_DONE"):
            env.pop(key, None)
        if not re.fullmatch("[0-9a-f]{64}", data.get("seed_sha256") or ""):
            raise ValueError("missing profile seed hash")
        runs.append((data["sha256"], data["seed_sha256"], data["game"], data["history"], data["args"], env,
                     (path.parent / "walk-setup.json").exists()))
    if runs[0] != runs[1]:
        raise ValueError("different executable, seed, game, history, settings or approach")
    return True


def report(folder, reference=None, names=None):
    matched = reference is not None and match_profiles(folder, reference)
    result = collect(folder, probe=True, names=names)
    if reference is None:
        return result
    ref = collect(reference, probe=False, names=names)
    result["matched_manifests"] = matched
    result["reference_presents"] = n = ref["presents"]
    result["reference_calibration_p99_us"] = ref["calibration_p99_us"]
    result["reference_mesh_recurrence"] = ref["mesh_recurrence"]

    def attach(row, baseline):
        # A missing program is not a zero-time measurement. Keep both
        # occurrence rates so a route mismatch remains visible.
        row["reference_ms_per_present"] = baseline["ms_per_present"] if baseline else None
        row["reference_marks_per_present"] = round(baseline["marks"] / n, 5) if baseline else None
        row["marks_per_present"] = round(row["marks"] / result["presents"], 5)

    attach(result["total"], ref["total"])
    for table, keys in (("kinds", ("kind",)), ("phases", ("phase",)), ("producers", ("producer",)),
                        ("programs", ("phase", "program")), ("families", ("stage", "family")),
                        ("pipelines", ("stages",))):
        def identity(row):
            return tuple(row["stages"]) if table == "pipelines" else tuple(row[k] for k in keys)

        lookup = {identity(row): row for row in ref[table]}
        for row in result[table]:
            attach(row, lookup.pop(identity(row), None))
        result[table].sort(key=lambda r: -(r["reference_ms_per_present"] or 0))
        if table != "families":
            result[table + "_only_in_reference_ms"] = round(sum(r["ms_per_present"] for r in lookup.values()), 7)
            result[table + "_only_in_probe_ms"] = round(sum(
                r["ms_per_present"] for r in result[table] if r["reference_ms_per_present"] is None), 7)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--reference", type=Path, help="matching ordinary profile with counters off")
    parser.add_argument("--names", type=Path, help="private VINT_SHADER_NAMES TSV for overlapping stage families")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    text = json.dumps(report(args.folder, args.reference, read_names(args.names) if args.names else None),
                      indent=2, allow_nan=False)
    if args.output:
        args.output.write_text(text + "\n", encoding="utf8")
    else:
        print(text)
