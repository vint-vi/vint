"""Synthetic timing data only. No title, renderer or driver required."""
import json
from pathlib import Path
import tempfile
import unittest

import play_profile as pp

FIELDS = ["present", "flags", "first", "prepare_us", "wait_us", "pipeline_us", "clocked", "idle_us", "draw_drops"]


def frame(n, time, flags=0, first=0, prepare=4000, wait=300, pipeline=0):
    return dict(type="frame", t_us=time, v=[n, flags, first, prepare, wait, pipeline, 0, 0, 0])


def swap(n, time, gen=False, result=0):
    return dict(type="swap", t_us=time, seq=n, generated=gen, flags=0, call_us=123, result=result)


class Reports(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.path = Path(d.name) / "play-test.jsonl"

    def write(self, rows, footer=True, partial=False):
        data = [dict(type="profile", version=1, fields=FIELDS, release="test"), *rows]
        if footer:
            data.append(dict(type="end", t_us=rows[-1]["t_us"], reason="stop", lost=0,
                             **{k+"s": sum(r["type"] == k for r in rows) for k in ("frame", "swap", "mark")}))
        with self.path.open("wb") as f:
            for row in data:
                f.write((json.dumps(row) + "\n").encode())
            if partial:
                f.write(b'{"type":"fra')
        return self.path

    def test_low_uses_mean_of_longest_intervals_and_title_has_its_own_clock(self):
        rows = [frame(0, 0, first=1), swap(0, 0)]
        t = 0
        for n in range(1, 201):
            dt = 20_000 if n <= 198 else (60_000 if n == 199 else 140_000)
            rows.extend([swap(n*2-1, t+dt//2, True), swap(n*2, t+dt),
                         frame(n, t+dt, wait=dt-10_000 if n > 198 else 300)])
            t += dt
        r = pp.analyze(self.write(rows))
        a, b = r["title"], r["swap"]
        self.assertEqual((a["count"], b["count"]), (200, 400))
        self.assertAlmostEqual(a["fps"], 200e6/t, places=3)
        self.assertAlmostEqual(a["low_1"], 10)
        self.assertEqual(a["p99_ms"], 20)
        self.assertEqual(a["stutters"], 2)
        self.assertIsNone(a["low_01"])
        self.assertAlmostEqual(b["fps"], 2*a["fps"], places=2)
        self.assertEqual(r["worst"][0]["frame"]["present"], 200)
        self.assertEqual(r["costs"]["wait_us"]["tail_ms"], 90)
        self.assertNotIn("idle_us", r["costs"])
        self.assertIn("1% low", pp.render(r))

    def test_abrupt_exit_keeps_stall_and_marker_without_fabricating_a_frame(self):
        rows = [frame(1, 100), frame(2, 20100), dict(type="mark", id=1, t_us=20111)]
        for dt in (600000, 1100000, 1600000):
            rows.append(dict(type="stall", gap_us=dt, t_us=20100+dt, flags=0, lost=1,
                             submitted=51, finished=49, waits=[["CardWait", dt//1000]]))
        r = pp.analyze(self.write(rows, False, True))
        self.assertEqual(r["status"], "incomplete")
        self.assertEqual(r["lost"], 1)
        self.assertEqual(r["title"]["count"], 1)
        self.assertEqual(r["stalls"][0]["gap_ms"], 1600)
        self.assertEqual(r["stalls"][0]["wait_ms"]["CardWait"], 1600)
        self.assertEqual(r["marks"][0]["id"], 1)
        self.assertIn("incomplete", pp.render(r))
        self.assertTrue(r["partial_line"])

    def test_menu_focus_changes_resets_and_missing_events_are_not_hitches(self):
        rows = [frame(12, 0), frame(13, 18000), frame(14, 300000, 1), frame(15, 400000),
                frame(16, 450000, 2), frame(17, 500000), frame(18, 530000),
                frame(21, 999999), frame(22, 1000500, first=1), frame(23, 1020500)]
        path = self.write(rows)
        r = pp.analyze(path)
        self.assertEqual(r["title"]["count"], 3)
        self.assertEqual(r["title"]["max_ms"], 30)
        self.assertEqual(pp.analyze(path, include_background=True)["title"]["count"], 5)
        self.assertEqual(pp.analyze(path, include_menu=True)["title"]["count"], 5)
        self.assertEqual(pp.analyze(path, start_s=0.5, end_s=0.9)["title"]["count"], 1)
        self.assertIsNone(pp.analyze(path, start_s=2)["title"]["fps"])

    def test_missing_present_and_failed_swaps_do_not_cross_a_gap(self):
        rows = [swap(1, 1), swap(2, 601, result=-1), swap(3, 1000), swap(5, 500000),
                swap(6, 520000), dict(type="gpu_watchdog", t_us=531111)]
        r = pp.analyze(self.write(rows))
        self.assertEqual(r["swap"]["count"], 1)
        self.assertEqual(r["swap"]["max_ms"], 20)
        self.assertEqual(r["swap_errors"], 1)
        self.assertEqual(r["gpu_warnings"], [531111])

    def test_marker_keeps_preceding_hitch_and_pipeline_evidence(self):
        rows = [frame(1, 0), frame(2, 20000),
                dict(type="pipeline", t_us=90000, kind="mesh", key="1234", wait_us=56000),
                frame(3, 100000, pipeline=56000), frame(4, 124000),
                dict(type="mark", t_us=130000, id=1), frame(5, 148000)]
        r = pp.analyze(self.write(rows), mark=1, radius_s=0.115)
        self.assertEqual(r["title"]["count"], 3)
        self.assertEqual(r["marks"][0]["worst_ms"], 80)
        self.assertEqual(r["pipelines"][0]["key"], "1234")
        with self.assertRaises(ValueError):
            pp.analyze(self.path, mark=3)

    def test_no_presents_and_torn_file(self):
        path = self.write([], False)
        r = pp.analyze(path)
        self.assertIsNone(r["title"]["fps"])
        self.assertIn("incomplete", pp.render(r))
        self.assertEqual(len(r["sha256"]), 64)
        with path.open("ab") as f:
            f.write(b'bad data\n')
        with self.assertRaisesRegex(ValueError, "line 2"):
            pp.analyze(path)

    def test_schema_and_throughput_integrity(self):
        self.path.write_text('{"type":"profile","version":2}\n')
        with self.assertRaisesRegex(ValueError, "version"):
            pp.analyze(self.path)
        self.write([frame(4, 10000)])
        self.path.write_text(self.path.read_text().replace('"frames": 1', '"frames": 10'))
        with self.assertRaisesRegex(ValueError, "count"):
            pp.analyze(self.path)

    def test_long_stutters_and_setting_changes_are_preserved(self):
        r = pp.analyze(self.write([frame(1, 0), dict(type="sample", t_us=1, lost=0, fg="FSR",
            multiplier=2, vram_used=95<<20, vram_budget=100<<20, token=1, vram_token=1),
            frame(2, 20_000), frame(3, 2_020_000), dict(type="sample", t_us=2_021_000, lost=0, fg="off", multiplier=1),
            frame(4, 2_040_000)]))
        self.assertEqual(r["title"]["max_ms"], 2000)
        self.assertEqual(r["title"]["over_500ms"], 1)
        self.assertEqual(len(r["settings"]), 2)
        self.assertAlmostEqual(r["system"]["min_headroom_mib"], 5)
        self.assertIn("FSR", pp.render(r))


if __name__ == "__main__":
    unittest.main()
