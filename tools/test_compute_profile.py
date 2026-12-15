import tempfile
import unittest
from pathlib import Path

from compute_profile import observations, resolve


class ProfileTests(unittest.TestCase):
    def test_requires_slow_matching_compute_and_deduplicates(self):
        records = """end_us,duration_us,thread,event,id,detail,lost
500000,280000,42,pipeline_wait,2,1,0
499999,279999,41,compile,2,1,0
500000,275000,43,pipeline_wait,2,1,0
500000,280000,44,pipeline_wait,3,0,0
499999,279999,45,compile,3,0,0
500000,280000,46,pipeline_wait,4,1,0
950000,280000,47,compile,4,1,0
500000,100000,48,pipeline_wait,5,1,0
500000,280000,49,compile,5,1,0
"""
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "sample.csv"
            path.write_text(records)
            self.assertEqual(list(observations(path, 250000)), ["0000000000000002"])
            path.write_text(records + "990000,0,0,submit,0,1,1\n")
            with self.assertRaises(ValueError):
                list(observations(path, 250000))

    def test_requires_unique_prefix(self):
        prefix = "ab" * 8
        a, b = prefix + "1" * 16, prefix + "2" * 16
        self.assertEqual(resolve(a + "\n" + a, [prefix, prefix]), [a])
        for bad in ("", prefix, a + "\n" + b):
            with self.assertRaises(ValueError):
                resolve(bad, [prefix])


if __name__ == "__main__":
    unittest.main()
