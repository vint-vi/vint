"""No GPU required. Times are in microseconds in this synthetic capture."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from lighting_profile import (GatherSpans, analyze, compare, decode, gather_comparison, gather_coverage, gather_setup, launch_sizes,
                              ray_report, ray_sites, split_coverage, wave32_shape, workload)


class LightingProfileTests(unittest.TestCase):
    def test_material_comparison_includes_decode_and_keeps_work_separate(self):
        info = json.loads(self.manifest.read_text())
        info["env"]["VINT_LIGHTING_PROFILE"] = "2"
        self.manifest.write_text(json.dumps(info))
        ps = "48e74d16cbfa45e3"
        control = f"indirect-draw/1x16x0 | draws: vertex 25ebc92075b62822 + pixel {ps}"
        source = self.path.read_text().replace("dispatch/8x4x1 | compute a", control)
        for label, route in (("indirect-material-draw", "decoded"), ("indirect-resolved-draw", "resolved"),
                             ("indirect-rows-draw", "rows"), ("indirect-paired-draw", "paired")):
            trial = control.replace("indirect-draw", label)
            text = source.replace("S\t0\t1", "N\t6\tphase 1: lighting\tlit/" + trial + "\nS\t0\t1")
            text = text.replace("1:8000", "6:8000")
            for i in (1, 3, 7):
                cs = 384 if i == 3 and route == "decoded" else 0
                text += f"Z\tL\t1\t999000\t{i}\t{cs}\t128\t8\t2\t0\n"
            self.path.write_text(text)
            r = analyze(self.d, {ps: "TL_PS_Example"})
            row = r["material_comparison"][ps]
            self.assertEqual(row[route + "_delta_ms"], -4)
            self.assertEqual(row[route]["ps_invocations_range"], (128, 128))
            self.assertEqual(row[route]["decode_invocations_range"], (384, 384) if route == "decoded" else (0, 0))
            self.assertEqual(row["control"]["marks"], 1)
            self.assertEqual(r["direct_comparison"], {})
            if route == "paired":
                self.path.write_text(text.replace(control, control.replace("indirect-draw", "indirect-resolved-draw")))
                pair = analyze(self.d, {ps: "TL_PS_Example"})["material_comparison"][ps]
                self.assertEqual(pair["paired_vs_resolved_ms"], -4)
                self.assertNotIn("paired_delta_ms", pair)
            self.path.write_text(text.replace("1x16x0", "1x16x1"))
            with self.assertRaisesRegex(ValueError, "invalid material draw"):
                analyze(self.d)

    def test_resolved_direct_split_and_classified_workloads(self):
        original = self.path.read_text()
        for ps, normal, packed, shape in (
                ("5cf00dc39042edaf", "dispatch", "resolved-dispatch", "480x270x1"),
                ("660814153af43185", "indirect-control-parts", "indirect-resolved-parts", "8x12x0")):
            source = original.replace("dispatch/8x4x1 | compute a", f"{normal}/{shape} | compute {ps}")
            tag = f"N\t6\tphase 1: lighting\tlit/{packed}/{shape} | compute {ps}\n"
            text = source.replace("S\t0\t1", tag + "S\t0\t1").replace("1:8000", "6:8000")
            self.path.write_text(text)
            row = analyze(self.d)["direct_comparison"][ps]
            self.assertEqual(row["resolved_delta_ms"], -4.)
            self.assertEqual("groups" in row, normal == "dispatch")
            self.path.write_text(text.replace(shape, "1x1x0"))
            with self.assertRaisesRegex(ValueError, "invalid resolved dispatch"):
                analyze(self.d)
        mark = "direct/indirect-resolved-dispatch/1x12x0 | compute 87df99711607dd60"
        self.path.write_text(original.replace("water\tcompute a", "water\t" + mark))
        row = analyze(self.d)["direct_comparison"]["87df99711607dd60"]
        self.assertEqual(row["resolved"]["mean_ms"], 70.)
        self.assertNotIn("groups", row)

    def test_classified_signature_does_not_invent_group_counts(self):
        baseline = analyze(self.d)
        ident = "982f3cccd5c04294"
        mark = f"direct/indirect-native-dispatch/1x12x0 | compute {ident}"
        text = self.path.read_text().replace("water\tcompute a", "water\t" + mark)
        self.path.write_text(text)
        r = analyze(self.d)
        self.assertEqual(r["lighting_ms"], baseline["lighting_ms"])
        row = r["direct_comparison"][ident]
        self.assertNotIn("groups", row)
        self.assertEqual((row["max_records"], row["stride_bytes"], row["count_buffer"]), (1, 12, False))
        self.assertEqual(row["native"]["mean_ms"], 70.)
        self.assertIsNone(row["native"]["cs_invocations_range"])
        for bad in ("2x12x0", "1x16x0", "1x12x1"):
            self.path.write_text(text.replace("1x12x0", bad))
            with self.assertRaisesRegex(ValueError, "invalid native indirect dispatch"):
                analyze(self.d)
        self.path.write_text(text.replace("indirect-native-dispatch", "native-dispatch"))
        with self.assertRaisesRegex(ValueError, "invalid direct dispatch"):
            analyze(self.d)
        info = json.loads(self.manifest.read_text())
        info["env"]["VINT_LIGHTING_PROFILE"] = "2"
        self.manifest.write_text(json.dumps(info))
        for i in (1, 3, 7):
            text += f"Z\tL\t1\t999000\t{i}\t128\t0\t0\t0\t0\n"
        self.path.write_text(text)
        with self.assertRaisesRegex(ValueError, "missing classified"):
            analyze(self.d)
        counted = text + "Z\tL\t1\t999000\t6\t192\t0\t0\t0\t0\n"
        for op, route in (("indirect-native-dispatch", "native"), ("indirect-dispatch", "control")):
            self.path.write_text(counted.replace("indirect-native-dispatch", op))
            row = analyze(self.d)["direct_comparison"][ident]
            self.assertEqual(row[route]["cs_invocations_range"], (192, 192))
        self.path.write_text(counted.replace("\t192\t", "\t193\t"))
        with self.assertRaisesRegex(ValueError, "invalid classified"):
            analyze(self.d)

    def test_native_blur_keeps_mip_timings_separate(self):
        text = self.path.read_text()
        for axis in ("3d002bca51069e01", "f753697c1c03772b"):
            for grid in ("240x135x1", "120x68x1", "60x34x1", "30x17x1", "15x9x1"):
                name = f"direct/native-dispatch/{grid} | compute {axis}"
                data = text.replace("phase 11: scene, water\tcompute a", "phase 15: scene, post effects\t" + name)
                self.path.write_text(data)
                rows = analyze(self.d)["direct_comparison"]
                self.assertEqual(list(rows), [f"{axis}/{grid}"])
                self.assertEqual(rows[f"{axis}/{grid}"]["groups"], tuple(map(int, grid.split("x"))))
        self.path.write_text(data.replace("15x9x1", "16x9x1"))
        with self.assertRaisesRegex(ValueError, "invalid direct dispatch"):
            analyze(self.d)

    def test_deferred_single_mip_keeps_water_timings_outside_lighting(self):
        baseline = analyze(self.d)
        ident = "577248728544d74b"
        control = f"direct/dispatch/480x270x1 | compute {ident}"
        native = control.replace("/dispatch/", "/native-dispatch/")
        text = self.path.read_text().replace("water\tcompute a", "water\t" + control)
        text = text.replace("S\t0\t1", f"N\t6\tphase 11: scene, water\t{native}\n"
                            "N\t7\tphase 11: scene, water\tdirect/tail\nS\t0\t1")
        text = text.replace("4:70000", "4:36000\t7:1000\t6:32000\t7:1000")
        self.path.write_text(text)
        result = analyze(self.d)
        self.assertEqual(result["lighting_ms"], baseline["lighting_ms"])
        self.assertEqual(result["programs_ms"], baseline["programs_ms"])
        row = result["direct_comparison"][ident]
        self.assertEqual(row["groups"], (480, 270, 1))
        self.assertEqual(row["control"]["mean_ms"], 36.)
        self.assertEqual(row["native"]["mean_ms"], 32.)
        self.assertEqual(row["delta_ms"], -4.)
        self.assertIsNone(row["native"]["cs_invocations_range"])
        self.path.write_text(text.replace("5:8000", "6:8000"))
        self.assertEqual(analyze(self.d)["direct_comparison"][ident], row)
        for invalid in ("480x135x1", "240x270x1", "480x270x2"):
            self.path.write_text(text.replace("480x270x1", invalid))
            with self.assertRaisesRegex(ValueError, "invalid direct dispatch"):
                analyze(self.d)
        self.path.write_text(text.replace("native-dispatch", "compact-dispatch"))
        with self.assertRaisesRegex(ValueError, "invalid direct dispatch"):
            analyze(self.d)

    def test_probe_filter_keeps_full_workgroup_counts(self):
        label = "lit/native-dispatch/32640x1x1 | compute 8cb27ccf2d50c606"
        self.path.write_text(self.path.read_text().replace("lit/dispatch/8x4x1 | compute a", label))
        row = analyze(self.d)["direct_comparison"]["8cb27ccf2d50c606"]
        self.assertEqual(row["groups"], (32640, 1, 1))
        self.assertEqual(row["native"]["marks"], 2)

    def test_wave_blur_compares_only_matching_native_levels(self):
        shader = "compute 3d002bca51069e01"
        original = f"lit/native-dispatch/240x135x1 | {shader}"
        wave = f"lit/wave-dispatch/240x135x1 | {shader}"
        text = self.path.read_text().replace("lit/dispatch/8x4x1 | compute a", original)
        text = text.replace("S\t0\t1", f"N\t6\tphase 1: lighting\t{wave}\nS\t0\t1")
        text = text.replace("1:8000", "6:8000")
        self.path.write_text(text)
        row = analyze(self.d)["direct_comparison"]["3d002bca51069e01/240x135x1"]
        self.assertEqual(row["wave_delta_ms"], -4.)
        self.assertIsNone(row["delta_ms"])
        self.path.write_text(text.replace("wave-dispatch/240x135", "wave-dispatch/241x135"))
        with self.assertRaisesRegex(ValueError, "invalid wave blur"):
            analyze(self.d)

    def test_disocclusion_profile_matches_output_grid(self):
        name = "direct/native-dispatch/480x270x1 | compute 488b12f581b37bfc"
        self.path.write_text(self.path.read_text().replace(
            "phase 11: scene, water\tcompute a", "phase 15: scene, post effects\t" + name))
        row = analyze(self.d)["direct_comparison"]["488b12f581b37bfc"]
        self.assertEqual(row["groups"], (480, 270, 1))
        self.assertGreater(row["native"]["marks"], 0)

    def test_compact_profile_separates_the_two_native_root_signatures(self):
        program = "compute 34fb51b8a0312e82"
        original = f"lit/native-dispatch/480x540x1 | {program}"
        compact = f"lit/compact-dispatch/480x540x1 | {program}"
        text = self.path.read_text().replace("lit/dispatch/8x4x1 | compute a", original)
        text = text.replace("S\t0\t1", f"N\t6\tphase 1: lighting\t{compact}\nS\t0\t1")
        self.path.write_text(text.replace("1:8000", "6:8000"))
        row = analyze(self.d)["direct_comparison"]["34fb51b8a0312e82"]
        self.assertNotIn("control", row)
        self.assertEqual(row["native"]["mean_ms"], 12.)
        self.assertEqual(row["compact"]["mean_ms"], 8.)
        self.assertEqual(row["compact_delta_ms"], -4.)
        self.assertIsNone(row["delta_ms"])

    def test_native_direct_timing_keeps_groups_and_omits_clipped_samples(self):
        label = "lit/native-dispatch/480x540x1 | compute 34fb51b8a0312e82"
        self.path.write_text(self.path.read_text().replace("lit/dispatch/8x4x1 | compute a", label))
        result = analyze(self.d)
        row = result["detail"][0]
        self.assertEqual(row["operation"], "native-dispatch")
        self.assertEqual(row["workload"]["groups"], (480, 540, 1))
        self.assertEqual(row["complete_marks"], 2)
        self.assertEqual(row["mean_mark_ms"], 10)
        self.assertIsNone(result["detail"][1]["mean_mark_ms"])

    def test_alternating_direct_passes_do_not_charge_post_work_to_lighting(self):
        baseline = analyze(self.d)
        text = self.path.read_text().replace("lit/dispatch/8x4x1 | compute a",
                                            "lit/dispatch/480x540x1 | compute 34fb51b8a0312e82")
        post = "direct/native-dispatch/60x34x1 | compute fd46520032208bed"
        text = text.replace("phase 11: scene, water\tcompute a", "phase 15: scene, post effects\t" + post)
        text = text.replace("S\t0\t1", "N\t6\tphase 1: lighting\tlit/native-dispatch/480x540x1 | compute 34fb51b8a0312e82\nS\t0\t1")
        self.path.write_text(text.replace("1:8000", "6:8000"))
        r = analyze(self.d)
        self.assertEqual(r["lighting_ms"], baseline["lighting_ms"])
        direct = r["direct_comparison"]
        self.assertEqual(direct["34fb51b8a0312e82"]["control"]["mean_ms"], 12.)
        self.assertEqual(direct["34fb51b8a0312e82"]["native"]["mean_ms"], 8.)
        self.assertEqual(direct["34fb51b8a0312e82"]["delta_ms"], -4.)
        self.assertEqual(direct["fd46520032208bed"]["native"]["mean_ms"], 70.)
        self.assertIsNone(direct["fd46520032208bed"]["delta_ms"])
        self.assertTrue(all("fd4652" not in key for key in r["programs_ms"]))

    def test_split_gather_needs_complete_adjacent_variants_and_valid_parts(self):
        a, b = [[(v, (i, 8, 1), n * 32) for i, n in enumerate(sizes)] for v, sizes in
                enumerate(([65535, 65535, 65535, 0, 0, 0, 0, 0], [62595] + [0] * 7))]
        self.assertEqual(split_coverage(b[3:] + a + b + a[:4]),
                         dict(pairs=1, unpaired=0, discarded_parts=9, min_groups=259200, max_groups=259200))
        for gap in [[None], b[1:], b[:4], b[:3] + b[4:], [(1, (0, 8, 1), None)], [(1, (0, 6, 1), 0)]]:
            self.assertEqual(split_coverage(a + gap + b)["pairs"], 0)
        for n in [-32, 31, 65536 * 32]:
            with self.assertRaises(ValueError):
                split_coverage([(0, (0, 8, 1), n)])

    def test_split_gather_counter_labels(self):
        self.manifest.write_text(json.dumps(dict(sha256="abc", history={}, env={"VINT_LIGHTING_PROFILE": "2"})))
        labels = [f"lit/indirect-part/{i}x8x1 | compute {p}"
                  for p in ("2dc364df5d3278b8", "940c2635dc1312f4") for i in range(8)]
        text = self.path.read_text().split("N\t0")[0]
        for i, label in enumerate(labels):
            text += f"N\t{i}\tphase 1: lighting\t{label}\n"
        text += "S\t0\t1\t990000\t1000000\t990000\t990000\t1\t0\t0\n"
        text += "N\t16\tphase 1: lighting\tlit/tail\n"
        text += "L\t0\t1\t999000\t1103000\t16:2000" + "".join(f"\t{i}:1000" for i in range(16)) + "\t16:86000\nH\t1101000\t0\n"
        for i in range(16):
            text += f"Z\tL\t1\t999000\t{i+1}\t32\t0\t0\t0\t0\n"
        self.path.write_text(text)
        self.assertEqual(analyze(self.d)["gather_parts"],
                         dict(pairs=1, unpaired=0, discarded_parts=0, min_groups=16, max_groups=16))

    def test_gather_span_requires_a_complete_bounded_region(self):
        spans = GatherSpans()
        start = "list start, before a draw or dispatch"
        first = "lit/gather/1x0x8 | compute 2dc364df5d3278b8"
        second = "lit/gather/1x0x8 | compute 940c2635dc1312f4"
        for marks in ([first, second, "lit/tail"], [start, first, second],
                      [start, first, second.replace("1x0", "1x1"), "lit/tail"],
                      [start, first, second, "clipped", "lit/tail"],
                      [start, first, "lit/tail", second, "lit/tail"]):
            for name in marks:
                spans.observe("phase 1", name, 300, name != "clipped")
            spans.observe("phase 2", "", 0, True)
        self.assertEqual(spans.report(), {"shader": dict(spans=1, mean_ms=1.5)})

    def test_gather_cycle_requires_complete_matching_pairs(self):
        for route, bits in [("original", "0x0"), ("shader", "1x0"), ("batch", "0x1"), ("both", "1x1"),
                            ("handwritten", "2x0"), ("compact", "3x0")]:
            _, op, _, dims = decode(f"lit/gather/{bits}x8 | compute 2dc364df5d3278b8")
            self.assertEqual(workload(op, dims), dict(route=route, parts=8))
        for label in ["lit/gather/1x0x8 | compute abc", "lit/gather/1x1x7 | compute 940c2635dc1312f4"]:
            with self.assertRaises(ValueError):
                decode(label)
        marks = [("lit/clamp/2x12x1", 8), ("lit/tail", 1), ("lit/clamp-wait/1x0", 9),
                 ("lit/tail", 1), ("compute x", 1)]
        self.assertEqual(gather_setup(marks, "compute x"), 20)
        self.assertIsNone(gather_setup(marks, "compute y"))
        self.assertIsNone(gather_setup(marks[1:], "compute x"))
        result = gather_comparison([(1, "shader", 600, 32, None), (0, "shader", 2000, 32, None),
                                    (1, "batch", 900, 32, None), (0, "both", 1500, 64, 20), (1, "both", 350, 32, 30)])
        self.assertEqual(result["unpaired"], 3)
        self.assertEqual(result["routes"], {"both": dict(pairs=1, mean_ms=1.85, median_ms=1.85,
                                                        p95_ms=1.85, min_groups=3, max_groups=3,
                                                        setup_pairs=1, with_setup_ms=1.9)})
        row = gather_comparison([(0, "shader", 40, None, None), (1, "shader", 20, None, 4)])["routes"]["shader"]
        self.assertIsNone(row["min_groups"])
        self.assertIsNone(row["with_setup_ms"])
        with self.assertRaises(ValueError):
            gather_comparison([(0, "batch", 200, 31, None)])

    def test_gather_pairs_counts_and_clipped_edges(self):
        calls = [(1, 32), (0, 218624*32), (1, 40576*32), (0, 0), (1, 259200*32), (0, 32)]
        self.assertEqual(gather_coverage(calls),
                         dict(pairs=2, unpaired=2, min_groups=259200, max_groups=259200))
        self.assertEqual(gather_coverage([(0, 32), (0, 64), (1, 0)]),
                         dict(pairs=1, unpaired=1, min_groups=2, max_groups=2))
        for invalid in (33, (8*65535+1)*32):
            with self.assertRaises(ValueError):
                gather_coverage([(0, invalid)])

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        (self.d / "tp-log.txt").write_text("lap 1 start unix=1\nlap 1 end unix=1.100\n")
        (self.d / "frames-1.csv").write_text("unix_us,interval_us\n1050000,50000\n1100000,50000\n")
        self.path = self.d / "gpu-1.tsv"
        self.path.write_text("""vint-gpu-v1
