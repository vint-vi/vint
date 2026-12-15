"""Run with python -B tools/test_texture_profile.py."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from texture_profile import CACHE, MB, cache_stats, report


class TextureProfileTests(unittest.TestCase):
    def test_nonoverlapping_costs(self):
        with TemporaryDirectory() as path:
            p = Path(path)
            (p / "tp-log.txt").write_text("lap 1 start unix=1.0\nlap 1 end unix=2.0\n")
            (p / "frames-a.csv").write_text("unix_us\n1000000\n1500000\n2000000\n")
            events = [("texture", 4000), ("mip_plan", 1000), ("mip_regions", 800),
                      ("tex_mirror", 2000), ("desc_total", 1800), ("desc_view", 1200),
                      ("tex_release", 100), ("kept_trim", 350),
                      ("desc_registry", 300), ("desc_reused", 0)]
            with (p / "stream-a.csv").open("w") as f:
                f.write("end_us,duration_us,thread,event,id,detail,lost\n")
                f.write("1000000,987,1,texture,0,10,0\n")
                for name, duration in events:
                    f.write(f"1500000,{duration},1,{name},1,4,0\n")
                f.write("2000001,987,1,texture,2,10,0\n")
            result = report(p)
            self.assertEqual(result["unassigned_ms_per_frame"], 0.45)
            self.assertEqual(result["counts_per_frame"]["desc_view_calls"], 2)
            self.assertEqual(result["counts_per_frame"]["desc_reused_calls"], 2)
            self.assertEqual(result["cpu_ms_per_frame"]["desc_registry"], 0.15)
            self.assertEqual(result["copy_loop_us_per_region"], 200)
            self.assertIsNone(result["cache"])

    def test_cache_frames_and_counts(self):
        sample = dict(zip(CACHE, [512*MB, 480*MB, 16384*MB, 14400*MB, 10, 3, 5, 2, 20*MB]))
        data = cache_stats({1: sample, 2: {"kept_limit": 0}})
        self.assertEqual(data["incomplete"], 1)
        self.assertEqual(data["kept_fraction"], 0.3)
        self.assertEqual(data["misses"], 2)
        self.assertEqual(data["min_after_reserve_mib"], 448)
        self.assertEqual(data["evicted_mib"], 20)
        self.assertEqual(data["limit_mib_min_median_max"], [512]*3)


if __name__ == "__main__":
    unittest.main()
