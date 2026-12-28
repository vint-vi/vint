import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import house_match
from house_walk import Pose, LIVING, FRONT, CENTER
from house_match import segments, matched, EDGES


def track():
    road = [(100+i, LIVING-i*(LIVING-FRONT)/8) for i in range(9)]
    road += [(108+i, FRONT+i*(LIVING-FRONT)/8) for i in range(1,9)]
    return [Pose(100 + (t-100)/1.15, i, CENTER, y, 7., 180 if t<=108 else 0)
            for i,(t,y) in enumerate(road)]


class MatchTests(unittest.TestCase):
    def test_startup_requires_a_warm_probe_and_final_blob_counts(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            self.assertEqual(len(house_match.startup(folder)["issues"]), 2)
            log = folder/"err.log"
            probe = 'mean_ms=0.4 samples=256 cold=false\n'
            counts = 'loaded_with_blob=20 made_without=0 no_entry=0 refused=0\n'
            log.write_text(probe + 'at="loading" ' + counts)
            self.assertTrue(house_match.startup(folder)["issues"])
            ok = probe + 'at="the end" ' + counts
            log.write_text(ok + "remaining_at_release=0\n")
            result = house_match.startup(folder)
            self.assertEqual(result["issues"], [])
            self.assertEqual(result["blobs"]["loaded"], 20)
            self.assertEqual(result["driver"]["ms"], .4)
            log.write_text(ok.replace("false", "true").replace("refused=0", "refused=1")
                           + "remaining_at_release=44\nDXGI_ERROR_DEVICE_RESET\n")
            self.assertEqual(len(house_match.startup(folder)["issues"]), 4)
            log.write_text(ok + "pipelines: hard cap reached\n")
            self.assertEqual(house_match.startup(folder)["issues"], ["incomplete pipeline hold"])

    def test_abba_recomputes_both_orders_and_rejects_drift(self):
        with tempfile.TemporaryDirectory() as base:
            folders = [Path(base)/str(i) for i in range(4)]
            for p in folders:
                p.mkdir()
                (p/"manifest.json").write_text(json.dumps(dict(game={}, history={"seed": "same"})))
            rates = [40., 41., 44., 42.]
            env = [dict(VINT_HOUSE_WALK="1", VINT_TEST=t) for t in "0110"]
            scores = [dict(fps=rate, presents=100+i, frame_ms=1000/rate, p95_ms=29+i,
                           p99_ms=32, low_1_fps=30, over_60hz_pct=99-i, over_33_pct=0, draws=8200, card_idle_ms=1,
                           vram_used_mb=[13800,11500,11600,13820][i], flagged_rows=0) for i, rate in enumerate(rates)]
            def measured(p):
                whole = scores[int(p.name)]
                section = {"frame_ms": whole["frame_ms"]}
                return dict(whole=whole, matched=dict(whole, sections=[section]*8))

            def settings(p):
                k = int(p.name)
                return "d"*64, env[k].copy(), True

            with (patch.object(house_match, "settings", settings),
                  patch.object(house_match, "score", lambda p: scores[int(p.name)]),
                  patch.object(house_match, "report", measured)):
                r = house_match.abba(folders)
                self.assertEqual(r["trial"]["over_60hz_pct"], 97.5)
                self.assertEqual(r["vram_saved_mb"], 2260)
                self.assertAlmostEqual(r["fps_gain_pct"], 100*(42.5/41-1))
                self.assertEqual(r["sections_faster"], 8)
                self.assertEqual(r["changed_variables"], ["VINT_TEST"])
                self.assertEqual(r["control"]["presents"], 203)
                self.assertEqual(r["trial"]["fps_spread"], 3.)
                self.assertFalse(r["build_changed"])
                with self.assertRaisesRegex(ValueError, "independent"):
                    house_match.abba(folders[:3]+folders[:1])
                env[3]["VINT_TEST"] = "1"
                with self.assertRaisesRegex(ValueError, "drifted"):
                    house_match.abba(folders)
                env[3]["VINT_TEST"] = "0"
                scores[2]["flagged_rows"] = 1
                with self.assertRaisesRegex(ValueError, "flagged"):
                    house_match.abba(folders)
                scores[2]["flagged_rows"] = 0
                (folders[2]/"walk-setup.json").write_text("{}")
                with self.assertRaisesRegex(ValueError, "approach"):
                    house_match.abba(folders)

    def test_two_directions_and_interpolation(self):
        # Subdivide to the tracker's 10 Hz cadence.
        ps = dense_track()
        cuts = segments(ps)
        self.assertEqual(len(cuts), 8)
        lo = 100 + (LIVING-EDGES[0]) / (LIVING-FRONT) * 8/1.15
        self.assertEqual(cuts[0][0], round(lo*1e6))
        self.assertLess(cuts[3][1], cuts[4][0])
        self.assertEqual(cuts[2][1], cuts[3][0])
        self.assertLess(cuts[7][1], round(ps[-1].unix_s*1e6))

    def test_recorder_gaps_rejected(self):
        ps = dense_track()
        with self.assertRaises(ValueError):
            segments(ps[:10]+ps[50:])

    def test_shared_endpoints_once_and_no_turn(self):
        ps = dense_track()
        a = segments(ps)[0][0]
        records = [(t, 25000) for t in range(a-50000, 114000000, 25000)]
        result = matched(ps, records)
        bins = result["sections"]
        self.assertEqual(result["presents"], sum(b["presents"] for b in bins))
        self.assertEqual(result["frame_ms"],25.)
        self.assertEqual(result["fps"],40.)
        self.assertEqual(len(bins),8)
        self.assertEqual(result["presents"],sum(any(lo<t<=hi for lo,hi in segments(ps)) for t,d in records))

    def test_missing_middle_data_fails_closed(self):
        ps = dense_track()
        with self.assertRaises(ValueError):
            matched(ps, [(t,25000) for t in range(100000000,114000000,25000) if not 103000000<t<104000000])


def dense_track():
    pts = track()
    dense = []
    for a,b in zip(pts,pts[1:]):
        for j in range(10):
            dense.append(Pose(a.unix_s+(b.unix_s-a.unix_s)*j/10,
                              len(dense),CENTER,a.y+(b.y-a.y)*j/10,7.,a.heading))
    dense.append(pts[-1]._replace(frame=len(dense)))
    return dense
