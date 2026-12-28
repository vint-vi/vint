"""Read VINT's in-game JSONL profile. Python 3.10+, offline, no dependencies.
Print a Markdown report or --json. With no path use the newest capture
under logs/profiles in the current working directory.
"""
from __future__ import annotations

import argparse
from array import array
from bisect import bisect_left, bisect_right
from collections import Counter
from dataclasses import dataclass, field
import hashlib
import heapq
import json
import math
from pathlib import Path
import statistics
import sys

SECOND = 1_000_000
MIB = 1 << 20
SETTINGS = ("upscaler", "fsr", "sizes", "fg", "multiplier", "rr_requested", "dof",
            "vignette", "taa", "haze", "hud")
COSTS = {
    "present_us": "Title Present path", "pace_us": "Frame pacing",
    "pipeline_us": "Pipeline requests", "prepare_us": "Submission preparation",
    "wait_us": "Submission waits", "copy_us": "CPU copy", "back_us": "Copy-back",
    "texture_us": "Texture submission", "slots_us": "Texture slots",
    "heap_us": "Indexed buffer pass", "remap_wait_us": "Remap waits",
    "remap_us": "Remap work", "io_us": "Storage workers", "io_queue_us": "Storage queue",
    "idle_us": "Tracked queue idle", "idle_submit_us": "Idle during submission",
    "sync_us": "Synchronous settle", "value_us": "Value wait", "stale_us": "Stale data",
    "read_us": "Read settle", "step_us": "Internal step", "backlog_us": "Flight limit",
    "fence_us": "Blocking fence",
}
RUNTIME_V1 = ("v1_compare_pieces", "v1_shared_pieces", "v1_relay_ready", "v1_clean_plans",
              "v1_fallback_batches", "v1_direct_bytes", "v1_bypass", "v1_plane_pairs",
              "v1_fetch_bytes", "v1_fallback_bytes", "v1_blocked_ready")
RUNTIME_V2 = (
    "v2_stream_starts",
    "v2_queue_old",
    "v2_texture_jobs",
    "v2_texture_bytes",
    "v2_io_read_us",
    "v2_io_decode_us",
    "v2_io_land_us",
    "v2_io_store_us",
    "v2_io_stored",
    "v2_buffer_skips",
    "v2_buffer_views",
    "v2_buffer_join_us",
    "v2_buffer_refresh_us",
    "v2_pace_misses",
    "v2_pace_hold_us",
    "v2_pace_drain_us",
    "v2_pace_frames",
    "v2_early_batches",
    "v2_flight_waits",
    "v2_gpu_graphics_us",
    "v2_gpu_compute_us",
    "v2_gpu_lists",
)
RUNTIME_V3 = (
    "v3_both_us", "v3_graphics_wait_us", "v3_compute_wait_us",
    "v3_file_read_us",
    "v3_memory_copy_us",
    "v3_store_hit_us",
    "v3_store_miss_us",
    "v3_store_hits",
    "v3_store_misses",
    "v3_age_under_1ms",
    "v3_age_1_4ms",
    "v3_age_4_16ms",
    "v3_age_over_16ms",
    "v3_status_us",
    "v3_status_count",
    "v3_coalesced_reads",
    "v3_decode_deferred",
    "v3_texture_prefetch",
    "v3_texture_reuse",
    "v3_texture_batches",
    "v3_texture_prep_us",
    "v3_pace_presents",
    "v3_pace_late_us",
    "v3_pace_early_us",
    "v3_pace_pending",
    "v3_pace_samples",
    "v3_display_intervals",
    "v3_display_us",
    "v3_display_skips",
    "v3_display_invalid",
    "v3_gpu_light_us",
    "v3_gpu_reflect_us",
    "v3_gpu_gi_us",
    "v3_gpu_geometry_us",
    "v3_gpu_shadow_us",
    "v3_gpu_volume_us",
    "v3_gpu_post_us",
    "v3_gpu_scale_us",
    "v3_gpu_layer_us",
    "v3_gpu_barrier_us",
    "v3_gpu_other_us",
    "v3_gpu_overflow",
)
RUNTIME_V4 = (
    "v4_geometry_saved",
    "v4_lighting_saved",
    "v4_rt_decode_saved",
    "v4_texture_saved",
    "v4_early_prefix",
    "v4_prefix_lists",
    "v4_window_wait_us",
    "v4_stream_relaxed",
    "v4_stream_urgent",
    "v4_gpu_sampled",
    "v4_gpu_truncated",
)
RUNTIME_V5 = (
    "v5_geometry_hits",
    "v5_lighting_hits",
    "v5_resolve_batches",
    "v5_structure_hits",
    "v5_texture_plans",
    "v5_rows_reused",
    "v5_slot_batches",
    "v5_ready_releases",
    "v5_lock_us",
    "v5_plan_us",
    "v5_sweep_us",
    "v5_dependency_us",
    "v5_drain_us",
    "v5_queued_lists",
    "v5_empty_starts",
    "v5_submissions",
    "v5_hitches",
)
RUNTIME_V6 = (
    "v6_geometry_hits",
    "v6_indexed_hits",
    "v6_probe_hits",
    "v6_gather_hits",
    "v6_opaque_hits",
    "v6_glass_hits",
    "v6_resolve_hits",
    "v6_predicted",
    "v6_predicted_hits",
    "v6_predicted_misses",
    "v6_retired_batches",
    "v6_inline_batches",
    "v6_sweep_pages",
    "v6_remakes_saved",
    "v6_waiting_batches",
    "v6_prepared",
    "v6_lists",
    "v6_record_us",
    "v6_closed_us",
    "v6_record_spread_us",
    "v6_ready_idle",
    "v6_idle_prep_us",
    "v6_descriptor_us",
    "v6_geometry_us",
)
RUNTIME_V7 = (
    "v7_geometry_hits",
    "v7_probe_hits",
    "v7_gather_hits",
    "v7_opaque_hits",
    "v7_glass_hits",
    "v7_resolve_hits",
    "v7_land_jobs",
    "v7_land_us",
    "v7_visible_us",
    "v7_slot_batches",
    "v7_slot_clean_us",
    "v7_slot_return_us",
    "v7_slot_take_us",
    "v7_indexed_hits",
    "v7_demands",
    "v7_predicted",
    "v7_ready",
    "v7_promoted",
    "v7_repeats",
    "v7_prefixes",
    "v7_released",
    "v7_preplanned",
    "v7_merged",
    "v7_gate_wakes",
    "v7_land_splits",
    "v7_visible_jobs",
    "v7_slot_count",
)
RUNTIME_V8 = (
    "v8_geometry_hits",
    "v8_local_hits",
    "v8_classified_hits",
    "v8_materials_hits",
    "v8_spatial_hits",
    "v8_glass_hits",
    "v8_checker_hits",
    "v8_structure_hits",
    "v8_structure_misses",
    "v8_cleanup_hits",
    "v8_cleanup_misses",
    "v8_burst_urgent",
    "v8_burst_deferred",
    "v8_detile_jobs",
    "v8_detile_bytes",
    "v8_detile_us",
    "v8_age_us",
    "v8_ready_groups",
    "v8_ready_lists",
    "v8_wait_read_us",
    "v8_wait_limit_us",
    "v8_wait_other_us",
    "v8_idle_ready_us",
    "v8_idle_empty_us",
    "v8_close_plans",
    "v8_steps_skipped",
    "v8_submit_us",
    "v8_age_samples",
    "v8_detile_stolen",
    "v8_detile_inline",
)

