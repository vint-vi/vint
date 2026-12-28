"""Synthetic indoor recordings and a stand-in child, without any real pad or game."""
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import house_run
import house_screen
import house_walk
from house_walk import CENTER, LIVING, Pose
from route_report import score


def recording(folder):
    points = [Pose(10+i/10, i*4, CENTER, LIVING-7.3*i/73, 7., 180.) for i in range(74)]
    points.extend(Pose(17.3+i/10, 292+i*4, CENTER, LIVING-7.3+6.75*i/67, 7., 0.)
                  for i in range(1, 68))
    (folder/"track.csv").write_text("unix_s,frame,x,y,z,heading\n" +
                                    "".join(",".join(map(str, p))+"\n" for p in points))
    (folder/"frames-1.csv").write_text("unix_us,interval_us\n" +
                                       "".join(f"{10000000+i*25000},25000\n" for i in range(1,561)))
    (folder/"logs/perf-1.csv").write_text(
        "unix_ms,pick_passes,pick_worker_passes,pick_slots,pick_total_us,pick_join_us,"
        "pick_unowned,dropped,indirect,fps,card_idle_ms,draws,preparing_ms,vram_used_mb\n" +
        "".join(f"{t*1000},10,10,123,200,10,0,0,0,40,1,8000,2,12000\n" for t in range(10,25)))
    return points[0], points[73], points[-1]


class ScreenTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        for name in ("runtime/fsr", "game", "seed/id", "saves", "history"):
            (self.root/name).mkdir(parents=True)
        for path in ["runtime/vint.exe", "game/title.exe", "saves/one", "seed/id/save"]:
            (self.root/path).write_bytes(b"test")
        for name in house_run.HISTORY:
            (self.root/"history"/name).write_bytes(b"trained")
        (self.root/"seed/id/settings.ini").write_text(
            "frame_rate=60\nframe_gen=off\nresolution=2560x1440\nupscaler_mode=quality\nfsr_version=4.1\n")
        self.args = SimpleNamespace(folder=self.root/"control", mode="screen",
                        preset="1440p-quality", card_budget=None, set=[], compare=None,
                        exe=self.root/"runtime/vint.exe", game=self.root/"game/title.exe",
                        seed=self.root/"seed", saves=self.root/"saves", history=self.root/"history",
                        cache=self.root/"cache")

    def run_screen(self):
        a = self.args

        def start(cmd, *, cwd, env, stdout, stderr):
            stdout.write(b'options set: frame_rate=60, frame_gen=off, frame_generation=off\n')
            stderr.write(b'mean_ms=0.3 samples=256 cold=false\n'
                         b'at="the end" loaded_with_blob=50 made_without=0 no_entry=0 refused=0\n')
            start, turn, end = recording(cwd)
            child = Mock(pid=123, wait=Mock(return_value=0))
            child.poll.side_effect = lambda: 0 if (cwd/"finish").exists() else None

            def controller(command, **kwargs):
                self.assertEqual(command[-3:], ["--start", "auto", "--screen"])
                with (patch.object(sys, "argv", list(map(str, command[2:]))),
                      patch.object(house_walk.Pad, "find_start", return_value="sofa"),
                      patch.object(house_walk.Pad, "enter"),
                      patch.object(house_walk.Pad, "pose", return_value=start),
                      patch.object(house_walk.Pad, "circuit", return_value=(start, turn, end)) as move,
                      patch.object(house_walk.Pad, "record") as full,
                      patch("time.sleep")):
                    house_walk.main()
                    move.assert_called_once_with(setup=True)
                    full.assert_not_called()
                self.assertTrue((cwd/"finish").exists())
                (cwd/"done.txt").write_text("house walk ended")

            driver.side_effect = controller
            return child

        with (patch.object(house_run, "guard"), patch.object(house_run.subprocess, "run") as driver,
              patch.object(house_run.subprocess, "Popen", side_effect=start)):
            house_run.run(a)
        self.assertFalse((a.folder/"score.json").exists())
        return json.loads((a.folder/"screen.json").read_text())

    def test_stops_after_first_return_and_keeps_scores_separate(self):
        result = self.run_screen()
        self.assertEqual(result["workload"], "house-screen")
        self.assertEqual(result["fps_cap"], 60)
        self.assertFalse(result["near_cap"])
        self.assertEqual((result["presents"], result["fps"], result["low_1_fps"]), (560, 40, 40))
        self.assertEqual(result["route"]["crossings"], 2)
        with self.assertRaisesRegex(ValueError, "scoring"):
            score(self.args.folder)
        marker = self.args.folder/"walk-setup.json"
        original = json.loads(marker.read_text())
        for key in ("start", "turn", "end"):
            marker.write_text(json.dumps(original | {key: original[key]+.05}))
            with self.assertRaises(ValueError):
                house_screen.screen(self.args.folder)
        marker.write_text(json.dumps(original))
        (self.args.folder/"err.log").write_text("device removed")
        with self.assertRaisesRegex(ValueError, "startup"):
            house_screen.screen(self.args.folder)

    def test_reject_cap_drift_between_manifest_environment_and_actual_game(self):
        self.run_screen()
        path = self.args.folder/"manifest.json"
        manifest = json.loads(path.read_text())
        self.assertEqual(manifest["fps_cap"], 60)
        for change in [dict(fps_cap=0), dict(env=manifest["env"] | {"VINT_FRAME_RATE": "120"})]:
            path.write_text(json.dumps(manifest | change))
            with self.assertRaisesRegex(ValueError, "60 FPS"):
                house_screen.screen(self.args.folder)
        path.write_text(json.dumps(manifest))
        for line in ("frame_rate=0, frame_gen=off", "frame_rate=60, frame_gen=2x",
                     "frame_rate=60, frame_gen=off, frame_rate=120"):
            (self.args.folder/"out.log").write_text("options set: " + line)
            with self.assertRaisesRegex(ValueError, "60 FPS"):
                house_screen.screen(self.args.folder)

    def test_comparison_recomputes_control_and_refuses_seed_drift_before_launch(self):
        self.run_screen()
        a = self.args
        a.compare, a.folder = a.folder, self.root/"trial"
        (a.compare/"screen.json").write_text('{"fps": 999}')
        a.set = ["VINT_UPLOAD_SPANS=0"]
        delta = self.run_screen()["comparison"]
        self.assertEqual(delta["control_fps"], 40)
        self.assertEqual(delta["fps_change_pct"], 0)
        self.assertEqual(delta["changed_variables"], ["VINT_UPLOAD_SPANS"])
        a.folder = self.root/"drift"
        (a.seed/"id/save").write_bytes(b"changed")
        with (patch.object(house_run, "guard"), patch.object(house_run.subprocess, "Popen") as launch,
              self.assertRaisesRegex(ValueError, "different seed")):
            house_run.run(a)
        launch.assert_not_called()

    def test_historical_summary_uses_paired_absolute_errors(self):
        result = house_screen.summarize([
            (dict(fps=39, following_seconds=22), dict(fps=40)),
            (dict(fps=21, following_seconds=23), dict(fps=20))])
        self.assertAlmostEqual(result["median_abs_pct"], 3.75)
        self.assertAlmostEqual(result["median_bias_pct"], 1.25)
        self.assertAlmostEqual(result["worst_abs_pct"], 5)
        self.assertEqual(result["within_5_pct"], 2)
        self.assertEqual(result["median_following_seconds"], 22.5)

    def test_gain_uses_both_orders(self):
        with (patch.object(house_screen, "abba", return_value={"fps_gain_pct": 8}),
              patch.object(house_screen, "screen", side_effect=[{"fps": x} for x in (39,43,45,41)])):
            result = house_screen.check_gain(["a1", "b1", "b2", "a2"])
        self.assertAlmostEqual(result["first_gain_pct"], 10)
        self.assertAlmostEqual(result["difference_pp"], 2)
