import json
from pathlib import Path
import tempfile
import unittest
from datetime import timezone

from captures import plain
from fg_display import display, refresh
from fg_report import window
from house_walk import CENTER, FRONT, LIVING, Pose, route_metrics


def row(ms, duration, mode="Hardware Composed: Independent Flip", chain="0x10"):
    return dict(ProcessID=7, SwapChainAddress=chain, PresentMode=mode,
                CPUStartDateTime=f"2026-01-01 00:00:00.{ms:03d}", DisplayLatency=5,
                DisplayedTime=duration, FrameType="Unknown")


START = 1767225600


class Display(unittest.TestCase):
    def test_presentmon_unpadded_hour(self):
        rows = [row(0, 10), row(10, 10)]
        for sample in rows:
            sample["CPUStartDateTime"] = sample["CPUStartDateTime"].replace(" 00:", " 9:")
        start = START + 9 * 3600
        self.assertEqual(display(rows, start, start + .030, 60, timezone.utc)["displayed"], 2)

    def test_display_clock_boundaries_modes_and_interior_blanks(self):
        other = "Hardware: Independent Flip"
        rows = [row(0, 10), row(10, 25), row(35, 15, other), row(50, 24, other),
                row(74, 26, other), row(100, 28, other)]
        # Real display starts are CPU times plus 5 ms. Exclude both partial
        # intervals and ignore the blank just inside the last interval's edge.
        times = [START + ms / 1000 for ms in (10, 15, 36, 40, 55, 67, 79, 80, 105, 111)]
        result = display(rows, START + .010, START + .110, 48, timezone.utc, times)
        self.assertEqual(result["displayed"], 4)
        self.assertEqual(result["transitions"], 1)
        self.assertEqual(result["adjacent"], 2)
        self.assertEqual(result["long"], 3)
        self.assertEqual(result["long_adjacent"], 1)
        self.assertEqual(result["long_with_interior_blank"], 2)
        self.assertEqual(result["p95_ms"], 26)
        self.assertEqual(result["max_ms"], 26)

    def test_missing_data_is_not_a_displayed_frame_or_a_panel_sample(self):
        rows = [row(0, 20), row(10, "NA"), row(20, 20), row(40, 22)]
        out = display(rows, START, START + .070, 50, timezone.utc)
        self.assertEqual((out["displayed"], out["dropped"], out["long"]), (3, 1, 1))
        self.assertIsNone(out["long_with_interior_blank"])

    def test_reject_mixed_chains_and_invalid_or_incomplete_display_series(self):
        for rows, message in (
                ([row(0, 15), row(15, 15, chain="0x20")], "single process"),
                ([row(15, 15), row(0, 15)], "discontinuous"),
                ([row(0, 10), row(10, "nan")], "invalid display"),
                ([row(0, 10), row(20, 10)], "discontinuous"),
                ([row(0, 15), row(15, 15)], "incomplete display")):
            with self.subTest(rows=rows), self.assertRaisesRegex(ValueError, message):
                display(rows, START, START + 2, 48, timezone.utc)

    def test_proxy_call_overlaps_a_long_display_then_recovers(self):
        # Five calls spanning nine on-screen intervals. The late return at
        # 54 ms falls within [35,60). Its next arrival is 4 ms early.
        pm = [row(t, 25 if t == 30 else 10) for t in (0, 10, 20, 30, 55, 65, 75, 85, 95)]
        fg = [dict(unix_us=START*10**6 + t*1000, return_us=t*1000, arrival_us=t*1000-1000,
                   generated=0, proxy_generated=1, result=0) for t in (10, 30, 54, 70, 90)]
        result = display(pm, START, START + .11, 48, timezone.utc, proxy=(fg, 50))
        joined = result["proxy"]
        self.assertEqual(joined["intervals"], 4)
        self.assertEqual(joined["late"], 1)
        self.assertEqual(joined["late_in_long"], 1)
        self.assertEqual(joined["late_then_recovered"], 1)
        self.assertEqual(joined["max_late_in_long_return_ms"], 1)
        self.assertEqual(joined["other_in_long"], 0)
        self.assertEqual(result["displayed"], 9)
        shifted = [dict(r) for r in fg]
        shifted[2]["unix_us"] += 3000
        with self.assertRaisesRegex(ValueError, "wall clock"):
            display(pm, START, START + .11, 48, timezone.utc, proxy=(shifted, 50))
        fg[2]["proxy_generated"] = 0
        with self.assertRaisesRegex(ValueError, "uninterrupted"):
            display(pm, START, START + .11, 48, timezone.utc, proxy=(fg, 50))

    def test_walk_window_requires_validated_motion_and_focus(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)
            bounds = dict(start=1., end=20., focused=True)
            (path / "time.json").write_text(json.dumps(bounds))
            self.assertEqual(window(path), (1000000, 20000000, None))
            with self.assertRaisesRegex(ValueError, "walk"):
                window(path, require_walk=True)
            poses = [Pose(4., 120, CENTER, LIVING, 7., 0.)]
            for a, b in [(LIVING, FRONT), (FRONT, LIVING)]:
                for i in range(1, 71):
                    poses.append(Pose(4. + .1*len(poses), 120 + 3*len(poses),
                                      CENTER, a+(b-a)*i/70, 7., 0.))
            turn = next(p for p in poses if p.y <= FRONT+.35)
            walk = dict(start=4., turn=turn.unix_s, end=18., laps=1, route=route_metrics(poses, 1))
            (path / "walk.json").write_text(json.dumps(walk))
            (path / "done.txt").write_text("house walk ended")
            (path / "track.csv").write_text("unix_s,frame,x,y,z,heading\n" +
                                           "".join(",".join(map(str, p)) + "\n" for p in poses))
            self.assertEqual(window(path, require_walk=True), (4000000, 18000000, walk["route"]))
            (path / "time.json").write_text(json.dumps(dict(bounds, focused=False)))
            with self.assertRaisesRegex(ValueError, "focus"):
                window(path, require_walk=True)
            (path / "time.json").write_text(json.dumps(dict(bounds, start=5.)))
            with self.assertRaisesRegex(ValueError, "cover"):
                window(path)
            (path / "time.json").unlink()
            (path / "walk.json").write_text(json.dumps(dict(walk, turn=4.)))
            with self.assertRaisesRegex(ValueError, "disagree"):
                window(path)

    def test_dxgi_uses_complete_windows_and_separates_confirmation_from_requests(self):
        def sample(second, fields):
            return (f"2026-01-01T00:00:0{second}.000000Z INFO vint_gpu::host: "
                    f"DXGI refresh counters elapsed_ms=1000 {fields}")
        text = "\n".join([
            sample(1, "presents=30 refreshes=240"),
            sample(2, "presents=60 refreshes=65 originals=30 generated=30 proxy_generated=30 "
                      "al2_registrations=31 al2_errors=1 fg_present_max_us=2150"),
            sample(3, "presents=59 refreshes=58 originals=30 generated=30 proxy_generated=30 "
                      "al2_registrations=30 al2_errors=0 fg_present_max_us=480"),
            sample(4, "presents=60 refreshes=60"),
        ])
        result = refresh(text.splitlines(), START + .5, START + 3)
        self.assertEqual((result["presents"], result["refreshes"]), (119, 123))
        self.assertEqual(result["proxy_generated"], 60)
        self.assertEqual(result["al2_registrations"], 61)
        self.assertEqual(result["al2_errors"], 1)
        self.assertEqual(result["fg_present_max_us"], 2150)
        self.assertEqual(result["net_extra"], 4)
        self.assertEqual(result["extra_windows"], 1)
        self.assertEqual(result["matched_windows"], 0)
        self.assertEqual(result["max_extra"], 5)
        self.assertIsNone(refresh([], START, START + 1))

    def test_console_colours_and_older_missing_counters(self):
        line = ("\x1b[2m2026-01-01T00:00:02Z\x1b[0m INFO DXGI refresh counters "
                "\x1b[3melapsed_ms\x1b[0m=1000 presents=60 refreshes=61")
        counters = refresh(plain([line]), START, START + 2)
        self.assertIsNotNone(counters)
        self.assertEqual(counters["net_extra"], 1)
        self.assertNotIn("al2_updates", counters)