RUNTIME_V9 = (
    "v9_geometry_changes",
    "v9_local_changes",
    "v9_classified_changes",
    "v9_materials_changes",
    "v9_spatial_changes",
    "v9_glass_changes",
    "v9_checker_changes",
    "v9_shadows_changes",
    "v9_urgent",
    "v9_throttled",
    "v9_land_jobs",
    "v9_land_bytes",
    "v9_land_us",
    "v9_land_inline",
    "v9_barriers_saved",
    "v9_geometry_reused",
    "v9_geometry_misses",
    "v9_blocks_skipped",
    "v9_runs_skipped",
)

TOTALS = RUNTIME_V9 + RUNTIME_V8 + RUNTIME_V1 + RUNTIME_V2 + RUNTIME_V3 + RUNTIME_V4 + RUNTIME_V5 + RUNTIME_V6 + RUNTIME_V7 + ("draws", "dispatches", "draw_drops", "submits", "completions", "errors",
          "warnings", "pipelines_new", "pipelines_cached", "shader_hits", "shader_misses",
          "io_requests", "io_errors", "io_bytes", "io_refused", "copy_bytes", "back_bytes")
IDLE = {"idle_us", "idle_submit_us"}


def distribution(values):
    """Nearest-rank percentiles. Lows use the mean time of the slowest ceil(n*p)."""
    ordered = sorted(values)
    n = len(ordered)
    if not n:
        return {"count": 0, "fps": None, "low_1": None, "low_01": None}

    def low(denom):
        k = (n + denom - 1) // denom
        return round(SECOND * k / sum(ordered[-k:]), 4) if n >= denom else None

    median = statistics.median(ordered)
    threshold = max(2 * median, median + 4000)
    elapsed = sum(ordered)
    variance = statistics.pvariance(ordered) / 1_000_000
    return {
        "variance_ms2": round(variance, 6), "stddev_ms": round(math.sqrt(variance), 4),
        "count": n, "seconds": elapsed / SECOND, "fps": round(n * SECOND / elapsed, 4),
        "low_1": low(100), "low_01": low(1000), "median_ms": median / 1000,
        "p95_ms": ordered[math.ceil(.95 * n) - 1] / 1000,
        "p99_ms": ordered[math.ceil(.99 * n) - 1] / 1000,
        "max_ms": ordered[-1] / 1000, "stutter_threshold_ms": threshold / 1000,
        "stutters": n - bisect_right(ordered, threshold),
        **{f"over_{ms}ms": n - bisect_left(ordered, ms * 1000) for ms in (50, 100, 250, 500)},
    }


@dataclass
class Stream:
    # Only retain compact interval data for long recordings. Compute detailed
    # costs in a second pass once the slowest 1% and marker range are known.
    times: array = field(default_factory=lambda: array("Q"))
    durations: array = field(default_factory=lambda: array("Q"))
    previous: tuple | None = None
    excluded: Counter = field(default_factory=Counter)
    crossed: int = 0
    edges: bytearray = field(default_factory=bytearray)
    adjacent: bool = False

    def push(self, t, seq, flags, mask, reset=False, failed=False, generated=None):
        was = self.previous
        self.previous = t, seq, flags, failed, generated
        crossed, self.crossed = self.crossed, 0
        if was is None:
            return
        start, last, previous_flags, previous_failed, prior_gen = was
        if t < start:
            raise ValueError("out-of-order timestamps within a stream")
        adjacent, self.adjacent = self.adjacent, False
        if reset or seq != last + 1 or previous_failed or failed or t == start:
            self.excluded["discontinuous"] += 1
        elif (previous_flags | flags | crossed) & mask:
            self.excluded["menu_or_background"] += 1
        else:
            self.times.append(t)
            self.durations.append(t - start)
            if generated is not None:
                # Mark the second half only if the previous interval was scored.
                edge = 2 * int(prior_gen) + int(generated)
                self.edges.append(0 if edge == 2 and not adjacent else edge)
                self.adjacent = True

    def midpoint(self, left, right):
        """Only complete original -> generated -> original triplets."""
        lo, hi = self.region(left, right)
        errors = []
        for i in range(lo + 1, hi):
            if self.edges[i-1] != 1 or self.edges[i] != 2:
                continue
            a, b = self.durations[i-1], self.durations[i]
            errors.append((a - b) / 2000)
        if not errors:
            return {"count": 0}
        absolute = sorted(map(abs, errors))
        return dict(count=len(errors), median_signed_ms=statistics.median(errors),
                    median_abs_ms=statistics.median(absolute),
                    p95_abs_ms=absolute[math.ceil(.95 * len(errors)) - 1])

    def region(self, left, right):
        # Both ends of a scored interval must be inside the requested slice.
        lo = bisect_left(self.times, left)
        hi = bisect_right(self.times, right)
        if lo < hi and self.times[lo] - self.durations[lo] < left:
            lo += 1
        return lo, hi

    def stats(self, left, right):
        lo, hi = self.region(left, right)
        return distribution(self.durations[lo:hi])