H\t999999\t0
N\t0\tphase 1: lighting\tcompute a
N\t1\tphase 1: lighting\tlit/dispatch/8x4x1 | compute a
N\t2\tphase 1: lighting\tlit/tail
N\t3\tphase 1: lighting\tlit/enhanced/2x3
N\t4\tphase 11: scene, water\tcompute a
N\t5\tphase 1: lighting\tlit/indirect-draw/6x16x1 | draws: vertex b + pixel c
S\t0\t1\t990000\t1000000\t990000\t990000\t1\t0\t0
L\t0\t1\t999000\t1103000\t0:3000\t1:12000\t2:1000\t1:8000\t2:0\t3:2000\t4:70000\t5:8000
H\t1101000\t0
""")
        self.manifest = self.d / "manifest.json"
        self.manifest.write_text(json.dumps(dict(sha256="abc", history={}, env={"VINT_LIGHTING_PROFILE": "1"})))

    def test_split_repeated_calls_and_clip_boundaries_without_counting_partial_calls(self):
        r = analyze(self.d, {"a": "probe"})
        self.assertEqual(r["mode"], "commands")
        self.assertEqual(r["lighting_ms"], 15)
        self.assertEqual(r["categories_ms"], {"bind and setup": 1, "dispatch": 10, "tail": .5,
                                             "barrier": 1, "draw": 2.5})
        self.assertEqual(r["programs_ms"]["probe [compute a]"], 10)
        self.assertEqual(r["detail"][0]["complete_marks"], 2)
        self.assertEqual(r["detail"][0]["workload"], {"groups": (8, 4, 1)})
        self.assertEqual(r["detail"][1]["complete_marks"], 0)
        self.assertIsNone(r["detail"][1]["p95_mark_ms"])
        self.assertEqual(r["detail"][1]["workload"], dict(max_records=6, stride_bytes=16, count_buffer=True))

    def test_named_gather_batches_count_invocations_and_exclude_clipped_tail(self):
        info = json.loads(self.manifest.read_text())
        info["env"]["VINT_LIGHTING_PROFILE"] = "2"
        self.manifest.write_text(json.dumps(info))
        first = "lit/indirect-dispatch/8x16x0 | compute 2dc364df5d3278b8"
        second = "lit/indirect-dispatch/8x16x0 | compute 940c2635dc1312f4"
        text = self.path.read_text().replace("lit/dispatch/8x4x1 | compute a", first)
        text = text.replace("lit/indirect-draw/6x16x1 | draws: vertex b + pixel c", first)
        text = text.replace("lit/tail", second)
        for mark, n in [(1, 64), (2, 32), (3, 0), (4, 96), (7, 32)]:
            text += f"Z\tL\t1\t999000\t{mark}\t{n}\t0\t0\t0\t0\n"
        self.path.write_text(text)
        result = analyze(self.d, {"2dc364df5d3278b8": "first"})
        self.assertEqual(result["gather_batches"],
                         dict(pairs=2, unpaired=0, min_groups=3, max_groups=3))

    def test_lost_bad_or_missing_detail_is_rejected(self):
        for name in ("lit/draw/1x1", "lit/mesh/1x1x1 | unknown", "lit/other/1x1"):
            with self.assertRaises(ValueError):
                decode(name)
        good = self.path.read_text()
        for bad in (good.replace("1101000\t0", "1101000\t1"),
                    good.replace("lit/", "other/"), good.replace("phase 1:", "phase 2:")):
            self.path.write_text(bad)
            with self.assertRaises(ValueError):
                analyze(self.d)

    def test_wave_fronts_only_for_verified_whole_groups(self):
        header = b"; NumThreads=(8,8,1)\n; WaveSize=32\n"
        self.assertTrue(wave32_shape(header))
        self.assertFalse(wave32_shape(header.replace(b"32", b"64")))
        self.assertFalse(wave32_shape(header.replace(b"8,8", b"1,8")))
        self.assertEqual(launch_sizes([0, 0, 32, 2016, 2048, 4096]),
                         dict(calls=6, empty_calls=2, active_below_64_waves=2,
                              active_median_waves=63, max_waves=128))
        with self.assertRaises(ValueError):
            launch_sizes([33])

    def test_ray_attribution_requires_matching_runtime_bytes_and_calls(self):
        dump = b"""declare void @dx.op.rayQuery_TraceRayInline(...)
