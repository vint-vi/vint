"""Synthetic play-profile streaming observations. No game, GPU or storage workers."""
import json
from pathlib import Path
import tempfile
import unittest

import streaming_profile as sp


def row(**values):
    return dict(dict.fromkeys(sp.FIELDS, 0), clocked=1, **values)


class Streaming(unittest.TestCase):
    def test_gap_discards_fragment_and_long_frame_is_whole(self):
        rows = [(100000, 100000, row(io_bytes=100 * sp.MIB)),
                (800000, 500000, row(io_bytes=10 * sp.MIB, io_us=1200000)),
                (1550000, 750000, row(io_bytes=15 * sp.MIB, io_us=1300000)),
                (1650000, 100000, row())]
        w, = sp.windows(rows)
        self.assertEqual(w["start_s"], .3)
        self.assertEqual(w["frames"], 2)
        self.assertEqual(w["output_mib_s"], 20)
        self.assertEqual(w["worker_s_per_s"], 2)

    def test_missing_clock_and_dropped_draw(self):
        values = row(draw_drops=1)
        values["clocked"] = 0
        w, = sp.windows([(1000000, 1000000, values)])
        self.assertTrue(w["flagged"])
        self.assertIsNone(w["idle_ms"])

    def test_pairs_are_disjoint_and_constrained_by_both_counts_and_time(self):
        def w(t, draws=4000, dispatches=1000):
            return dict(start_s=t, draws=draws, dispatches=dispatches)
        light = [w(0, draws=4001), w(5)]
        heavy = [w(10), w(11, dispatches=1200), w(12, draws=4500), w(66)]
        self.assertEqual(list(sp.match(light, heavy)), [(light[1], heavy[0])])

    def test_memory_reserve_can_exceed_headroom_and_stale_readings_are_omitted(self):
        s = dict(token=200, vram_token=80, vram_budget=16 * 1024 * sp.MIB,
                 vram_used=15 * 1024 * sp.MIB, t_us=1000000)
        samples = [s, dict(s, vram_token=79), dict(s, t_us=0), dict(s, t_us=1000001)]
        self.assertEqual(sp.memory(samples, [dict(start_s=0, end_s=1)]),
                         dict(samples=1, minimum=-512, median=-512, below_256_mib=1))
        self.assertIsNone(sp.memory(samples, []))

    def test_completed_profile_and_loss_refusal(self):
        fields = ["flags", "present", "first", *sp.FIELDS]
        rows = [dict(type="profile", version=1, fields=fields)]
        for n in range(5):
            v = row(draws=4000, dispatches=1000, io_bytes=(1 if n < 3 else 64) * sp.MIB)
            rows.append(dict(type="frame", t_us=n * 500000, v=[0, n, 0, *v.values()]))
        with tempfile.TemporaryDirectory() as temp:
            p = Path(temp) / "synthetic.jsonl"
            for lost in (0, 1):
                end = dict(type="end", frames=5, swaps=0, marks=0, lost=lost, reason="stop", t_us=2000000)
                p.write_text("".join(json.dumps(r) + "\n" for r in [*rows, end]))
                if lost:
                    with self.assertRaises(ValueError):
                        sp.analyze(p)
                else:
                    result = sp.analyze(p, True)
                    self.assertEqual(result["matched_starts_s"], [(0, 1)])
                    self.assertEqual(result["matched"]["median_heavy_minus_light"]["output_mib_s"], 126)