def read_capture(path, mask):
    frames, swaps = Stream(), Stream()
    groups = []
    gaps = []
    rejected = []
    marks, samples, stalls, pipelines, warnings = [], [], [], [], []
    digest = hashlib.sha256()
    header = end = None
    lost = gap_errors = generated = proxy_generated = 0
    partial = False
    last_us = 0
    counts = Counter()
    with path.open("rb") as f:
        for line, raw in enumerate(f, 1):
            digest.update(raw)
            if not raw.endswith(b"\n"):
                partial = True
                break
            try:
                row = json.loads(raw)
                kind = row["type"]
                if line == 1:
                    if kind != "profile" or row.get("version") != 1:
                        raise ValueError("expected VINT profile version 1")
                    fields = row["fields"]
                    if (not isinstance(fields, list) or len(fields) != len(set(fields))
                            or not {"present", "first", "flags"}.issubset(fields)):
                        raise ValueError("invalid frame schema")
                    pi, fi, bi = (fields.index(k) for k in ("present", "flags", "first"))
                    header = row
                    continue
                if end is not None:
                    raise ValueError("data after end of capture")
                t = row["t_us"]
                if type(t) is not int or t < 0:
                    raise ValueError("invalid elapsed time")
                last_us = max(last_us, t)
                counts[kind] += 1
                lost = max(lost, row.get("lost", 0))
                if kind == "frame":
                    v = row["v"]
                    if len(v) != len(fields) or not all(type(x) is int and x >= 0 for x in v):
                        raise ValueError("frame does not match header")
                    frames.push(t, v[pi], v[fi], mask, reset=v[bi])
                elif kind == "swap":
                    failed = row["result"] != 0
                    gap_errors += failed
                    generated += bool(row["generated"]) and not failed
                    proxy_generated += bool(row.get("proxy_generated")) and not failed
                    swaps.push(t, row["seq"], row["flags"], mask, failed=failed,
                               generated=bool(row["generated"]))
                elif kind == "mark":
                    marks.append(row)
                elif kind == "group":
                    stages = row["stages_us"]
                    if (not isinstance(stages, list) or len(stages) != 8
                            or any(type(v) is not int or v < 0 for v in
                                   [*stages, row["id"], row["lists"], row["queue"], row["token"]])
                            or stages != sorted(stages) or stages[-1] != t):
                        raise ValueError("invalid group timeline")
                    groups.append((row["id"], row["queue"], row["lists"], *stages))
                elif kind == "gpu_gap":
                    if any(type(row[k]) is not int or row[k] < 0
                           for k in ("token", "idle_us", "busy_us", "ready", "waiting")):
                        raise ValueError("invalid GPU gap")
                    gaps.append(row)
                elif kind == "rejected":
                    if not isinstance(row["reason"], str) or not isinstance(row["key"], str):
                        raise ValueError("invalid rejection")
                    rejected.append(row)
                elif kind == "pipeline":
                    pipelines.append(row)
                elif kind in ("foliage", "foliage_window"):
                    # Buffer snapshots arrive after the GPU fence. They do
                    # not advance either presentation stream.
                    continue
                elif kind == "gpu_watchdog":
                    warnings.append(t)
                elif kind in ("menu", "sample", "stall"):
                    flags = 1 if kind == "menu" else row.get("flags", 0)
                    # Include transitions observed during a long interval,
                    # even when focus returned before its closing present.
                    frames.crossed |= flags
                    swaps.crossed |= flags
                    if kind == "sample":
                        samples.append(row)
                    elif kind == "stall":
                        stalls.append(row)
                elif kind == "end":
                    if any(row[k + "s"] != counts[k] for k in ("frame", "swap", "mark")):
                        raise ValueError("footer count mismatch")
                    end = row
                else:
                    raise ValueError(f"unexpected record type {kind!r}")
            except (TypeError, ValueError, OverflowError, KeyError, IndexError) as exc:
                raise ValueError(f"line {line}: {exc}") from exc
    if not header:
        raise ValueError("missing complete VINT profile header")
    metadata = dict(groups=groups, gpu_gaps=gaps, rejected=rejected, sha256=digest.hexdigest(), header=header, lost=lost,
                    partial_line=partial, duration_s=last_us / SECOND,
                    status=end["reason"] if end and not partial else "incomplete",
                    swap_errors=gap_errors, generated_swaps=generated, proxy_generated=proxy_generated,
                    excluded={"title": dict(frames.excluded), "swap": dict(swaps.excluded)},
                    records=dict(counts), gpu_warnings=warnings)
    return metadata, frames, swaps, marks, samples, stalls, pipelines


def stall_episodes(rows):
    """A gap that never ended is still evidence. Don't invent an ending frame."""
    groups = []
    for row in rows:
        start = row["t_us"] - row["gap_us"]
        if not groups or abs(groups[-1]["start_us"] - start) > 2:
            groups.append(dict(start_us=start, gap_ms=0, wait_ms={}, flags=0,
                               submitted=row["submitted"], finished=row["finished"]))
        g = groups[-1]
        g["gap_ms"] = max(g["gap_ms"], row["gap_us"] / 1000)
        g["flags"] |= row["flags"]
        g["last"] = {k: v for k, v in row.items() if k != "waits"}
        for name, ms in row["waits"]:
            g["wait_ms"][name] = max(g["wait_ms"].get(name, 0), ms)
    return sorted(groups, key=lambda g: -g["gap_ms"])


def sample_stats(samples, pool_names=()):
    settings = []
    last = None
    stats = {}
    for s in samples:
        current = {k: s.get(k) for k in SETTINGS}
        if current != last:
            settings.append(dict(t_us=s["t_us"], **current))
            last = current
    for key in ("process_pct", "submit_pct", "top_pct", "shared", "resident", "commit", "free"):
        values = [s[key] for s in samples if s.get(key) is not None]
        if values:
            if key.endswith("_pct"):
                stats["peak_" + key] = max(values)
            elif key == "free":
                stats["min_free_mib"] = min(values) / MIB
            else:
                stats[f"peak_{key}_mib"] = max(values) / MIB
    # A budget is the last existing DXGI reading, not a new query. Omit
    # stale readings when the title progressed more than 120 origin tokens.
    room = [(s["vram_budget"] - s["vram_used"]) / MIB for s in samples
            if s.get("vram_budget") and 0 <= s["token"] - s["vram_token"] <= 120]
    if room:
        stats["min_headroom_mib"] = min(room)
    # Use one contemporaneous snapshot. Summing independent peaks can
    # greatly overstate VRAM consumption on a streaming route.
    snapshots = [s for s in samples if s.get("vram_budget") and pool_names
                 and len(s.get("vram_pools", ())) == len(pool_names)
                 and 0 <= s["token"] - s["vram_token"] <= 120]
    if snapshots:
        low = min(snapshots, key=lambda s: s["vram_budget"] - s["vram_used"])
        stats["pressure"] = dict(
            time_s=low["t_us"] / SECOND, pack=low["vram_pack"],
            pools_mib={k: v / MIB for k, v in zip(pool_names, low["vram_pools"])},
            free_mib=low["heap_free"] / MIB, streamed_free_mib=low["stream_free"] / MIB)
        if len(snapshots) >= 2:
            first, last = snapshots[0], snapshots[-1]
            stats["mip_evicted_mib"] = (last["mip_evicted_bytes"] - first["mip_evicted_bytes"]) / MIB
            stats["cold_groups"] = last["cold_groups"] - first["cold_groups"]
    return stats, settings


def details(path, fields, frames, lo, hi, top, digest):
    if lo >= hi:
        return [], {}, {}
    n = hi - lo
    k = (n + 99) // 100
    slow = heapq.nlargest(max(k, top), range(lo, hi), key=frames.durations.__getitem__)
    tail = {frames.times[i] for i in slow[:k]}
    worst = {frames.times[i]: frames.durations[i] for i in slow[:top]}
    rows = []
    costs = [(idx, label) for idx, label in enumerate(fields) if label in COSTS or label in TOTALS]
    clock = fields.index("clocked") if "clocked" in fields else None
    drops = fields.index("draw_drops") if "draw_drops" in fields else None
    activity = ("pipeline_requests", "pipeline_us", "pipeline_queue", "pipeline_active",
                "pipelines_new", "pipelines_cached")
    indicators = [fields.index(k) for k in activity] if set(activity) <= set(fields) else []
    quiet_drops = quiet_intervals = 0
    affected = peak = 0
    peak_time = None
    aggregates = [Counter(), Counter()]
    check = hashlib.sha256()
    i = lo
    with path.open("rb") as f:
        for raw in f:
            check.update(raw)
            if i >= hi or not raw.endswith(b"\n"):
                continue
            row = json.loads(raw)
            if row["type"] != "frame" or row["t_us"] != frames.times[i]:
                continue
            t = row["t_us"]
            v = row["v"]
            if drops is not None and v[drops]:
                affected += 1
                if indicators and not any(v[j] for j in indicators):
                    quiet_drops += v[drops]
                    quiet_intervals += 1
                if v[drops] > peak:
                    peak, peak_time = v[drops], t / SECOND
            sums = aggregates[int(t in tail)]
            sums["count"] += 1
            sums["clocked"] += int(clock is not None and bool(v[clock]))
            for idx, key in costs:
                sums[key] += v[idx]
            if t in worst:
                rows.append(dict(t_us=t, interval_ms=worst[t] / 1000, frame=dict(zip(fields, v))))
            i += 1
    if i != hi or check.hexdigest() != digest:
        raise ValueError("capture changed during analysis, retry after stopping it")
    regular, outliers = aggregates
    total = regular + outliers
    combined = {name: total[name] for name in TOTALS if name in fields}
    combined["clocked"] = total["clocked"]
    if drops is not None:
        combined.update(drop_intervals=affected, peak_drops=peak, peak_drop_s=peak_time)
        if indicators:
            combined.update(drops_without_pipeline_activity=quiet_drops,
                            drop_intervals_without_pipeline_activity=quiet_intervals)
    means = {}
    for key in COSTS:
        denom = "clocked" if key in IDLE else "count"
        if key not in fields or not total[denom]:
            continue
        def ms(group):
            return round(group[key] / group[denom] / 1000, 4) if group[denom] else None
        means[key] = dict(mean_ms=ms(total), regular_ms=ms(regular), tail_ms=ms(outliers))
    return sorted(rows, key=lambda r: -r["interval_ms"]), means, combined


