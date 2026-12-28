"""Offline synthetic traces for the GPU profile reader."""
import tempfile
import unittest
from pathlib import Path
from gpu_profile import analyze, clock, cpu_overlap, fence_split, split_gap


class ProfileTests(unittest.TestCase):
    def test_mesh_pairs_rank_draws_and_canonicalize_selection(self):
        from gpu_profile import mesh_pairs
        a, b, c = (s * 16 for s in "abc")
        q = dict(missing_sends=0, starts_before_send_50us=0, programs_ms={
            f"draws: mesh {b} + pixel {c}": 2, f"draws: mesh {a} + pixel {b}": 1,
            f"draws: mesh {b} + pixel {a}": 0, f"draws: vertex {a} + pixel {c}": 9,
            f"draws: mesh {c}": 4,
        })
        self.assertEqual(mesh_pairs(q, 1), f"{b}:{c}")
        self.assertEqual(mesh_pairs(q, 5), f"{a}:{b},{b}:{c}")
        for bad in (q | {"missing_sends": 1}, q | {"programs_ms": {}}, q | {"starts_before_send_50us": 1}):
            with self.assertRaises(ValueError):
                mesh_pairs(bad, 2)

    def test_calibration_and_outlier(self):
        wall, scale, _ = clock([(100, 2_000_000, 499, 501), (200, 2_000_000, 900, 1200)])
        self.assertEqual(scale, .5)
        self.assertEqual(wall(200), 550)
        with self.assertRaises(ValueError):
            clock([(100, 0, 100, 101)])

    def test_submicrosecond_lists_do_not_run_backwards_at_unix_scale(self):
        # A gentle decrease in the fitted clock offset crosses a half-ULP
        # boundary between two ticks that are 10 ns apart.
        epoch = 1_800_000_000_000_000
        wall, _, _ = clock([(100, 100_000_000, epoch+1, epoch+1),
                            (100_000_100, 100_000_000, epoch+1_000_000, epoch+1_000_000)])
        t = 12_500_100
        self.assertLessEqual(wall(t), wall(t+1))
        self.assertEqual(wall(t+100), epoch+125_001.75)
        self.assertEqual(wall(100_000_100), epoch+1_000_000)

    def test_partition_and_clipping(self):
        self.assertEqual(split_gap(0, 100, 30, False, 1), {"unsent": 30, "copy": 70})
        self.assertEqual(split_gap(0, 100, 20, True, 1), {"inside": 100})
        self.assertEqual(split_gap(0, 100, None, False, 1), {"unknown": 100})
        for sent in [-20, 0, 20, 100, 120]:
            self.assertEqual(sum(split_gap(0,100,sent,False,3).values()),100)
        self.assertEqual(fence_split(30, 100, (20, 50, 80)),
                         {"through_incomplete":20,"uncertain":30,"after_complete":20})
        self.assertEqual(fence_split(30,100,(20,50,0)), {"unobserved":70})
        stages = [(30,-5,"a"), (55,29,"b"), (105,65,"c")]
        self.assertEqual(cpu_overlap(stages,0,100), {"a":30,"b":25,"c":35,"unattributed":10})

    def test_wait_classification(self):
        for mask, name in [(0, "none"), (1, "copy"), (2, "other"), (4, "fetch"), (5, "mixed")]:
            self.assertEqual(split_gap(10, 80, 5, False, mask), {"unsent": 0, name: 70})
        self.assertEqual(fence_split(10, 80, None), {"unobserved": 70})
        self.assertEqual(fence_split(10, 80, (5, 8, 9))["after_complete"], 70)
        self.assertEqual(fence_split(10, 80, (5, 90, 92))["through_incomplete"], 70)

    def test_failed_warmup(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/"tp-log.txt").write_text("settling at the start for 35 s\n")
            with self.assertRaisesRegex(ValueError, "completed"):
                analyze(folder)

    def test_flight(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/"tp-log.txt").write_text("lap 1 start unix=1\nlap 1 end unix=1.100\n")
            (folder/"frames-1.csv").write_text("unix_us,interval_us\n1050000,50000\n1100000,50000\n")
            path = folder/"gpu-1.tsv"
            path.write_text("""vint-gpu-v1
H\t999999\t0
N\t0\tlighting\tcompute a
N\t1\t\tdraws: ps b
S\t0\t1\t990000\t1000000\t990000\t990000\t1\t0\t0
S\t0\t2\t1050000\t1000000\t1050000\t1050000\t4\t1\t7
F\t0\t7\t1040000\t1055000\t1060000
C\t4\t11\t1050000\t10000
L\t0\t2\t1070000\t1110000\t1:40000
L\t0\t1\t999000\t1030000\t0:31000
H\t1101000\t0
""")
            q = analyze(folder)["queues"][0]
            self.assertEqual(q["active_ms"], 30)
            self.assertEqual(q["phases_ms"]["lighting"], 15)
            self.assertEqual(q["between_ms"], 20)
            self.assertEqual(q["copy_visibility_ms"]["after_complete"], 5)
            self.assertEqual(q["unsent_stages_ms"]["texture"], 5)
            self.assertEqual(q["unsent_previous_ms"], {"compute a": 10})
            self.assertEqual(q["copy_next_ms"], {"draws: ps b": 10})
            self.assertEqual(q["copy_early_send_ms"], {})
            self.assertEqual(q["gaps_ge100_ms"], {})
            valid = path.read_text()
            path.write_text(valid.replace("1050000\t1000000\t1050000\t1050000",
                                          "1020000\t1000000\t1020000\t1020000"))
            q = analyze(folder)["queues"][0]
            self.assertEqual(q["copy_early_send_ms"]["through_incomplete"], 12.5)
            path.write_text(valid.split("H\t1101000")[0])
            with self.assertRaisesRegex(ValueError, "post-roll"):
                analyze(folder)
            path.write_text(valid)
            with path.open("a") as f:
                f.write("H\t1102000\t1\n")
            with self.assertRaises(ValueError):
                analyze(folder)


if __name__ == "__main__":
    unittest.main()
