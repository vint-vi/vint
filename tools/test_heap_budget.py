"""Synthetic heap-pass windows, independent of the game and GPU."""
import tempfile
import unittest
from pathlib import Path

from idle_budget import budget
from producer_profile import Call, sidecar


class HeapBudgetTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name) / "producer.tsv"
        self.events = [(1000, 100), (400, 300), (300, 150), (42, 27), (1, 2),
                       (3, 0), (5, 2), (200, 3), (5, 10), (15, 20), (1, 1)]

    def read(self, bad_index=None):
        with self.path.open("w") as f:
            f.write("vint-producer-v1\n900\t0\tH\t0\t0\t0\n")
            for i, (v, d) in enumerate(self.events):
                tid = 8 if i == bad_index else 7
                f.write(f"4500\t{tid}\tK{i:X}\t5\t{v}\t{d}\n")
            f.write("9100\t0\tH\t0\t0\t0\n")
        return sidecar(self.path, 1000, 8000)

    def test_stages_and_nested_watch(self):
        data = self.read()
        stop, start, frame, rec = data.heap[7][0]
        self.assertEqual((stop, start, frame), (4500, 3500, 5))
        self.assertEqual(rec["watch_us"], 300)
        self.assertEqual(rec["collect_us"], 400)
        self.assertEqual(rec["refresh_us"], 50)
        self.assertEqual(rec["same"], 2)

    def test_reject_spliced_missing_and_impossible_groups(self):
        with self.assertRaisesRegex(ValueError, "heap"):
            self.read(5)
        self.events[1] = (400, 410)
        with self.assertRaisesRegex(ValueError, "heap"):
            self.read()
        self.events[1] = (600, 300)
        with self.assertRaisesRegex(ValueError, "heap"):
            self.read()
        self.events[1] = (400, 300)
        self.events[6] = (5, 5)
        with self.assertRaisesRegex(ValueError, "heap"):
            self.read()
        self.events.pop()
        with self.assertRaisesRegex(ValueError, "heap"):
            self.read()

    def test_join_only_same_thread_full_window_and_use_observed_overlap(self):
        data = self.read()
        data.tasks.idle = [(4200, 5300, 0, 0), (5800, 7100, 0, 0)]
        call = Call(7500, 4, 3, 0, 0, 0, members=3, last_close=7400, closer=2, end=8100)
        call.closes = {2: (7400, 7350, None, 1, 1, None),
                       6: (3000, 2000, 4000000, 4, 5, .2),
                       7: (7000, 2000, 20000000, 6, 6, .8)}
        call.windows = [(6, 0, 2000, 3000, None, None),
                        (7, 1, 2000, 7000, None, None),
                        (2, 2, 7350, 7400, None, None)]
        data.calls[2] = call
        data.breakdowns[7, 2000, 7000] = dict(phase=65, callback_us=4000, roots_us=1500)
        groups = {"sync": [(1000, 7800, 4, 2, "upload")]}
        def heap():
            return budget(data, groups, {"sync": [(1000, 8000)]}, 1000, 7900, 1)["recording"]["heap"]
        info = heap()
        self.assertEqual(info["pass_us"]["n"], 1)
        self.assertEqual(info["delayed_tail_ms"], 2.3)
        self.assertEqual(info["intersect_ms"], .3)
        self.assertEqual(info["cut_20_ms"]["total"], .2)
        self.assertEqual(info["cut_20_ms"]["watch"], .06)
        self.assertEqual(info["delayed"]["same"]["p50"], 2)
        self.assertEqual(info["sample_pct"]["put"], 40)
        data.heap[8] = data.heap.pop(7)
        self.assertEqual(heap()["delayed_tail_ms"], 0)
        data.heap[7] = data.heap.pop(8)
        call.closes[7] = (7000, 4000, 20000000, 6, 6, .8)
        call.windows[1] = (7, 1, 4000, 7000, None, None)
        data.breakdowns[7, 4000, 7000] = data.breakdowns.pop((7, 2000, 7000))
        self.assertEqual(heap()["delayed_tail_ms"], 0)


if __name__ == "__main__":
    unittest.main()