def foliage_summary(path, left, right, digest):
    """Count sampled commands by record time, including late GPU completions."""
    shaders, outcomes, gpu, failures = Counter(), Counter(), Counter(), Counter()
    zero = clipped = empty = views = evicted = 0
    check = hashlib.sha256()
    with path.open("rb") as stream:
        for raw in stream:
            check.update(raw)
            if not raw.endswith(b"\n"):
                continue
            row = json.loads(raw)
            if row["type"] not in ("foliage", "foliage_window") or not left <= row["t_us"] <= right:
                continue
            if row["type"] == "foliage_window":
                evicted += row["evicted"]
                continue
            if row["gpu"] == "other_shader":
                failures[row["key"]] += 1
                continue
            shaders[row["shader"]] += 1
            outcomes[row["outcome"]] += 1
            gpu[row["gpu"]] += 1
            if row["gpu"] != "ok":
                continue
            views += len(row["views"])
            if row["kind"] == "mesh_indirect":
                maximum = row["dims"][0]
                count = maximum if row["count"] is None else min(row["count"], maximum)
                zero += count == 0
                clipped += count > len(row["xyz"])
                empty += sum(0 in xyz for xyz in row["xyz"])
    if check.hexdigest() != digest:
        raise ValueError("capture changed during foliage analysis")
    return dict(shaders=dict(shaders), outcomes=dict(outcomes), gpu=dict(gpu),
                zero_count=zero, truncated_mesh=clipped, zero_dimension=empty,
                views=views, evicted=evicted, other_failures=dict(failures))


# Hashes from the corresponding shaders/replace sources.
V4_NAMES = {
    "compute 08e50a381bf0a55d": "RaytraceVBuffer_RayBinning_ShaderBinning_Shared",
    "compute 0f9382de73901605": "ScreenProbes_TraceRays_BVH_Shared_ShaderBinning",
    "compute 0fa0a1fcb90a8d21": "RaytraceVBuffer_ShaderBinning",
    "compute 1250dc0656b3c091": "RTShadowTrace32TemporalHQ_Tiled",
    "compute 17829ac71aab4e8d": "CS_RTDistantShadowTraceTemporalUpsample4X32_Tiled",
    "compute 1aa247ed3653b616": "water_shading:CS_TransmissionVolumetrics_GenerateTiles",
    "compute 221925bf9ed4e06e": "RTShadowTrace32TemporalHQ_OneOver8RPP_TiledFarOnly",
    "compute 22f3f0f74693bff9": "RTShadowTrace32TemporalHQ_OneOver4RPP_TiledFarOnly",
    "compute 306e8053bb5c7b83": "ScreenProbes_TraceRays_RayBinning_BVH_Shared_ShaderBinning_WithFar",
    "compute 32ed072b9f845048": "LaserLightShadowRaytracing",
    "compute 3592426e3e9142d8": "Primary_GatherVBuffer_WithFar",
    "compute 36f04a4ed0ad1d9b": "GatherAlphaVBuffer_WithFar",
    "compute 381ef16494cc782d": "RaytraceVBuffer_ShaderBinning_WithFar",
    "compute 3adb6fc86da11a5b": "ScreenProbes_TraceRays_RayBinning_BVH_Shared_ShaderBinning",
    "compute 3d121c93c7f9a057": "GatherAlphaVBuffer",
    "compute 41d9434155880e8a": "RaytraceVBuffer_RayBinning_ShaderBinning_Mixed",
    "compute 43ce3255529b200a": "RTShadowTrace32TemporalHQ",
    "compute 4e816e1ef600ddcf": "TraceShadowRays_Fullres",
    "compute 51ada146938b49a2": "RaytraceShadows_Shared",
    "compute 534b3645dd344ab2": "RTShadowTrace32HQ_TiledFarOnly",
    "compute 559d9f0184e15fe3": "CS_TraceShadowRays_Checkerboard",
    "compute 5f13c9550dc4ab39": "IrradianceCache_ShadowTrace",
    "compute 6871d6e4b3ac9a10": "CS_TransmissionVolumetrics",
    "compute 693d1d787d4a22eb": "RTShadowTrace32TemporalHQ_OneOver4RPP_Tiled",
    "compute 6d7fe7745ab9c6d8": "RaytraceVBuffer_RayBinning_ShaderBinning_Mixed_WithFar",
    "compute 7ec122fc9eedf367": "RTShadowTrace32TemporalHQ_OneOver8RPP_Tiled",
    "compute 813783478ebb80e6": "RTShadowTrace32TemporalHQ_TiledFarOnly",
    "compute 881646f629ed5b13": "RTShadowTrace32HQFarOnly",
    "compute 8e5d070d8d4793ea": "RaytraceVBuffer_RayBinning_ShaderBinning_Shared_WithFar",
    "compute 926c46bab3b86bd6": "CS_TransmissionVolumetricsSubmerged",
    "compute 9701445db7a7e2f9": "RTShadowTrace32TemporalHQ_OneOver4RPPFarOnly",
    "compute 9ac4b1d124bf5473": "ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning",
    "compute 9ad3577822ed8af2": "RTShadowTrace32TemporalHQ_OneOver4RPP",
    "compute a10179ab7eda0dc3": "CS_TransmissionVolumetrics_VolumePortalsOnly",
    "compute a1b20bc47e3c9597": "CS_RTDistantShadowTrace32_Tiled_d6296256_Wrapped",
    "compute a41f0b553a07e79d": "RTShadowTrace32TemporalHQ_OneOver2RPP_TiledFarOnly",
    "compute a74a0746279f960d": "IrradianceCache_GatherVBuffer",
    "compute a96bb7e19625fc8d": "RTShadowTrace32TemporalHQ_OneOver2RPPFarOnly",
    "compute aeb93e0888250bd3": "Primary_GatherVBuffer",
    "compute afeea48bbb9913ad": "CS_RTDistantShadowTraceLeakPlugTemporalUpsample4X32_Tiled",
    "compute b1e1f8b58b12a8bb": "RTShadowTrace32TemporalHQFarOnly",
    "compute b58eb3ca6ee46427": "IrradianceCache_GatherVBuffer_WithFar",
    "compute be59cd593738e557": "PPR_Raytrace",
    "compute c2d3fdeffa839418": "RTShadowTrace32TemporalHQ_OneOver2RPP",
    "compute ca91c1392fd098a4": "ScreenProbes_TraceRays_BVH_Shared_ShaderBinning_WithFar",
    "compute caf96a3229145fa6": "CollisionRaytraced",
    "compute d50c03da6d935d87": "RTShadowTrace32TemporalHQ_OneOver8RPP",
    "compute d5f6125b52723fc9": "ScreenProbes_TraceRays_BVH_Mixed_ShaderBinning_WithFar",
    "compute e8c962358d862e3f": "CS_RTDistantShadowTraceLeakPlug32_Tiled_d6296256_Wrapped",
    "compute e9c39e7efe3c508d": "RTShadowTrace32HQ",
    "compute f22a76fcb967ee59": "ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar",
    "compute f607780aa8e502d0": "IrradianceCache_ShadowTrace_WithFar",
    "compute f656e96a62bb116b": "RTShadowTrace32TemporalHQ_OneOver8RPPFarOnly",
    "compute f76abe011ea678b3": "ScreenProbes_TraceRays_BVH_Mixed_ShaderBinning",
    "compute fb515ca95d694c18": "RTShadowTrace32HQ_Tiled",
    "compute ffd9788ba9fec033": "RTShadowTrace32TemporalHQ_OneOver2RPP_Tiled",
}

