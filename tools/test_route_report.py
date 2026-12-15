"""No game, user files or driver required."""
import json
from pathlib import Path
import tempfile
import unittest

from house_walk import CENTER, FRONT, LIVING, Pose, route_metrics
from route_report import compare, house, pass_totals, presentation


class RouteReport(unittest.TestCase):
    def test_boundary_population_keeps_the_outlier(self):
        # The first interval ends at the start and the last is post-roll.
        frames = [(0, 700), (30000, 30000), (150000, 120000), (180000, 30000), (210000, 30000)]
        result = presentation(0, 180000, frames)
        self.assertEqual(result["presents"], 3)
        self.assertEqual(result["frame_ms"], 60)
        self.assertEqual(result["median_ms"], 30)
        self.assertEqual(result["p95_ms"], 120)
        self.assertEqual(result["ge100ms"], 1)
        self.assertAlmostEqual(result["fps"], 1000/60)
        with self.assertRaises(ValueError):
            presentation(0, 180000, frames[::-1])
        with self.assertRaises(ValueError):
            presentation(0, 2000000, frames[1:2])

    def test_counts_are_totals_over_complete_rows(self):
        def row(ms, n, w, us, j, slots):
            return dict(unix_ms=ms, pick_passes=n, pick_worker_passes=w, pick_total_us=us,
                        pick_join_us=j, pick_slots=slots, pick_unowned=0)
        rows = [row(500, 7, 3, 8000, 0, 31), row(1500, 20, 7, 940, 57, 102),
                row(2500, 4, 3, 19000, 3300, 104), row(3500, 6, 1, 31000, 700, 86),
                row(4500, 38, 0, 780, 0, 250)]
        d = pass_totals(1000000, 4000000, rows)
        self.assertEqual(d["passes"], 10)
        self.assertEqual(d["index_ms"], 5)
        self.assertEqual(d["slots"], 19)
        self.assertEqual(d["worker_passes"], 4)
        self.assertEqual(d["join_ms_per_worker_pass"], 1)
        rows[2]["pick_worker_passes"] = 5
        with self.assertRaises(ValueError):
            pass_totals(1000000, 4000000, rows)

    def test_house_recomputes_the_interior_and_checks_the_turn(self):
        rows = [Pose(4., 120, CENTER, LIVING, 7., 0.)]
        for a, b in [(LIVING, FRONT), (FRONT, LIVING)]:
            for i in range(1, 71):
                rows.append(Pose(4. + .1*len(rows), 120 + 3*len(rows), CENTER, a+(b-a)*i/70, 7., 0.))
        turn = next(p for p in rows if p.y <= FRONT+.35)
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name)
            (folder / "done.txt").write_text("house walk ended")
            (folder / "track.csv").write_text("unix_s,frame,x,y,z,heading\n0,1,1,1,1,0\n" +
                "".join(",".join(map(str, p)) + "\n" for p in rows))
            meta = dict(start=4., turn=turn.unix_s, end=18., laps=1, route=route_metrics(rows, 1))
            (folder / "walk.json").write_text(json.dumps(meta))
            lo, hi, measured = house(folder)
            self.assertEqual((lo,hi), (4000000,18000000))
            self.assertAlmostEqual(measured["meters"], 2*(LIVING-FRONT))
            import gpu_profile
            frames = folder / "frames-test.csv"
            frames.write_text("unix_us,interval_us\n" +
                              "".join(f"{t},50000\n" for t in range(3950000, 18100000, 50000)))
            path, first, last, records = gpu_profile.profile_window(folder)
            self.assertEqual(path.name, "gpu-test.tsv")
            self.assertEqual((first, last), (lo, hi))
            self.assertEqual((records[0][0], records[-1][0], len(records)), (4050000, hi, 280))
            import texture_profile
            (folder / "stream-test.csv").write_text(
                "end_us,duration_us,thread,event,id,detail,lost\n"
                "4000000,5000,1,texture,0,0,0\n4050000,2800,1,texture,0,2,0\n"
                "4100000,400,1,mip_plan,0,1,0\n18000001,4000,1,texture,0,0,0\n")
            t = texture_profile.report(folder)
            self.assertEqual(t["presents"], len(records))
            self.assertEqual(t["cpu_ms_per_frame"]["texture"], .01)
            (folder / "fly-end.txt").touch()
            with self.assertRaises(ValueError):
                gpu_profile.profile_window(folder)
            (folder / "fly-end.txt").unlink()
            for changes in [dict(turn=6.), dict(laps=2), dict(start=0.), dict(route=dict(seconds=14.))]:
                (folder / "walk.json").write_text(json.dumps(meta | changes))
                with self.assertRaises(ValueError):
                    house(folder)

    def test_comparison_requires_independent_matched_cases(self):
        left = dict(workload="flight", digest="a"*64, fps=29., p95_ms=46., p99_ms=55.,
                    frame_ms=34., worker_passes=0, index_ms=9., flagged_rows=0)
        right = left | dict(fps=31., worker_passes=1923, index_ms=6.)
        self.assertEqual(compare(left, right)["fps"], 2)
        for changes in [dict(workload="house"), dict(worker_passes=0), dict(digest="b"*64),
                        dict(flagged_rows=1)]:
            with self.assertRaises(ValueError):
                compare(left, right | changes)


if __name__ == "__main__":
    unittest.main()
