"""Synthetic GPU list timing and D3D12 counter joins."""
import json
import tempfile
import unittest
from pathlib import Path

from draw_work import Samples, match_profiles, read_names, report


HEADER = """vint-gpu-v1
H\t999999\t0
N\t1\tphase 1: lighting\tdraws: mesh skip
N\t2\tphase 7\tdraws: vertex first
N\t3\tphase 8\tdraws: mesh second
N\t4\tphase 7\ttitle: barriers
N\t5\tphase 7\tdraws: mesh second
N\t6\tphase 8\tcompute shadow
N\t7\tphase 1\tcompute skip
S\t0\t8\t990000\t1000000\t990000\t990000\t1\t0\t0
Z\tJ\t1\t2\t3\t4
"""
FOOTER = "H\t1101000\t0\n"


def landed(start, end, marks, sid=8, queue=0):
    return f"L\t{queue}\t{sid}\t{start}\t{end}\t" + "\t".join(marks) + "\n"


def sample(start, index, values=(100, 2, 3, 4, 5, 6, 7, 0), sid=8):
    return f"Z\tG\t{sid}\t{start}\t{index}\t" + "\t".join(map(str, values)) + "\n"


class DrawWorkTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        (self.folder / "tp-log.txt").write_text("lap 1 start unix=1\nlap 1 end unix=1.100\n")
        (self.folder / "frames-1.csv").write_text("unix_us,interval_us\n1050000,50000\n1100000,50000\n")

    def run_trace(self, body, header=HEADER, footer=FOOTER):
        (self.folder / "gpu-1.tsv").write_text(header + body + footer)
        return report(self.folder)

    def test_selective_extension_retention(self):
        stats = Samples()
        stats.setdefault("J", []).append((1, 2, 3, 4))
        self.assertFalse(stats.lists)
        with self.assertRaisesRegex(ValueError, "lighting counters"):
            stats.setdefault("L", [])

    def test_mesh_recurrence_uses_complete_gpu_intervals_and_exact_producer(self):
        shader = "a" * 16
        header = HEADER.replace("mesh second", "mesh " + shader)
        header += ("N\t8\t\tlayer: the present's copy\n"
                   f"N\t9\tphase 8\tdraws: mesh {shader} + pixel {'b' * 16}\n"
                   f"N\t10\tphase 7\tdraws: mesh {'c' * 16}\n")
        # Ignore both partial intervals. A different pixel shader still
        # shares the producer. A different producer starts its own history.
        a = landed(1000000, 1040000, ["5:5000", "8:5000", "3:10000", "9:20000"])
        b = landed(1040000, 1100000, ["5:10000", "5:5000", "3:8000", "10:7000",
                                      "8:5000", "5:10000", "8:5000", "3:10000"])
        result = self.run_trace(b + sample(1040000, 0) + a + sample(1000000, 2), header)
        r = result["mesh_recurrence"]
        self.assertEqual(r["intervals"], 2)
        self.assertEqual(r["ms_per_interval"], dict(first=13.5, same_phase=10, other_phase=11.5))
        self.assertEqual(r["phase_pairs"], [
            dict(source="phase 8", destination="phase 7", ms_per_interval=7.5),
            dict(source="phase 7", destination="phase 8", ms_per_interval=4)])
        self.assertIsNone(self.run_trace(a + landed(1040000, 1100000, ["3:60000"])
                                         + sample(1000000, 2), header)["mesh_recurrence"])

    def test_match_verifies_manifests_and_allows_private_data_directories(self):
        ref = self.folder / "ordinary"
        ref.mkdir()
        self.assertFalse(match_profiles(self.folder, ref))
        for folder, flag in ((ref, "0"), (self.folder, "1")):
            env = dict(VINT_DRAW_WORK=flag, VINT_DATA_DIR=str(folder / "data"), VINT_ALIAS_SHARE="1")
            data = dict(mode="profile", env=env, sha256="same", args=[], game={}, history={}, seed_sha256="a"*64)
            (folder / "manifest.json").write_text(json.dumps(data))
            (folder / "verified").touch()
        self.assertTrue(match_profiles(self.folder, ref))
        for changed in (dict(sha256="different"), dict(seed_sha256="b"*64), dict(game={"preset": "other"}),
                        dict(env=dict(env, VINT_ALIAS_SHARE="0")), dict(env=dict(env, VINT_DRAW_WORK="0"))):
            (self.folder / "manifest.json").write_text(json.dumps(data | changed))
            with self.assertRaises(ValueError):
                match_profiles(self.folder, ref)
        (self.folder / "manifest.json").write_text(json.dumps(data))
        (ref / "manifest.json").unlink()
        with self.assertRaisesRegex(ValueError, "missing profile manifest"):
            match_profiles(self.folder, ref)

    def test_shader_family_groups_variants_without_adding_pixel_time_to_total(self):
        a, b, c = "a" * 16, "b" * 16, "c" * 16
        path = self.folder / "names.tsv"
        path.write_text(f"{a}\tMS_Test_1234abcd_Wrapped\n{b}\tMS_Test_abcdef12_Wrapped\n")
        header = HEADER.replace("mesh second", f"mesh {a} + pixel {c}", 1).replace("mesh second", f"mesh {b}")
        body = (landed(1000000, 1040000, ["3:40000"]) + sample(1000000, 0)
                + landed(1040000, 1100000, ["5:60000"]) + sample(1040000, 0))
        self.run_trace(body, header)
        result = report(self.folder, names=read_names(path))
        mesh, pixel = result["families"]
        self.assertEqual((mesh["family"], mesh["ids"]), ("MS_Test", [a, b]))
        self.assertEqual(mesh["ms_per_present"], result["total"]["ms_per_present"])
        self.assertEqual(mesh["sampled"]["ms_invocations"], 8)
        self.assertEqual(mesh["mean_per_sample"]["ms_invocations"], 4)
        self.assertEqual(result["pipelines"][0]["stages"], ["mesh MS_Test"])
        self.assertEqual(result["pipelines"][1]["stages"], ["mesh MS_Test", f"pixel {c}"])
        self.assertEqual(sum(r["ms_per_present"] for r in result["pipelines"]), result["total"]["ms_per_present"])
        self.assertEqual((pixel["stage"], pixel["family"], pixel["ms_per_present"]), ("pixel", c, 20))
        path.write_text(f"{a}\tX\n{a}\tY\n")
        with self.assertRaises(ValueError):
            read_names(path)

    def test_join_by_submission_list_and_mark_rank_by_observed_time(self):
        a = landed(1000000, 1060000, ["1:5000", "4:5000", "3:10000", "2:40000"])
        b = landed(1060000, 1100000, ["5:20000", "4:5000", "2:15000"])
        # Two lists in the same send, out of order. Only draw marks can
        # own samples. Time and sample ranking need not agree.
        result = self.run_trace(b + a + sample(1000000, 2) + sample(1060000, 0, (0,)*8))
        t = result["total"]
        self.assertEqual(t["marks"], 4)
        self.assertEqual(t["samples"], 2)
        self.assertEqual(t["sampled_lists"], 2)
        self.assertEqual(t["zero_counter_samples"], 1)
        self.assertEqual(t["ms_per_present"], 42.5)
        self.assertEqual(t["estimated_per_present"], dict(
            ps_invocations=800, vs_invocations=16, ia_primitives=24, ms_invocations=32,
            ms_primitives=40, clipper_invocations=48, clipper_primitives=56, cs_invocations=0))
        self.assertEqual([row["ms_per_present"] for row in result["phases"]], [37.5, 5])
        first, second, third = result["programs"]
        self.assertEqual(first["ms_per_present"], 27.5)
        self.assertIsNone(first["estimated_per_present"])
        self.assertEqual(second["sampled"]["ps_invocations"], 0)
        self.assertEqual(third["sampled"]["ps_invocations"], 100)
        self.assertEqual(third["sampled_ps_share_pct"], 100)
        self.assertAlmostEqual(sum(r["work_time_pct"] for r in result["programs"]), 100, places=3)

    def test_reference_ranks_costs_without_scaling_timestamps_or_losing_variants(self):
        body = (landed(1000000, 1020000, ["3:10000", "6:10000"])
                + landed(1020000, 1100000, ["5:80000"]))
        header = HEADER.replace("phase 7\tdraws: mesh second", "phase 7\tdraws: mesh second + pixel x")
        self.run_trace(body + sample(1000000, 0) + sample(1020000, 0, (0, 0, 0, 12, 0, 0, 0, 0)), header)
        with self.assertRaisesRegex(ValueError, "reference includes"):
            report(self.folder, self.folder)
        ref = self.folder / "ordinary"
        ref.mkdir()
        for path in self.folder.glob("*.*"):
            if path.is_file():
                (ref / path.name).write_bytes(path.read_bytes())
        (ref / "gpu-1.tsv").write_text(header + landed(1000000, 1100000, ["2:10000", "6:80000", "5:10000"])
                                        + FOOTER)
        result = report(self.folder, ref)
        compute, mesh = result["producers"]
        self.assertEqual(compute["producer"], "compute shadow")
        self.assertEqual(compute["ms_per_present"], 5)
        self.assertEqual(compute["reference_ms_per_present"], 40)
        self.assertEqual(mesh["marks_per_present"], 1)
        self.assertEqual(mesh["reference_marks_per_present"], .5)
        self.assertEqual(mesh["geometry_without_ps_samples"], 1)
        self.assertEqual(mesh["ms_invocations_without_ps_pct"], 75)
        self.assertEqual(mesh["ms_invocations_without_ps_or_clip_output_pct"], 75)
        self.assertEqual(result["programs_only_in_reference_ms"], 5)
        self.assertEqual(result["programs_only_in_probe_ms"], 5)
        self.assertIsNone(result["programs"][-1]["reference_ms_per_present"])

    def test_no_ps_can_still_have_clipper_output(self):
        result = self.run_trace(landed(1000000, 1100000, ["3:100000"])
                                + sample(1000000, 0, (0, 0, 0, 128, 15, 15, 4, 0)))
        self.assertEqual(result["total"]["ms_invocations_without_ps_pct"], 100)
        self.assertEqual(result["total"]["ms_invocations_without_ps_or_clip_output_pct"], 0)
        self.assertEqual(result["total"]["zero_counter_samples"], 0)

    def test_rotating_offsets_sample_draws_and_compute_in_one_stream(self):
        # Each eligible mark sampled exactly once across 16 identical lists.
        body = ""
        for offset in range(16):
            start = 1000000 + offset * 6250
            marks = ["6:300", "2:300"] * 8 + ["7:1150", "6:300"]
            body += landed(start, start + 6250, marks)
            for i in range(offset, 17, 16):
                if i % 2:
                    body += sample(start, i)
                else:
                    body += sample(start, i if i < 16 else 17, (0,)*7 + (50,))
        result = self.run_trace(body)
        self.assertEqual(result["total"]["samples"], 17)
        self.assertEqual(result["total"]["marks"], 16 * 17)
        self.assertEqual(result["total"]["sampled_time_pct"], 6.25)
        compute, draw = result["kinds"]
        self.assertEqual(compute["kind"], "compute")
        self.assertEqual(compute["sampled_lists"], 8)
        self.assertEqual(compute["sampled_cs_share_pct"], 100)
        self.assertEqual(compute["estimated_per_present"]["cs_invocations"], 3600)
        self.assertEqual(draw["kind"], "draw")
        self.assertEqual(draw["estimated_per_present"]["ps_invocations"], 6400)

    def test_every_sixteenth_draw_excludes_other_marks(self):
        body = landed(1000000, 1100000, ["4:5000", "3:5000"] * 2 + ["2:5000"] * 16)
        result = self.run_trace(body + sample(1000000, 3) + sample(1000000, 19))
        self.assertEqual(result["total"]["sampled_lists"], 1)
        self.assertEqual(result["total"]["largest_ps_sample_pct"], 50)
        for extra in ["", sample(1000000, 3), sample(1000000, 19),
                      sample(1000000, 3) + sample(1000000, 18)]:
            with self.assertRaises(ValueError):
                self.run_trace(body + extra)

    def test_partial_draw_uses_clipped_time_without_fractional_counters(self):
        body = (landed(990000, 1030000, ["2:40000"]) + sample(990000, 0)
                + landed(1030000, 1110000, ["3:30000", "5:50000"]) + sample(1030000, 0))
        result = self.run_trace(body)["total"]
        self.assertEqual(result["ms_per_present"], 50)
        self.assertEqual(result["complete_marks"], 1)
        self.assertEqual(result["samples"], 1)
        self.assertEqual(result["sampled"]["ps_invocations"], 100)
        self.assertEqual(result["sampled_time_pct"], 30)

    def test_missing_long_list_and_other_queue_rejected(self):
        body = landed(1000000, 1080000, ["2:5000"] * 16)
        tail = landed(1080000, 1100000, ["3:20000"]) + sample(1080000, 0)
        with self.assertRaisesRegex(ValueError, "missing samples"):
            self.run_trace(body + tail)
        other = landed(1081000, 1100000, ["6:19000"], queue=1) + sample(1081000, 0)
        with self.assertRaisesRegex(ValueError, "orphan"):
            self.run_trace(body + sample(1000000, 15) + tail + other)

    def test_invalid_sample_or_timeline_rejected(self):
        body = landed(1000000, 1100000, ["4:30000", "1:10000", "3:60000"])
        good = sample(1000000, 2)
        for extra in [sample(1000000, 0), sample(1000000, 1), sample(1000000, 3), good + good,
                      sample(1000000, 2, sid=9), sample(1000000, 2, (-1,)*8), good + body,
                      sample(1000000, 2, (0,)*7), sample(1000000, 2, (0,)*7 + (1 << 64,)),
                      good + sample(1000001, 2), good + "H\t1040000\t1\n"]:
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                self.run_trace(body + extra)
        with self.assertRaisesRegex(ValueError, "submission"):
            self.run_trace(body + good, header=HEADER.replace("S\t0\t8", "S\t0\t4"))
        with self.assertRaisesRegex(ValueError, "post-roll"):
            self.run_trace(body + good, footer="")
        with self.assertRaisesRegex(ValueError, "timeline"):
            self.run_trace(body.replace("3:60000", "3:60001") + good)


if __name__ == "__main__":
    unittest.main()