; call void @dx.op.rayQuery_TraceRayInline(...)
  call void @dx.op.rayQuery_TraceRayInline(i32 179)
  %12 = call i1 @dx.op.rayQuery_Proceed.i1(i32 180)
"""
        self.assertEqual(ray_sites(dump), 1)
        self.assertEqual(ray_sites(dump.split(b"  call")[0]), 0)
        with self.assertRaises(ValueError):
            ray_sites(dump.split(b"  %12")[0])
        program = "probe [compute 1234567812345678]"
        report = dict(mode="counters", programs_ms={program: 1.2, "compute abc": 5})
        (self.d / "err.log").write_text(
            'shader replaced hash="1234567812345678" stage="compute" size=1 vkd3d_hash=af63bd4c8601b7be digest=kept\n')
        shader = self.d / "1234567812345678.compute.dxil"
        shader.write_bytes(b"a")
        with patch("lighting_profile.subprocess.check_output", return_value=dump):
            verified = ray_report(self.d, report, "dxc", self.d)
            self.assertEqual(verified["programs_ms"], {program: 1.2})
            log = self.d / "err.log"
            original = log.read_text()
            pair = original + original.replace("af63bd4c8601b7be", "0000000000000000")
            # A post-process toggle may load two variants outside phase 1.
            log.write_text(original + pair.replace("1234567812345678", "abcdef1234567890"))
            self.assertEqual(ray_report(self.d, report, "dxc", self.d), verified)
            log.write_text(pair)
            with self.assertRaisesRegex(ValueError, "ambiguous"):
                ray_report(self.d, report, "dxc", self.d)
            log.write_text(original)
            shader.write_bytes(b"b")
            with self.assertRaisesRegex(ValueError, "mismatch"):
                ray_report(self.d, report, "dxc", self.d)

    def test_comparisons_and_split_arguments(self):
        before = analyze(self.d)
        after = analyze(self.d)
        after["settings"]["env"]["VINT_SHADER_TUNE"] = "a"
        self.assertEqual(compare(before, after)["lighting_ms"], 0)
        self.assertFalse(compare(before, after)["seed_hash_verified"])
        before["settings"]["seed_sha256"] = "seed"
        after["settings"]["seed_sha256"] = "other"
        with self.assertRaisesRegex(ValueError, "save seeds"):
            compare(before, after)
        after["settings"]["seed_sha256"] = "seed"
        self.assertTrue(compare(before, after)["seed_hash_verified"])
        self.assertEqual(workload("indirect-part", (4, 8, 1)), {"part_index": 4, "parts": 8})
        after["settings"]["env"]["VINT_RESOLUTION"] = "changed"
        with self.assertRaises(ValueError):
            compare(before, after)
        self.manifest.unlink()
        self.path.write_text(self.path.read_text().replace("lit/", "other/"))
        old = analyze(self.d)
        self.assertEqual(old["mode"], "stretches")
        with self.assertRaises(ValueError):
            compare(old, after)

    def test_draw_counters_require_all_draws_and_exclude_partial_or_empty_work(self):
        info = json.loads(self.manifest.read_text())
        info["env"]["VINT_LIGHTING_PROFILE"] = "3"
        self.manifest.write_text(json.dumps(info))
        source = self.path.read_text()
        record = "Z\tL\t1\t999000\t7\t0\t1000000\t6\t2\t0\n"
        with self.assertRaisesRegex(ValueError, "missing lighting counter"):
            analyze(self.d)
        self.path.write_text(source + record)
        self.assertIsNone(analyze(self.d)["detail"][1]["ms_per_million_ps_invocations"])
        source = source.replace("4:70000\t5:8000", "5:8000\t4:70000")
        record = record.replace("000\t7", "000\t6")
        self.path.write_text(source + record)
        result = analyze(self.d, {"c": "TL_PS_Example"})
        self.assertEqual(result["mode"], "draw counters")
        draw = next(r for r in result["detail"] if r["category"] == "draw")
        self.assertEqual(draw["marks_with_pixels"], 1)
        self.assertEqual(draw["ms_per_million_ps_invocations"], 8)
        tiled = result["tiled_materials"]
        self.assertEqual(tiled["ms_per_present"], 4)
        self.assertEqual(tiled["ps_invocations_per_present"], 500000)
        self.assertEqual(tiled["ms_per_million_ps_invocations"], 8)
        self.assertIsNone(analyze(self.d)["tiled_materials"])
        self.path.write_text(source + record.replace("1000000", "0"))
        empty = analyze(self.d, {"c": "TL_PS_Example"})["tiled_materials"]
        self.assertEqual(empty["complete_ms_without_pixels_per_present"], 4)
        self.assertIsNone(empty["ms_per_million_ps_invocations"])
        self.path.write_text(source + record + record.replace("000\t6", "000\t1"))
        with self.assertRaisesRegex(ValueError, "does not match"):
            analyze(self.d)

    def test_counts_join_by_submission_start_and_mark_and_exclude_partial_calls(self):
        info = json.loads(self.manifest.read_text())
        info["env"]["VINT_LIGHTING_PROFILE"] = "2"
        self.manifest.write_text(json.dumps(info))
        extra = ("Z\tL\t1\t999000\t3\t0\t0\t0\t0\t0\n"
                 "Z\tL\t1\t999000\t1\t1024\t0\t0\t0\t0\n"
                 "Z\tL\t1\t999000\t7\t0\t1000\t6\t2\t0\n")
        source = self.path.read_text()
        self.path.write_text(source + extra)
        sizes = {}
        r = analyze(self.d, dispatch_sizes=sizes)
        self.assertEqual(sizes, {"compute a": [1024, 0]})
        self.assertEqual(r["mode"], "counters")
        self.assertEqual(r["detail"][0]["work_per_present"]["cs_invocations"], 512)
        self.assertEqual(r["detail"][0]["work"]["no_shader_invocations"], 1)
        self.assertEqual(r["detail"][0]["no_shader_invocations_ms_per_present"], 4)
        self.assertEqual(r["detail"][1]["work"], {})
        for bad in (extra + extra, extra.replace("999000\t1", "999001\t1"), extra.replace("999000\t1", "999000\t2")):
            self.path.write_text(source + bad)
            with self.assertRaises(ValueError):
                analyze(self.d)