def hot_spans(samples, top):
    totals = {}
    for sample in samples:
        for name, us, count, peak in sample.get("v4_hot", []):
            if name in V4_NAMES:
                name += " " + V4_NAMES[name]
            row = totals.setdefault(name, dict(name=name, us=0, spans=0, peak_us=0))
            row["us"] += us
            row["spans"] += count
            row["peak_us"] = max(row["peak_us"], peak)
    return {group: heapq.nlargest(top, (row for name, row in totals.items()
                                      if name.startswith("layer:") == layer), key=lambda row: row["us"])
            for group, layer in (("pipelines", False), ("layers", True))}


def group_overlap(groups, gaps):
    """Measure union time per stage. Different stages may overlap on different threads."""
    idle = sorted((max(0, x["t_us"] - x["idle_us"]), x["t_us"]) for x in gaps)
    result = {}
    for i, label in enumerate(("recording envelope", "closed to request", "submission lock",
                               "dependencies", "preparation", "send"), 3):
        spans = sorted((g[i], g[i+1]) for g in groups if g[i] and g[i] < g[i+1])
        j = last = total = 0
        for start, end in spans:
            start = max(start, last)
            if start >= end:
                continue
            last = end
            while j < len(idle) and idle[j][1] <= start:
                j += 1
            k = j
            while k < len(idle) and idle[k][0] < end:
                a, b = idle[k]
                total += max(0, min(end, b) - max(start, a))
                start = max(start, b)
                k += 1
        result[label] = total
    return result


def analyze(path, *, start_s=0.0, end_s=None, mark=None, radius_s=5.0,
            include_background=False, include_menu=False, top=10):
    if not 1 <= top <= 100 or not math.isfinite(radius_s) or radius_s <= 0:
        raise ValueError("top must be 1..100 and radius must be positive")
    if (not math.isfinite(start_s) or start_s < 0 or
            (end_s is not None and (not math.isfinite(end_s) or end_s <= start_s))):
        raise ValueError("invalid time range")
    mask = (0 if include_menu else 1) | (0 if include_background else 2)
    r, frames, swaps, marks, samples, stalls, pipelines = read_capture(path, mask)
    radius = round(SECOND * radius_s)
    left = round(SECOND * start_s)
    right = round(SECOND * (end_s if end_s is not None else r["duration_s"]))
    if mark is not None:
        t = next((m["t_us"] for m in marks if m["id"] == mark), None)
        if t is None:
            raise ValueError(f"no marker {mark} in this capture")
        left, right = max(left, t - radius), min(right, t + radius)
    right = max(left, right)
    r["range_s"] = [left / SECOND, right / SECOND]
    if r["records"].get("foliage_window"):
        r["foliage"] = foliage_summary(path, left, right, r["sha256"])
    r["excluded_flags"] = mask
    r["title"], r["swap"] = (stream.stats(left, right) for stream in (frames, swaps))
    r["midpoint"] = swaps.midpoint(left, right)
    lo, hi = frames.region(left, right)
    r["worst"], r["costs"], r["totals"] = details(
        path, r["header"]["fields"], frames, lo, hi, top, r["sha256"])
    r["marks"] = []
    for m in marks:
        t = m["t_us"]
        if left <= t <= right:
            # Use frame end times so a multi-second hitch immediately before
            # a mark survives even if it started before the context window.
            a = bisect_left(frames.times, t - radius, lo, hi)
            b = bisect_right(frames.times, t + radius, a, hi)
            hit = max(range(a, b), key=frames.durations.__getitem__, default=None)
            r["marks"].append(dict(id=m["id"], t_us=t,
                worst_ms=frames.durations[hit]/1000 if hit is not None else None,
                worst_t_us=frames.times[hit] if hit is not None else None))
    r["stalls"] = stall_episodes(s for s in stalls if left <= s["t_us"] <= right)
    r["pipelines"] = heapq.nlargest(top, (p for p in pipelines if left <= p["t_us"] <= right),
                                   key=lambda p: p["wait_us"])
    region_samples = [s for s in samples if left <= s["t_us"] <= right]
    r["system"], r["settings"] = sample_stats(region_samples, r["header"].get("vram_pool_names"))
    if not r["settings"] or r["settings"][0]["t_us"] > left:
        before = next((s for s in reversed(samples) if s["t_us"] < left), None)
        if before:
            r["settings"] = sample_stats([before] + region_samples)[1]
    # Retain compact summaries for the selected interval and worst frames.
    groups = [g for g in r.pop("groups") if left <= g[-1] <= right]
    r["group_count"] = len(groups)
    if groups:
        for row in r["worst"]:
            end = row["t_us"]
            start = end - round(row["interval_ms"] * 1000)
            matches = [g for g in groups if start < g[9] <= end]
            if matches:
                row["longest_preparation"] = max(matches, key=lambda g: g[8] - g[5])
    r["gpu_gaps"] = [x for x in r["gpu_gaps"] if left <= x["t_us"] <= right]
    if groups and r["gpu_gaps"]:
        r["group_overlap_us"] = group_overlap(groups, r["gpu_gaps"])
    r["rejected"] = [x for x in r["rejected"] if left <= x["t_us"] <= right]
    if any(r["header"].get(f"runtime_v{v}") for v in (4, 5, 7, 8, 9)):
        r["v4_hot"] = hot_spans(region_samples, top)
    classes = {}
    for sample in region_samples:
        for name, us in sample.get("v6_classes_us", {}).items():
            classes[name] = classes.get(name, 0) + us
    r["v6_classes_us"] = classes
    work = {}
    for sample in region_samples:
        for name, (us, count) in sample.get("v7_work", {}).items():
            pair = work.setdefault(name, [0, 0])
            pair[0] += us
            pair[1] += count
    r["v7_work"] = work
    r["v7_unknown"] = hot_spans(({"v4_hot": s.get("v7_unknown", [])}
                                  for s in region_samples), top)["pipelines"]
    r["samples"] = len(region_samples)
    r["radius_s"] = radius_s
    return r


