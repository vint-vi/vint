import unittest

from barrier_profile import LABEL, neighbors


class BarrierTests(unittest.TestCase):
    def test_clips_neighbors_at_phase_and_list_boundaries(self):
        labels = {1: ("post", "compute A"), 2: ("post", LABEL),
                  3: ("post", "compute B"), 4: ("lighting", LABEL)}
        data = b"2:3\t1:5\t2:7\t3:2\t4:1"
        self.assertEqual(list(neighbors(data, labels, LABEL)), [
            (0, 3, "post", "(list boundary)", "compute A"),
            (8, 7, "post", "compute A", "compute B"),
            (17, 1, "lighting", "(phase boundary)", "(list boundary)")])
        self.assertEqual(list(neighbors(data, labels, "absent")), [])


if __name__ == "__main__":
    unittest.main()
