"""Task joins and card clock units, including partial intervals."""
import unittest

from task_profile import Tasks, pool, length, merged, idle_recorders


class TaskTests(unittest.TestCase):
    def test_pool_fields(self):
        self.assertIsNone(pool(0))
        self.assertEqual(pool(1 << 63 | 32768 << 14 | 63 << 7 | 64), (64, 63, 32768))
        for bad in (65, 8 << 7 | 3, 32769 << 14 | 1):
            with self.assertRaises(ValueError):
                pool(bad)

    def test_unions_and_boundary_clipping(self):
        spans = merged([(20, 50), (10, 30), (10, 30), (50, 60), (80, 100)])
        self.assertEqual(spans, [(60, 10), (100, 80)])
        self.assertEqual(length(spans, 30, 90), 40)
        self.assertEqual(length(spans, 60, 80), 0)
        # A disjoint clip may put the new left bound past the right one,
        # even when a larger empty interval surrounds both.
        self.assertEqual(length(spans, 40, 30), 0)
        self.assertEqual(length(spans, 40, 40), 0)

    def test_two_clipped_joins_and_idle(self):
        data = Tasks()
        busy = 8 | 8 << 7
        asleep = 8 | 7 << 7 | 1 << 14
        data.accept(b"J", 1000, 11, 9, 1 << 63 | asleep << 32 | busy, 11 << 32 | 3)
        data.accept(b"j", 4000, 11, 9, 1300, 0)
        data.accept(b"I", 5000, 3, 0, 2000, 3000)
        data.accept(b"J", 6000, 11, 32, busy, 10 << 32 | 2)
        data.accept(b"I", 10000, 4, 1, 100, 3000)
        data.accept(b"j", 11000, 11, 32, 1600, 0)
        result = data.describe(2000, 9000, 2, {11: [(3200, 1800, "wait", 3)]},
                               {"sync": [(2200, 5100)]}, {"sync": [(2200, 3100, 1, 2)]})
        splits = result["times_ms"]
        self.assertEqual(result["join_count"], 2)
        self.assertEqual(splits["join"], 2.5)
        self.assertEqual(splits["clock_idle"], 2.5)
        self.assertEqual(splits["join_and_clock_idle"], 2)
        self.assertEqual(splits["idle_in_join_with_sleepers"], 1)
        self.assertEqual(splits["idle_in_join_main_wait"], .6)
        self.assertEqual(splits["join_and_sync_unsent"], .9)
        self.assertEqual(splits["join_and_sync_prefix"], .45)
        self.assertEqual(splits["join_idle_outside_submit_lower"], .95)
        self.assertEqual(splits["join_idle_outside_submit_upper"], 1.5)
        self.assertEqual(result["sites"][0]["counts"]["sleeping_with_work"], 1)
        self.assertEqual(result["sites"][0]["ms"]["clock_idle"], 1)

    def test_replaced_join_reports_window_separately(self):
        d = Tasks(bound_unpaired=True)
        d.accept(b"J", 0, 2, 1, 0, 1)
        d.accept(b"J", 20, 2, 5, 0, 1)
        d.accept(b"j", 40, 2, 5, 1, 0)
        d.accept(b"I", 30, 6, 0, 0, 15)
        r = d.describe(10, 60, 2, {}, {}, {})
        self.assertEqual(r["times_ms"]["join"], .01)
        self.assertEqual(r["times_ms"]["join_and_clock_idle"], .005)
        self.assertEqual(r["unpaired"], dict(total=1, in_window=1, window_ms=.005, idle_ms=.0025))
        with self.assertRaises(ValueError):
            d.accept(b"j", 50, 2, 1, 1, 0)
        d.accept(b"J", 60, 2, 2, 0, 1)
        with self.assertRaises(ValueError):
            d.accept(b"J", 59, 2, 1, 0, 1)
        with self.assertRaises(ValueError):
            d.describe(0, 100, 2, {}, {}, {})

    def test_idle_recorders_counts_overlapping_waits_once(self):
        # An idle interval divided into two by a join. Two open lists and
        # a nested wait track how many recording threads could be running.
        empty = merged([(0, 1500)])
        joins = merged([(0, 500)])
        recording = {1: [(900, 200)], 2: [(1000, 300)]}
        waits = {1: [(600, 400, "wait", 7), (700, 500, "sleep", 0)],
                 2: [(1100, 450, "wait", 5)]}
        r = idle_recorders(empty, joins, recording, waits, 1, 100, 1100, 1)
        self.assertEqual(r["join"], {"none": .1, "one": .15, "two_to_four": .1, "all_waiting": .05})
        self.assertEqual(r["outside"], {"none": .1, "all_waiting": .3, "one": .2})
        self.assertEqual(r["main_open"], {"join": .3, "outside": .4})
        self.assertEqual(r["open_threads"], {"0": .2, "1": .2, "2": .6})

    def test_bad_pairs_are_rejected(self):
        d = Tasks()
        with self.assertRaises(ValueError):
            d.accept(b"j", 0, 2, 1, 1, 1)
        d.accept(b"J", 1, 2, 1, 0, 1)
        for kind, tid, key in [(b"J", 2, 1), (b"j", 2, 3), (b"j", 4, 1)]:
            with self.assertRaises(ValueError):
                d.accept(kind, 2, tid, key, 1, 1)
        with self.assertRaises(ValueError):
            d.describe(0, 100, 1, {}, {}, {})


if __name__ == "__main__":
    unittest.main()