def number(n, places=2):
    return f"{n:.{places}f}" if n is not None else "n/a"


def render(r):
    h = r["header"]
    lines = ["# VINT gameplay profile", "",
             f"Release {h.get('release') or 'unknown'}  |  {r['status']}  |  "
             f"{r['range_s'][0]:.2f} to {r['range_s'][1]:.2f} s  |  {r['lost']} lost events",
             f"SHA-256 \x60{r['sha256']}\x60", ""]
    if r["status"] == "incomplete":
        lines.append("**No complete footer.** Only complete records were read. The end may be missing.")
    if r["lost"]:
        lines.append("**Incomplete sampling.** Some events were lost. Gaps in either sequence are excluded.")
    if r["status"] == "gpu_failure" or r["gpu_warnings"]:
        lines.append(f"**GPU failure or watchdog signal.** Events at {r['gpu_warnings']} microseconds.")
    if r["swap_errors"]:
        lines.append(f"{r['swap_errors']} Present calls returned a nonzero result in the recording.")
    if "foliage" in r:
        f = r["foliage"]
        lines += ["", "## Foliage near markers", "",
                  f"{sum(f['shaders'].values())} commands across {len(f['shaders'])} shader IDs, "
                  f"{f['outcomes'].get('masked', 0)} masked, {f['zero_count']} zero mesh counts, "
                  f"{f['zero_dimension']} sampled records with an empty dimension.",
                  f"{f['views']} buffer samples, {f['truncated_mesh']} truncated mesh prefixes, "
                  f"{f['gpu'].get('budget', 0)} over budget, {f['evicted']} history evictions, "
                  f"{sum(f['other_failures'].values())} other command failures.",
                  "Samples use recording time. A zero count alone does not establish a visibility error.", ""]
    flags = r["excluded_flags"]
    excluded = [name for bit, name in ((1, "F10"), (2, "background")) if flags & bit]
    if excluded:
        lines.append(f"Excluded {' and '.join(excluded)} intervals. In-game pauses and loading can still contribute.")
    lines += ["", "## Frame pacing", "",
              "| Stream | Intervals | FPS | 1% low | 0.1% low | Median ms | SD ms | Variance ms² | P95 ms | P99 ms | Max ms |",
              "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for key, label in [("title", "Game"), ("swap", "Swap chain")]:
        x = r[key]
        values = " | ".join(number(x.get(k)) for k in
                            ("fps", "low_1", "low_01", "median_ms", "stddev_ms", "variance_ms2",
                             "p95_ms", "p99_ms", "max_ms"))
        lines.append(f"| {label} | {x['count']} | {values} |")
    mid = r["midpoint"]
    if mid["count"]:
        lines += ["", f"Generated frame timing across {mid['count']} original–generated–original triplets "
                  f"had a median offset of {mid['median_signed_ms']:+.2f} ms from halfway (positive is late). "
                  f"Absolute error was {mid['median_abs_ms']:.2f} ms median and {mid['p95_abs_ms']:.2f} ms P95."]
    lines += ["", "Lows use the mean time of the slowest 1% or 0.1% with at least 100 or 1,000 intervals. "
              "Swap-chain timing measures returns from calls made by VINT."]
    if r.get("proxy_generated"):
        lines.append(f"AMD generated {r['proxy_generated']} additional frames across this recording. "
                     "Each pair shares one API return. Measure flip spacing with a display trace.")
    title = r["title"]
    if title["count"]:
        lines.append(f"Game stutters above {title['stutter_threshold_ms']:.2f} ms numbered {title['stutters']}. "
                     f"Frames at least 50 / 100 / 250 / 500 ms numbered "
                     + " / ".join(str(title[f"over_{n}ms"]) for n in (50, 100, 250, 500)) + ".")
        totals = r["totals"]
        if r["header"].get("runtime_v1"):
            lines.append("Runtime V1 enabled. Activity in the selected game intervals")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V1 if name in totals)
        if switches := r["header"].get("runtime_v2"):
            lines.append("Runtime V2 enabled for " + ", ".join(switches) + ".")
            names = list(RUNTIME_V2)
            if "composition" in switches:
                names.append("v1_plane_pairs")
            if "relay" in switches:
                names.extend(["v1_relay_ready", "v1_blocked_ready", "v1_fallback_batches", "v1_clean_plans"])
            lines.extend(f"  {name}  {totals[name]:,}" for name in names if name in totals)
            frames = totals.get("v2_pace_frames", 0)
            if frames:
                lines.append(f"Uncapped Smooth scheduled lead {totals.get('v2_pace_hold_us', 0)/frames/1000:.2f} ms, "
                             f"drain {totals.get('v2_pace_drain_us', 0)/frames/1000:.2f} ms, "
                             f"late arrivals {totals.get('v2_pace_misses', 0)/frames:.1%}.")
            if totals.get("v2_gpu_lists"):
                lines.append("GPU marked list time per game interval (queues may overlap, attributed at completion) "
                             f"graphics {totals['v2_gpu_graphics_us']/title['count']/1000:.2f} ms, "
                             f"compute {totals['v2_gpu_compute_us']/title['count']/1000:.2f} ms.")
        if switches := r["header"].get("runtime_v3"):
            lines.append("Runtime V3 enabled for " + ", ".join(switches) + ".")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V3 if name in totals)
            passes = [(n[7:-3], totals[n]) for n in RUNTIME_V3
                      if n.startswith("v3_gpu_") and n.endswith("_us") and totals.get(n)]
            if passes and title["count"]:
                lines.append("GPU stretches per game interval (overlapping queues, attributed at completion)")
                for name, us in sorted(passes, key=lambda item: -item[1]):
                    lines.append(f"  {name}  {us/title['count']/1000:.2f} ms")
            if totals.get("v3_gpu_overflow"):
                lines.append("Timestamp limit reached. Remaining time goes to other.")
            if samples := totals.get("v3_pace_samples"):
                lines.append(f"Mean pending pictures {totals.get('v3_pace_pending', 0)/samples:.2f}.")
            if attempts := totals.get("v3_pace_presents"):
                error = sum(totals.get(f"v3_pace_{side}_us", 0) for side in ("early", "late"))
                lines.append(f"Mean absolute Present deadline error {error/attempts/1000:.2f} ms.")
            if intervals := totals.get("v3_display_intervals"):
                lines.append(f"Mean DXGI display interval {totals.get('v3_display_us', 0)/intervals/1000:.2f} ms "
                             f"from {intervals:,} accepted samples.")
        if switches := r["header"].get("runtime_v4"):
            lines.append("Runtime V4 enabled for " + ", ".join(switches) + ".")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V4 if name in totals)
        if switches := r["header"].get("runtime_v5"):
            lines.append("Runtime V5 enabled for " + ", ".join(switches) + ".")
            lines.append("Capture mode " + r["header"].get("v5_mode", "off") + ".")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V5 if name in totals)
            if submissions := totals.get("v5_submissions"):
                lines.append(f"GPU idle at {totals.get('v5_empty_starts', 0)/submissions:.1%} of submission starts, "
                             f"mean {totals.get('v5_queued_lists', 0)/submissions:.1f} outstanding lists.")
                for name in ("lock", "plan", "dependency", "sweep", "drain"):
                    us = totals.get(f"v5_{name}_us", 0)
                    lines.append(f"  {name}  {us/max(1,title['count'])/1000:.3f} ms per game interval")
        if switches := r["header"].get("runtime_v6"):
            lines.append("Runtime V6 enabled for " + ", ".join(switches) + ".")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V6 if name in totals)
            if n := totals.get("v6_lists"):
                lines.append(f"Mean recording {totals.get('v6_record_us', 0)/n/1000:.3f} ms, "
                             f"close to submission {totals.get('v6_closed_us', 0)/n/1000:.3f} ms per list.")
            if n := totals.get("v6_predicted"):
                lines.append(f"Predicted first uses ready {totals.get('v6_predicted_hits', 0)/n:.1%} of {n:,}.")
            if "classification" in switches:
                if r.get("v6_classes_us"):
                    lines.append("GPU classes in captured spans (layers cover all frames, pipelines sampled).")
                    for name, us in sorted(r["v6_classes_us"].items(), key=lambda item: -item[1]):
                        lines.append(f"  {name}  {us/1000:.3f} ms")
                else:
                    lines.append("No sampled classes. Use Detailed or Hitch capture for pipeline attribution.")
        if switches := r["header"].get("runtime_v7"):
            lines.append("Runtime V7 enabled for " + ", ".join(switches) + ".")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V7 if name in totals)
            matched = totals.get("v7_predicted", 0)
            if n := totals.get("v7_demands"):
                lines.append(f"First-use prediction coverage {matched/n:.1%} of {n:,}.")
            if matched:
                lines.append(f"Predicted first uses ready {totals.get('v7_ready', 0)/matched:.1%} of {matched:,}.")
            if n := totals.get("v7_visible_jobs"):
                lines.append(f"Mean queue to mirror completion {totals.get('v7_visible_us', 0)/n/1000:.3f} ms.")
            if n := totals.get("v7_land_jobs"):
                lines.append(f"Mean detile {totals.get('v7_land_us', 0)/n/1000:.3f} ms.")
        v9 = r["header"].get("runtime_v9", [])
        if v9:
            lines.append("Runtime V9 enabled for " + ", ".join(v9) + ".")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V9 if name in totals)
            for name, n in zip(RUNTIME_V9[:8], r["header"].get("v9_rewrites", [])):
                lines.append(f"  {name} before capture {n:,}")
            if overlap := r.get("group_overlap_us"):
                lines.append("GPU gaps overlapping completed groups. Stages can overlap and do not establish cause.")
                lines.extend(f"  {k}  {v/1000:.3f} ms" for k, v in overlap.items())
            if r["group_count"]:
                lines.append(f"{r['group_count']:,} groups completed. Longest preparation per slow frame in ms. "
                             "Recording spans can overlap. Fence observation includes relay delay.")
                for row in r["worst"]:
                    if g := row.get("longest_preparation"):
                        recording = f"{(g[4]-g[3])/1000:.3f}" if g[3] else "unknown"
                        lines.append(f"  {row['t_us']/SECOND:.3f} s  group {g[0]} queue {g[1]} lists {g[2]}  "
                                     f"record {recording}  lock {(g[6]-g[5])/1000:.3f}  "
                                     f"dependencies {(g[7]-g[6])/1000:.3f}  prepare {(g[8]-g[7])/1000:.3f}  "
                                     f"send {(g[9]-g[8])/1000:.3f}  fence observed {(g[10]-g[9])/1000:.3f}")
        v8 = r["header"].get("runtime_v8", [])
        if v8 or "profile" in v9:
            if v8:
                lines.append("Runtime V8 enabled for " + ", ".join(v8) + ".")
            lines.extend(f"  {name}  {totals[name]:,}" for name in RUNTIME_V8 if name in totals)
            if n := totals.get("v8_age_samples"):
                lines.append(f"Mean request age at start {totals['v8_age_us']/n/1000:.3f} ms.")
            for name in ("draws", "dispatches", "submits"):
                if name in totals:
                    lines.append(f"Mean {name} per frame {totals[name]/title['count']:.2f}.")
            if "profile" in v8 or "profile" in v9:
                lines.append("Slow frame timeline in ms. GPU gaps grouped by end time. "
                             "Queue snapshots at idle start indicate correlation only.")
                for row in r["worst"]:
                    end, duration, v = row["t_us"], row["interval_ms"], row["frame"]
                    events = [x for x in r["gpu_gaps"] if end-round(duration*1000) < x["t_us"] <= end]
                    lines.append(f"  {end/SECOND:.3f} s  {duration:.2f} ms  "
                                 + "  ".join(f"{k} {v.get('v8_'+k+'_us', 0)/1000:.2f}"
                                             for k in ("wait_read", "wait_limit", "wait_other", "submit", "oldest"))
                                 + f"  gaps {len(events)}")
                    for x in sorted(events, key=lambda e: e["t_us"]):
                        state = "prepared" if x["ready"] else "relay waiting" if x["waiting"] else "no prepared lists"
                        lines.append(f"    {x['t_us']/SECOND:.4f} s  token {x['token']}  "
                                     f"idle {x['idle_us']/1000:.3f}  busy overlap {x['busy_us']/1000:.3f}  "
                                     f"{state} (ready {x['ready']}, waiting {x['waiting']})")
        if "attribution" in r["header"].get("runtime_v7", []) or "profile" in v8 or "profile" in v9:
            lines.append("GPU workload totals in captured spans (pipelines sampled, layers measured every frame).")
            for name, (us, count) in sorted(r.get("v7_work", {}).items(), key=lambda item: -item[1][0]):
                lines.append(f"  {name}  {us/1000:.3f} ms over {count:,} spans")
            if r.get("v7_unknown"):
                lines.append("Unresolved pipelines among the top twelve per sample.")
                for item in r["v7_unknown"]:
                    lines.append(f"  {item['name']}  {item['us']/1000:.3f} ms")
        if r.get("v4_hot"):
            if totals.get("v4_gpu_truncated"):
                lines.append("Some GPU spans exceeded the capture limits.")
            for key, label in (("pipelines", "Sampled pipelines"),
                               ("layers", "Layer spans (every frame)")):
                hot = r.get("v4_hot", {}).get(key, [])
                if hot:
                    lines.append(label + ". Totals cover retained top spans in each sampling period.")
                    lines.extend(f"  {item['name']}  {item['us']/1000:.2f} ms over {item['spans']:,} spans, "
                                 f"peak {item['peak_us']/1000:.3f} ms" for item in hot)
        if totals.get("drop_intervals"):
            lines.append(f"Drops affected {totals['drop_intervals']} game intervals. "
                         f"The first peak of {totals['peak_drops']} ended at {totals['peak_drop_s']:.3f} s.")
            if "drops_without_pipeline_activity" in totals:
                lines.append(f"{totals['drops_without_pipeline_activity']} drops occurred across "
                             f"{totals['drop_intervals_without_pipeline_activity']} intervals with no "
                             "recorded pipeline activity. The counters do not identify the affected objects.")
        lines.append(f"Dropped draws or dispatches {totals.get('draw_drops', 0)}. "
                     f"Failed storage jobs {totals.get('io_errors', 0)}. "
                     f"Queue idle coverage {totals['clocked']}/{title['count']} intervals.")
    else:
        lines.append("No complete game intervals in this selection. Check focus, the F10 menu and the time range.")
    if r["marks"]:
        lines += ["", "## Markers", "", f"Slowest game interval ending within {r['radius_s']:g} s on either side.", ""]
        for m in r["marks"]:
            context = (f"{m['worst_ms']:.2f} ms at {m['worst_t_us']/SECOND:.3f} s"
                       if m["worst_ms"] is not None else "no scored interval nearby")
            lines.append(f"- Mark {m['id']} at {m['t_us']/SECOND:.3f} s, {context}")
    if r["stalls"]:
        lines += ["", "## Gaps without a game present", "",
                  "Each duration is a lower bound from the background writer. Menu and background gaps are retained here.", ""]
        for g in r["stalls"][:20]:
            last = g["last"]
            waits = ", ".join(f"{w} {ms} ms" for w, ms in g["wait_ms"].items()) or "no sampled waits"
            lines.append(f"- {g['start_us']/SECOND:.3f} s, at least {g['gap_ms']:.1f} ms. "
                         f"Submissions {g['submitted']} to {last['submitted']}, completions {g['finished']} to {last['finished']}. "
                         f"Flags {g['flags']}, {waits}.")
    if r["worst"]:
        lines += ["", "## Longest game intervals", "",
                  "Times are relative to recording start. Counter columns are elapsed milliseconds across contributing threads.", "",
                  "| End s | Present | Frame ms | Present path | Prep | Wait | Pipeline | Texture | Storage | Draws |",
                  "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
        for row in r["worst"]:
            v = row["frame"]
            ms = " | ".join(number(v[k]/1000) if k in v else "n/a" for k in
                            ("present_us", "prepare_us", "wait_us", "pipeline_us", "texture_us", "io_us"))
            lines.append(f"| {row['t_us']/SECOND:.3f} | {v['present']} | {row['interval_ms']:.2f} | {ms} | {v.get('draws', '-')} |")
        lines += ["", "## Work associated with the slowest 1%", "",
                  "These counters overlap and can span threads. They describe correlations. CPU waits do not measure GPU execution time.", "",
                  "| Counter | All ms | Other 99% ms | Slowest 1% ms | Difference ms |",
                  "|---|---:|---:|---:|---:|"]
        def delta(x):
            return (x["tail_ms"] - x["regular_ms"]
                    if x["regular_ms"] is not None and x["tail_ms"] is not None else None)
        for key, x in sorted(r["costs"].items(), key=lambda item: -(delta(item[1]) or 0)):
            if max(x["mean_ms"], x["tail_ms"] or 0) >= .001:
                lines.append(f"| {COSTS[key]} | {number(x['mean_ms'])} | {number(x['regular_ms'])} | "
                             f"{number(x['tail_ms'])} | {number(delta(x))} |")
    if r.get("rejected"):
        states = {0: "absent", 1: "ready", 2: "pending", 3: "failed", 4: "translation failed", 5: "excluded"}
        kinds = {0: "dispatch", 1: "builder", 2: "dispatch", 3: "dispatch", 4: "mesh", 5: "draw",
                 6: "indexed", 8: "indirect", 16: "indirect draw", 17: "indirect indexed",
                 18: "indirect dispatch", 26: "indirect mesh"}
        lines += ["", "## Rejected rendering commands", ""]
        for x in r["rejected"][:32]:
            lines.append(f"{x['t_us']/SECOND:.3f} s  {kinds.get(x['kind'], 'other')}  {x['reason']}  "
                         f"pipeline {x['key']} ({states.get(x['state'], 'unknown')})")
        if len(r["rejected"]) > 32:
            lines.append("Additional commands are available in the JSON report.")
    if r["pipelines"]:
        lines += ["", "## Slow pipeline requests", ""]
        for p in r["pipelines"]:
            lines.append(f"- {p['t_us']/SECOND:.3f} s, {p['kind']} {p['wait_us']/1000:.2f} ms, \x60{p['key']}\x60")
    if r["settings"]:
        lines += ["", "## Runtime samples", ""]
        for s in r["settings"][:20]:
            size = s.get("sizes") or [0] * 4
            lines.append(f"- {s['t_us']/SECOND:.2f} s, {s['upscaler']} {s['fsr'] or ''} "
                         f"{size[0]}x{size[1]} to {size[2]}x{size[3]}, "
                         f"frame generation {s['fg']} {s['multiplier']}x, Ray Regeneration requested {s['rr_requested']}")
        system = r["system"]
        lines += ["", f"Peak CPU use across logical processors {number(system.get('peak_process_pct'))}%. "
                  f"Busiest thread {number(system.get('peak_top_pct'))}% of one core. "
                  f"Minimum observed VRAM headroom {number(system.get('min_headroom_mib'))} MiB."]
        if p := system.get("pressure"):
            lines += ["", f"### VRAM at minimum sampled headroom ({p['time_s']:.2f} s)", "",
                      f"Heap packing {'on' if p['pack'] else 'off'}. "
                      f"Allocated heaps held {p['free_mib']:.1f} MiB of reusable space, "
                      f"including {p['streamed_free_mib']:.1f} MiB in streaming heaps.",
                      "", "| Local pool | Used MiB |", "|---|---:|"]
            for name, used in sorted(p["pools_mib"].items(), key=lambda pair: -pair[1]):
                lines.append(f"| {name} | {used:.1f} |")
            if "cold_groups" in system:
                lines += ["", f"Between samples the cache evicted {system['mip_evicted_mib']:.1f} MiB "
                          f"in total and selected {system['cold_groups']} cold heap groups. "
                          "Evictions do not measure memory returned to Windows."]
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path, nargs="?", help="play-*.jsonl file or its folder")
    parser.add_argument("--json", action="store_true", help="machine-readable report")
    parser.add_argument("--include-background", action="store_true", help="include intervals out of focus")
    parser.add_argument("--include-menu", action="store_true", help="include F10 navigation")
    parser.add_argument("--start", dest="start_s", type=float, default=0, help="first second to keep")
    parser.add_argument("--end", dest="end_s", type=float, help="last second to keep")
    parser.add_argument("--mark", type=int, help="restrict the report to one marker")
    parser.add_argument("--radius", dest="radius_s", type=float, default=5, help="seconds before and after a marker")
    parser.add_argument("--top", type=int, default=10, help="1 to 100 top frames and pipeline requests")
    args = vars(parser.parse_args(argv))
    path = args.pop("path") or Path("logs/profiles")
    as_json = args.pop("json")
    try:
        if path.is_dir():
            path = max(path.glob("play-*.jsonl"), key=lambda p: p.stat().st_mtime_ns, default=None)
            if not path:
                raise ValueError("no play-*.jsonl profiles in this folder")
        result = analyze(path, **args)
    except (ValueError, OSError, KeyError, TypeError, IndexError, OverflowError) as exc:
        parser.error(str(exc))
    print(json.dumps(result, indent=2, allow_nan=False) if as_json else render(result))


if __name__ == "__main__":
    main()
