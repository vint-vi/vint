"""Synthetic timing data only. No title, renderer or driver required."""
import json
from pathlib import Path
import tempfile
import unittest

import play_profile as pp

FIELDS = ["present", "flags", "first", "prepare_us", "wait_us", "pipeline_us", "clocked", "idle_us", "draw_drops"]


def frame(n, time, flags=0, first=0, prepare=4000, wait=300, pipeline=0):
    return dict(type="frame", t_us=time, v=[n, flags, first, prepare, wait, pipeline, 0, 0, 0])


def swap(n, time, gen=False, result=0):
    return dict(type="swap", t_us=time, seq=n, generated=gen, flags=0, call_us=123, result=result)


class Reports(unittest.TestCase):
    def test_marker_foliage_gpu_counts_and_late_rows(self):
        sample = dict(type="foliage", t_us=19_000, shader="abcd", gpu="ok",
                      outcome="recorded", kind="mesh_indirect", dims=[5, 16, 1],
                      count=0, xyz=[], views=[])
        rows = [frame(1, 100), frame(2, 20_000),
                dict(type="foliage_window", t_us=21_000, evicted=2),
                dict(type="mark", t_us=21_000, id=1), sample,
                dict(sample, count=None, xyz=[[0, 1, 1]], views=[[]]),
                dict(sample, gpu="other_shader", key="effe"),
                dict(sample, gpu="budget"), frame(3, 40_000)]
        report = pp.analyze(self.write(rows), mark=1)
        f = report["foliage"]
        self.assertEqual((f["zero_count"], f["zero_dimension"], f["truncated_mesh"]), (1, 1, 1))
        self.assertEqual(f["other_failures"], {"effe": 1})
        self.assertEqual(f["evicted"], 2)
        self.assertEqual(f["gpu"]["budget"], 1)
        self.assertIn("Foliage near markers", pp.render(report))

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.path = Path(d.name) / "play-test.jsonl"

    def write(self, rows, footer=True, partial=False, fields=FIELDS):
        data = [dict(type="profile", version=1, fields=fields, release="test"), *rows]
        if footer:
            data.append(dict(type="end", t_us=rows[-1]["t_us"], reason="stop", lost=0,
                             **{k+"s": sum(r["type"] == k for r in rows) for k in ("frame", "swap", "mark")}))
        with self.path.open("wb") as f:
            for row in data:
                f.write((json.dumps(row) + "\n").encode())
            if partial:
                f.write(b'{"type":"fra')
        return self.path

    def test_runtime_v9_gap_overlap_counts_concurrent_groups_once(self):
        group = (1, 0, 3, 0, 0, 600, 800, 1200, 4000, 5000, 8000)
        overlap = pp.group_overlap([group, group], [dict(t_us=3100, idle_us=2300),
                                                    dict(t_us=5500, idle_us=1900)])
        self.assertEqual(overlap["preparation"], 2300)
        self.assertEqual(overlap["dependencies"], 400)
        self.assertEqual(overlap["send"], 1000)
        self.assertEqual(overlap["closed to request"], 0)

    def test_runtime_v9_group_timing(self):
        group = dict(type="group", t_us=23000, id=7, queue=0, token=3, lists=2,
                     stages_us=[100, 200, 300, 400, 700, 1700, 2000, 23000])
        rows = [frame(0, 0, first=1), frame(1, 20000), group, frame(2, 40000)]
        report = pp.analyze(self.write(rows))
        report["header"].update(runtime_v9=["profile"], v9_rewrites=[3]*8)
        text = pp.render(report)
        self.assertIn("group 7 queue 0 lists 2", text)
        self.assertIn("dependencies 0.300  prepare 1.000", text)
        self.assertIn("v9_geometry_changes before capture 3", text)
        group["stages_us"][2] = 450
        with self.assertRaisesRegex(ValueError, "invalid group timeline"):
            pp.analyze(self.write(rows))

    def test_runtime_v8_gap_boundary_and_age(self):
        rows = [frame(0, 0, first=1), frame(1, 20000), frame(2, 40000)]
        for row in rows:
            row["v"].extend([2, 3000, 5000])
        rows.insert(2, dict(type="gpu_gap", t_us=20000, token=3, idle_us=2100,
                            busy_us=500, ready=0, waiting=1))
        report = pp.analyze(self.write(rows, fields=FIELDS + ["v8_age_samples", "v8_age_us", "v8_oldest_us"]))
        report["header"].update(runtime_v8=["profile"])
        text = pp.render(report)
        self.assertEqual(text.count("relay waiting"), 1)
        self.assertIn("age at start 1.500 ms", text)
        self.assertIn("oldest 5.00", text)
        self.assertNotIn("v8_oldest_us", report["totals"])

    def test_runtime_v7_coverage_and_spans(self):
        rows = [frame(0, 0, first=1), frame(1, 20000), frame(2, 40000)]
        for row in rows:
            row["v"].extend([8, 4, 3])
        rows.insert(2, dict(type="sample", t_us=25000, v7_work={"opaque spatial": [1560, 2]},
                            v7_unknown=[["compute deadbeef", 110, 1, 110]]))
        report = pp.analyze(self.write(rows, fields=FIELDS + ["v7_demands", "v7_predicted", "v7_ready"]))
        report["header"].update(runtime_v7=["predictive", "attribution"])
        text = pp.render(report)
        self.assertIn("coverage 50.0%", text)
        self.assertIn("ready 75.0%", text)
        self.assertIn("opaque spatial  1.560 ms over 2 spans", text)
        self.assertIn("compute deadbeef  0.110 ms", text)

    def test_runtime_v6_producers_and_classes(self):
        rows = [frame(0, 0, first=1), frame(1, 20000), frame(2, 40000)]
        for row in rows:
            row["v"].extend([4, 4000, 8000, 4, 3])
        report = pp.analyze(self.write(rows, fields=FIELDS + ["v6_lists", "v6_record_us", "v6_closed_us",
            "v6_predicted", "v6_predicted_hits"]))
        report["header"].update(runtime_v6=["producers", "classification", "predictive"])
        self.assertIn("No sampled classes", pp.render(report))
        report["v6_classes_us"] = {"ray materials": 1550}
        text = pp.render(report)
        self.assertIn("close to submission 2.000 ms", text)
        self.assertIn("ready 75.0%", text)
        self.assertIn("ray materials  1.550 ms", text)

    def test_runtime_v5_rejections_and_queue(self):
        rows = [frame(0, 0, first=1), frame(1, 20000), frame(2, 40000)]
        for row in rows:
            row["v"].extend([4, 1, 8, 1000])
        rows.insert(2, dict(type="rejected", t_us=25000, kind=26, token=1,
                            key="0" * 32, state=1, reason="count_buffer"))
        report = pp.analyze(self.write(rows, fields=FIELDS + ["v5_submissions", "v5_empty_starts",
            "v5_queued_lists", "v5_lock_us"]))
        report["header"].update(runtime_v5=["diagnostics", "profile"], v5_mode="lightweight")
        text = pp.render(report)
        self.assertIn("indirect mesh  count_buffer", text)
        self.assertIn("25.0%", text)
        self.assertIn("1.000 ms per game interval", text)

    def test_runtime_v4_hot_spans_separate_layers_and_preserve_peaks(self):
        name = "compute 6871d6e4b3ac9a10"
        hot = pp.hot_spans([{"v4_hot": [[name, 121, 2, 90], ["layer: upload", 900, 1, 900]]},
                            {"v4_hot": [[name, 30, 1, 30]]}], 1)
        p = hot["pipelines"][0]
        self.assertEqual((p["us"], p["spans"], p["peak_us"]), (151, 3, 90))
        self.assertIn("Volumetrics", p["name"])
        self.assertEqual(hot["layers"][0]["us"], 900)

    def test_runtime_v3_passes_and_display(self):
        rows = [frame(0, 0, first=1), frame(1, 20000), frame(2, 40000)]
        for row in rows:
            row["v"].extend([5300, 1, 18200, 2, 300])
        report = pp.analyze(self.write(rows, fields=FIELDS + ["v3_gpu_light_us", "v3_display_intervals",
            "v3_display_us", "v3_pace_presents", "v3_pace_late_us"]))
        report["header"]["runtime_v3"] = ["pacing", "profile"]
        self.assertEqual(report["totals"]["v3_gpu_light_us"], 10600)
        text = pp.render(report)
        self.assertIn("light  5.30 ms", text)
        self.assertIn("interval 18.20 ms", text)
        self.assertIn("error 0.15 ms", text)

    def test_runtime_v2_profile_intervals_and_pacing(self):
        rows = [frame(0, 0, first=1), frame(1, 20000), frame(2, 40000)]
        for row in rows:
            row["v"].extend([1, 2300, 1, 4000, 2000])
        report = pp.analyze(self.write(rows, fields=FIELDS + ["v2_pace_frames", "v2_pace_hold_us",
            "v2_gpu_lists", "v2_gpu_graphics_us", "v2_gpu_compute_us"]))
        report["header"]["runtime_v2"] = ["pacing", "profile"]
        self.assertEqual(report["totals"]["v2_pace_frames"], 2)
        self.assertIn("scheduled lead 2.30 ms", pp.render(report))
        self.assertIn("graphics 4.00 ms, compute 2.00 ms", pp.render(report))

    def test_runtime_v1_activity_is_scoped_to_intervals(self):
        rows = [frame(0, 0, first=1), frame(1, 20000), frame(2, 40000)]
        for row, count in zip(rows, [9, 2, 3]):
            row["v"].append(count)
        report = pp.analyze(self.write(rows, fields=FIELDS + ["v1_shared_pieces"]))
        self.assertEqual(report["totals"]["v1_shared_pieces"], 5)
        report["header"]["runtime_v1"] = True
        self.assertIn("v1_shared_pieces  5", pp.render(report))

    def test_proxy_dispatch_counts_are_separate_from_return_times(self):
        rows = [frame(0, 0, first=1), swap(0, 0), frame(1, 33_333),
                dict(swap(1, 33_333), proxy_generated=True),
                dict(swap(2, 66_666, result=1), proxy_generated=True)]
        report = pp.analyze(self.write(rows))
        self.assertEqual(report["generated_swaps"], 0)
        self.assertEqual(report["proxy_generated"], 1)
        self.assertEqual(report["midpoint"]["count"], 0)
        self.assertIn("AMD", pp.render(report))

    def test_low_uses_mean_of_longest_intervals_and_title_has_its_own_clock(self):
        rows = [frame(0, 0, first=1), swap(0, 0)]
        t = 0
        for n in range(1, 201):
            dt = 20_000 if n <= 198 else (60_000 if n == 199 else 140_000)
            rows.extend([swap(n*2-1, t+dt//2, True), swap(n*2, t+dt),
                         frame(n, t+dt, wait=dt-10_000 if n > 198 else 300)])
            t += dt
        r = pp.analyze(self.write(rows))
        a, b = r["title"], r["swap"]
        self.assertEqual((a["count"], b["count"]), (200, 400))
        self.assertAlmostEqual(a["fps"], 200e6/t, places=3)
        self.assertAlmostEqual(a["low_1"], 10)
        self.assertEqual(a["p99_ms"], 20)
        self.assertEqual(a["stutters"], 2)
        self.assertIsNone(a["low_01"])
        self.assertAlmostEqual(b["fps"], 2*a["fps"], places=2)
        self.assertEqual(r["worst"][0]["frame"]["present"], 200)
        self.assertEqual(r["costs"]["wait_us"]["tail_ms"], 90)
        self.assertNotIn("idle_us", r["costs"])
        self.assertIn("1% low", pp.render(r))

    def test_pacing_and_drop_peak(self):
        last = frame(2, 20000)
        last["v"][-1] = 7
        r = pp.analyze(self.write([frame(1, 0), swap(0, 0), swap(1, 13000, True),
                                   swap(2, 20000), last]))
        self.assertEqual(r["swap"]["variance_ms2"], 9)
        self.assertEqual(r["swap"]["stddev_ms"], 3)
        self.assertEqual(r["midpoint"], dict(count=1, median_signed_ms=3,
                                              median_abs_ms=3, p95_abs_ms=3))
        self.assertEqual(r["totals"]["drop_intervals"], 1)
        self.assertNotIn("drops_without_pipeline_activity", r["totals"])
        self.assertEqual(r["totals"]["peak_drop_s"], .02)
        self.assertIn("peak of 7", pp.render(r))
        self.assertEqual(pp.analyze(self.path, start_s=.001)["midpoint"]["count"], 0)

    def test_drop_overlap_requires_all_pipeline_counters_to_be_zero(self):
        fields = FIELDS + ["pipeline_requests", "pipeline_queue", "pipeline_active",
                           "pipelines_new", "pipelines_cached"]
        rows = [frame(i, i * 20000) for i in range(8)]
        for i, row in enumerate(rows):
            row["v"][-1] = 3
            row["v"].extend([0] * 5)
            if i > 1:
                row["v"][fields.index("pipeline_us") if i == 2 else len(FIELDS) + i - 3] = 1
        r = pp.analyze(self.write(rows, fields=fields))
        self.assertEqual(r["totals"]["draw_drops"], 21)
        self.assertEqual(r["totals"]["drops_without_pipeline_activity"], 3)
        self.assertEqual(r["totals"]["drop_intervals_without_pipeline_activity"], 1)

    def test_triplets_do_not_cross_gaps_failures_or_multiple_generated_frames(self):
        for middle in ([swap(3, 10, True)], [swap(2, 15, True, result=1)],
                       [swap(2, 15, True)]):
            rows = [swap(0, 0), swap(1, 10, True), *middle, swap(middle[0]["seq"]+1, 20)]
            self.assertEqual(pp.analyze(self.write(rows))["midpoint"]["count"], 0)

    def test_abrupt_exit_keeps_stall_and_marker_without_fabricating_a_frame(self):
        rows = [frame(1, 100), frame(2, 20100), dict(type="mark", id=1, t_us=20111)]
        for dt in (600000, 1100000, 1600000):
            rows.append(dict(type="stall", gap_us=dt, t_us=20100+dt, flags=0, lost=1,
                             submitted=51, finished=49, waits=[["CardWait", dt//1000]]))
        r = pp.analyze(self.write(rows, False, True))
        self.assertEqual(r["status"], "incomplete")
        self.assertEqual(r["lost"], 1)
        self.assertEqual(r["title"]["count"], 1)
        self.assertEqual(r["stalls"][0]["gap_ms"], 1600)
        self.assertEqual(r["stalls"][0]["wait_ms"]["CardWait"], 1600)
        self.assertEqual(r["marks"][0]["id"], 1)
        self.assertIn("incomplete", pp.render(r))
        self.assertTrue(r["partial_line"])

    def test_menu_focus_changes_resets_and_missing_events_are_not_hitches(self):
        rows = [frame(12, 0), frame(13, 18000), frame(14, 300000, 1), frame(15, 400000),
                frame(16, 450000, 2), frame(17, 500000), frame(18, 530000),
                frame(21, 999999), frame(22, 1000500, first=1), frame(23, 1020500)]
        path = self.write(rows)
        r = pp.analyze(path)
        self.assertEqual(r["title"]["count"], 3)
        self.assertEqual(r["title"]["max_ms"], 30)
        self.assertEqual(pp.analyze(path, include_background=True)["title"]["count"], 5)
        self.assertEqual(pp.analyze(path, include_menu=True)["title"]["count"], 5)
        self.assertEqual(pp.analyze(path, start_s=0.5, end_s=0.9)["title"]["count"], 1)
        self.assertIsNone(pp.analyze(path, start_s=2)["title"]["fps"])

    def test_missing_present_and_failed_swaps_do_not_cross_a_gap(self):
        rows = [swap(1, 1), swap(2, 601, result=-1), swap(3, 1000), swap(5, 500000),
                swap(6, 520000), dict(type="gpu_watchdog", t_us=531111)]
        r = pp.analyze(self.write(rows))
        self.assertEqual(r["swap"]["count"], 1)
        self.assertEqual(r["swap"]["max_ms"], 20)
        self.assertEqual(r["swap_errors"], 1)
        self.assertEqual(r["gpu_warnings"], [531111])

    def test_marker_keeps_preceding_hitch_and_pipeline_evidence(self):
        rows = [frame(1, 0), frame(2, 20000),
                dict(type="pipeline", t_us=90000, kind="mesh", key="1234", wait_us=56000),
                frame(3, 100000, pipeline=56000), frame(4, 124000),
                dict(type="mark", t_us=130000, id=1), frame(5, 148000)]
        r = pp.analyze(self.write(rows), mark=1, radius_s=0.115)
        self.assertEqual(r["title"]["count"], 3)
        self.assertEqual(r["marks"][0]["worst_ms"], 80)
        self.assertEqual(r["pipelines"][0]["key"], "1234")
        with self.assertRaises(ValueError):
            pp.analyze(self.path, mark=3)

    def test_no_presents_and_torn_file(self):
        path = self.write([], False)
        r = pp.analyze(path)
        self.assertIsNone(r["title"]["fps"])
        self.assertIn("incomplete", pp.render(r))
        self.assertEqual(len(r["sha256"]), 64)
        with path.open("ab") as f:
            f.write(b'bad data\n')
        with self.assertRaisesRegex(ValueError, "line 2"):
            pp.analyze(path)

    def test_schema_and_throughput_integrity(self):
        self.path.write_text('{"type":"profile","version":2}\n')
        with self.assertRaisesRegex(ValueError, "version"):
            pp.analyze(self.path)
        self.write([frame(4, 10000)])
        self.path.write_text(self.path.read_text().replace('"frames": 1', '"frames": 10'))
        with self.assertRaisesRegex(ValueError, "count"):
            pp.analyze(self.path)

    def test_heap_snapshot_uses_tightest_fresh_budget_and_counter_deltas(self):
        s = dict(type="sample", t_us=1, token=1, vram_token=1, lost=0, vram_pack=True,
                 vram_budget=100<<20, vram_used=90<<20, vram_pools=[22<<20, 8<<20],
                 stream_free=4<<20, heap_free=6<<20, cold_groups=10, mip_evicted_bytes=8<<20)
        path = self.write([frame(1, 0), s, dict(s, t_us=2, vram_budget=92<<20,
                           vram_pools=[12<<20, 18<<20], cold_groups=12, mip_evicted_bytes=15<<20),
                           dict(s, t_us=3, token=123, vram_used=110<<20), frame(2, 20_000)])
        path.write_text(path.read_text().replace('"version": 1', '"version": 1, "vram_pool_names": ["Streamed","Geometry"]'))
        r = pp.analyze(path)
        self.assertEqual(r["system"]["pressure"]["pools_mib"], {"Streamed": 12, "Geometry": 18})
        self.assertEqual(r["system"]["mip_evicted_mib"], 7)
        self.assertEqual(r["system"]["cold_groups"], 2)
        self.assertIn("4.0 MiB in streaming heaps", pp.render(r))

    def test_long_stutters_and_setting_changes_are_preserved(self):
        r = pp.analyze(self.write([frame(1, 0), dict(type="sample", t_us=1, lost=0, fg="FSR",
            multiplier=2, vram_used=95<<20, vram_budget=100<<20, token=1, vram_token=1),
            frame(2, 20_000), frame(3, 2_020_000), dict(type="sample", t_us=2_021_000, lost=0, fg="off", multiplier=1),
            frame(4, 2_040_000)]))
        self.assertEqual(r["title"]["max_ms"], 2000)
        self.assertEqual(r["title"]["over_500ms"], 1)
        self.assertEqual(len(r["settings"]), 2)
        self.assertAlmostEqual(r["system"]["min_headroom_mib"], 5)
        self.assertIn("FSR", pp.render(r))


if __name__ == "__main__":
    unittest.main()
