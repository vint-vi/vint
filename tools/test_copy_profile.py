"""Synthetic copy probes and render audit. No title data required."""
import tempfile
import unittest
from pathlib import Path

from copy_profile import packets, partition, pipeline_audit, render_audit, report, union_us
from gpu_profile import analyze
from copy_profile import table_audit, upload_audit, upload_changes, upload_watch


class CopyTests(unittest.TestCase):
    def test_table_biases_require_a_complete_group(self):
        rows = [(5, 1, 0, 0), (6, 5, 2, 0), (7, 8, 3, 1), (8, 4, 0, 1)]
        result = table_audit(rows, 5, 7, 2)
        self.assertEqual(result, dict(binds=1, direct=.5, fallback=.5, words=6.5,
                                     shifts=2.5, direct_shifts=1.5))
        for invalid in [(7, 0, 0, 1), (7, 13, 0, 1), (7, 2, 3, 1), (7, 4, 1, 2)]:
            with self.assertRaises(ValueError):
                table_audit([invalid], 5, 8, 1)

    def test_upload_watch_requires_exact_pairing_and_full_fallback(self):
        comparison = [(7, 65536, 1, 8192, 8192, 1)]
        short = (7, 65536, 4096, 4096, 1, 1, 0, 1)
        missed = (7, 65536, 4096, 65536, 1, 1, 1, 1)
        failed = (7, 65536, 65536, 65536, 0, 1, 0, 0)
        result = upload_watch([missed, failed], comparison*2, 5, 9, 2)
        self.assertEqual(result["misses"], 1)
        self.assertEqual(result["read_failures"], 1)
        self.assertEqual(result["per_present"]["unavailable"], .5)
        for rows in ([], [short, short], [short[:4]+(0, 1, 0, 1)],
                     [short[:6]+(1, 1)], [short[:7]+(0,)], [(8, *short[1:])]):
            with self.assertRaises(ValueError):
                upload_watch(rows, comparison, 5, 9, 2)

    def test_upload_changes_include_misses_and_ignore_outside_frames(self):
        rows = [(5, 12, 1, 0, 0, 0), (6, 12, 1, 0, 0, 0), (7, 12, 0, 12, 12, 1),
                (8, 20, 1, 8, 16, 2), (9, 99, 0, 99, 99, 1)]
        result = upload_changes(rows, 5, 8, 2)
        self.assertEqual(result["all"], dict(writes=1.5, bytes=22, matched=1, identical=.5,
                                             dirty_bytes=10, span_bytes=14, regions=1.5))
        self.assertEqual(result["12"]["writes"], 1)
        self.assertNotIn("99", result)
        for invalid in [(7, 5, 1, 6, 6, 1), (7, 5, 0, 0, 0, 0), (7, 5, 1, 4, 2, 0)]:
            with self.assertRaises(ValueError):
                upload_changes([invalid], 5, 8, 2)

    def test_ready_profiles_include_overflow_beyond_top_twenty_only_in_lap(self):
        events = [(60_000, 100, 50_000, 2, 1, 1, 0, k) for k in range(1, 23)]
        events.extend([
            (70_000, 101, 60_000, 1, 1, 1, 0, 1),  # duplicate variant
            (60_000, 102, 50_000, 0, 0, 1, 1, 2),
            (60_000, 103, 50_000, 0, 0, 5, 1, 3),  # left out
            (60_000, 104, 50_000, 2, 1, 2, 1, 4),  # unresolved
            (60_000, 105, 49_999, 0, 0, 1, 1, 5),  # short
            (60_000, 106, 50_000, 2, 0, 1, 1, 6),  # regular mesh
            (60_000, 107, 50_000, 0, 0, 1, 0, 0),  # missing key
            (59_999, 108, 50_000, 0, 0, 1, 1, 8),  # partly before
            (95_001, 109, 50_000, 0, 0, 1, 1, 9),  # partly after
        ])
        data = pipeline_audit(events, 10_000, 95_000, 10)
        self.assertEqual(len(data["longest"]), 20)
        self.assertEqual(data.get("ready_50ms"), {
            "compute": ["00000000000000010000000000000002"],
            "quad": [f"{k:032x}" for k in range(1, 23)],
        })

    def test_owned_read_and_wait_units_and_clipping(self):
        rows = [(2000, 3, 1500000, 400, 0, 7, 1, 0), (4000, 3, 1000000, 100000, 1, 4, 0, 1),
                (6000, 4, 1000000, 1200000, 0, 1, 2, 2)]
        locks = [(3500, 10, 4, 2000000, 0, 0, 1, 2000)]
        data = upload_audit(rows, locks, 1000, 5000, 2, [(1200, 1550), (1300, 1800)])
        self.assertEqual(data["union_ms"], 1)
        self.assertEqual(data["by_source"]["committed"]["cpu_ms"], .5)
        self.assertEqual(data["by_role"]["object/first"]["unsent_ms"], .3)
        self.assertEqual(data["by_size"]["medium"]["bytes"], 50000)
        self.assertEqual(data["locks"]["submit"]["acquisition_ms"], .001)
        self.assertEqual(data["locks"]["first_with_map"]["calls"], 2)
        with self.assertRaises(ValueError):
            upload_audit([(2000, 1, 1, 4, 0, 2, 1, 0)], [], 1000, 3000, 1)

    def test_pipeline_audit_overlap_and_coverage(self):
        r = pipeline_audit([(4000, 1, 3500, 0, 0, 1, 0, 1), (13000, 2, 10000, 2, 1, 2, 0, 2),
                            (15000, 3, 1000, 1, 0, 1, 0, 3)], 1000, 11000, 2)
        self.assertEqual(r["wall_ms_per_present"], 5.0)
        self.assertEqual(r["by_type"]["mesh quad"]["cpu_us"], 8000)
        self.assertEqual(r["by_type"]["mesh quad"]["over_8ms"], 1)
        self.assertEqual(r["by_type"]["compute"]["cpu_us"], 3000)
        self.assertEqual(r["longest"][0]["status"], "unresolved")

    def test_union_and_chains(self):
        self.assertEqual(union_us([(4, 8), (0, 7), (5, 6), (9, 10)], 3, 9), 5)
        result = partition(1, 20, [(7, 11), (10, 15), (18, 19)], [(0, 5), (4, 6)])
        self.assertEqual(result, dict(before=1, prior=5, marked=9, between=3, after=1))
        for span in [[(0, 1)], [(0, 8)], [(8, 11)], [(3, 10)], [], [(10, 11)]]:
            d = partition(2, 9, span, [(-1, 4)])
            self.assertEqual(sum(d.values()), 7)
            self.assertTrue(all(v >= 0 for v in d.values()))

    def test_packets(self):
        rec = dict(T=[(1, 2, 7, 2, 50), (2, 2, 7, 1, 55), (3, 3, 8, 1, 110)],
                   D=[(1, 0, 7, 1, 1, 8, 51, 57), (1, 1, 7, 1, 3, 13, 58, 61),
                      (2, 0, 7, 6, 2, 9, 63, 66)])
        wall = lambda x: x
        windows, masks, totals, launched = packets(rec, wall, 0, 100)
        self.assertEqual(windows, {7: [(51, 57), (58, 61), (63, 66)]})
        self.assertEqual(masks[7], 7)
        self.assertEqual(totals["heap"]["bytes"], 21)
        self.assertEqual(launched[7], 50)
        for d in [rec["D"][:-1], rec["D"] + rec["D"][:1], [(5, 0, 7, 1, 1, 1, 5, 6)],
                  [(1, 1, 7, 2, 2, 2, 16, 15)]]:
            with self.assertRaises(ValueError):
                packets(dict(rec, D=d), wall, 0, 100)

    def test_render_audit(self):
        events = dict(V=[(100, 0, 1, 1, 1, 1, 9, 1), (200, 1, 1712, 960, 2560, 1440, 0, 0)],
                      E=[(110, 1, 26, 5, 0, 1), (130, 1, 2, 2, 0, 2)])
        a = render_audit(events, 100, 200, 1, ["pipeline: left out pipeline=" + "0"*31 + "1"])
        self.assertEqual(a["dimensions"], {"1712x960->2560x1440": 1})
        self.assertEqual(a["resets"], 0)
        self.assertEqual(a["frames_with_misses"], 1)
        self.assertEqual(a["also_logged_left_out"], 1)
        self.assertEqual(a["commands"]["indirect 10"], 1)

    def test_flight_and_compatibility(self):
        with tempfile.TemporaryDirectory() as d:
            f = Path(d)
            (f/"tp-log.txt").write_text("lap 1 start unix=1\nlap 1 end unix=1.100\n")
            (f/"frames-1.csv").write_text("unix_us,interval_us\n1050000,50000\n1100000,50000\n")
            p = f/"gpu-1.tsv"
            base = """vint-gpu-v1
H\t999999\t0
N\t0\tlighting\tcompute a
S\t0\t1\t990000\t1000000\t990000\t990000\t1\t0\t0
S\t0\t2\t1050000\t1000000\t1050000\t1050000\t4\t1\t7
L\t0\t2\t1070000\t1110000\t0:40000
L\t0\t1\t999000\t1030000\t0:31000
H\t1101000\t0
"""
            p.write_text(base)
            old = analyze(f)
            self.assertIsNone(report(f)["copy"])
            p.write_text(base + """R\t0\t2\t1031000
Z\tK\t1000000\t1000000\t999999\t1000001
Z\tT\t1\t42\t7\t1\t1040000
Z\tD\t1\t0\t7\t8\t4\t144\t1056000\t1060000
Z\tV\t1058000\t1\t1712\t960\t2560\t1440\t0\t0
Z\tU\t1058100\t72\t6\t5\t512
Z\tU\t1110000\t73\t2\t4\t300
Z\tA\t1050000\t73\t2\t512\t4000\t1\t128\t800
Z\tA\t1120000\t74\t1\t32\t8\t0\t0\t0
Z\tB\t1040200\t131072\t1\t4096\t4096\t1
Z\tQ\t1040200\t131072\t4096\t4096\t1\t1\t0\t1
Z\tJ\t1040101\t5\t2\t1
Z\tO\t1040200\t7\t1000\t4096\t1\t1\t1\t1
Z\tW\t1040200\t1\t0\t0\t1\t1000\t0\t0
""")
            self.assertEqual(analyze(f)["queues"], old["queues"])
            r = report(f)
            self.assertEqual(r["copy"]["parts_ms"],
                             dict(before=3, prior=0, marked=2, between=0, after=5))
            self.assertEqual(r["copy"]["by_group_ms"]["reverse"]["0"]["marked"], 2)
            self.assertEqual(r["render"]["evaluations"], 1)
            self.assertEqual(r["changed_per_present"]["all"]["bytes"], 65536)
            self.assertEqual(r["watch"]["per_present"]["staged_bytes"], 2048)
            self.assertEqual(r["tables_per_present"]["direct_shifts"], 1)
            self.assertEqual(r["changed_per_present"]["all"]["span_bytes"], 2048)
            self.assertEqual(r["staging_per_present"]["local"]["bytes"], 256)
            self.assertEqual(r["staging_per_present"]["system"]["cpu_ns"], 400)
            self.assertEqual(r["graphics_routes"], {"object+taken": dict(batches=1, regions=5, bytes=512)})
            p.write_text(base+"Z\tK\t1\t1\n")
            with self.assertRaisesRegex(ValueError, "extension"):
                analyze(f)


if __name__ == "__main__":
    unittest.main()
