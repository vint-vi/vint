import math
import random
import unittest

from queue_overlap import partition, totals


class Queues(unittest.TestCase):
    def test_same_queue_nesting_ties_and_window_clipping(self):
        spans = {1: [(-1, 6), (3, 5), (4, 7), (7, 10)], 2: [(2, 4), (4, 8)],
                 4: [(3, 9), (10, 11), (20, 30)]}
        bands = partition(spans, 0, 12)
        self.assertEqual(bands, {0: 1, 1: 3, 2: 0, 3: 1, 4: 1, 5: 1, 6: 0, 7: 5})
        result = totals(bands, 2)
        self.assertEqual(result["graphics"], .005)
        self.assertEqual(result["compute"], .003)
        self.assertEqual(result["graphics_and_compute"], .003)
        self.assertEqual(result["graphics_or_compute"], .005)
        self.assertEqual(result["copy"], .0035)
        self.assertEqual(result["copy_only"], .0005)
        self.assertEqual(result["unmarked"], .0005)

    def test_boundary_order_and_random_overlaps_match_exhaustive_masks(self):
        rng = random.Random(78)
        for _ in range(80):
            spans = {q: [tuple(sorted((rng.randrange(-4, 21), rng.randrange(-4, 21))))
                         for _ in range(rng.randrange(11))] for q in (1, 2, 4)}
            answer = dict.fromkeys(range(8), 0)
            for t in range(17):
                answer[sum(mask for mask, intervals in spans.items()
                           if any(a <= t < b for a, b in intervals))] += 1
            self.assertEqual(partition(spans, 0, 17), answer)

    def test_reject_invalid_or_unordered_samples(self):
        self.assertEqual(partition({}, 4, 6)[0], 2)
        for spans in [{3: [(0, 1)]}, {1: [(2, 1)]}, {2: [(0, math.nan)]}]:
            with self.assertRaises(ValueError):
                partition(spans, 0, 4)
        with self.assertRaises(ValueError):
            partition({}, 2, 2)
        with self.assertRaises(ValueError):
            totals(partition({}, 0, 1), 0)


if __name__ == "__main__":
    unittest.main()
