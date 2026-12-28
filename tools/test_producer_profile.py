"""Synthetic clocks and list generations for producer_profile.py."""
import tempfile
import unittest
from pathlib import Path

from producer_profile import clipped_waits, report, sidecar, SYNC
from producer_profile import concurrent_recordings, Producers
from task_profile import length, merged


class ProducerTests(unittest.TestCase):
    def test_overlap_during_closer_wait(self):
        data = Producers()
        data.waits[1] = [(10, 0, "wait", 1), (15, 12, "sleep", 2)]
        data.recordings[1] = [(14, 0)]
        data.recordings[2] = [(6, 1), (14, 8)]
        data.recordings[3] = [(9, 3)]
        self.assertEqual(concurrent_recordings(data, 0, 16, 1), {"0": 1, "1": 5, "2": 4})

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        (self.folder/"tp-log.txt").write_text("lap 1 start unix=1\nlap 1 end unix=1.100\n")
        (self.folder/"frames-1.csv").write_text("unix_us,interval_us\n1100000,100000\n")
        (self.folder/"gpu-1.tsv").write_text(f"""vint-gpu-v1
H\t990000\t0
N\t0\t\t{SYNC}
N\t1\t\tvideo object
S\t0\t1\t990000\t1000000\t990000\t990000\t4\t0\t0
S\t0\t2\t1050000\t1000000\t1050000\t1050000\t4\t1\t7
C\t4\t0\t1050000\t5000
L\t0\t1\t999000\t1020000\t0:21000
L\t0\t2\t1070000\t1110000\t1:40000
H\t1101000\t0
""")
        self.path = self.folder/"producer-1.tsv"
        self.text = """vint-producer-v1
989000\t0\tH\t0\t0\t0
990000\t4\tQ\t1\t0\t20000
990000\t4\tB\t1\t1\t0
1000000\t4\tX\t1\t0\t32000
1010000\t2\tR\t5\t0\t0
1030000\t2\tC\t5\t0\t0
1031000\t2\tW\t9\t500\t20000
1035000\t4\tW\t8\t500\t19000
1036000\t3\tF\t77\t41\t0
1042000\t4\tQ\t2\t1\t74000
1042000\t4\tM\t2\t5\t0
1050000\t4\tB\t2\t2\t0
1055000\t4\tX\t2\t0\t100000
1101000\t0\tH\t0\t0\t0
"""
        self.path.write_text(self.text)

    def test_joint_clock_and_late_close(self):
        info = report(self.folder)
        self.assertEqual(info["unsent_ms"], {"sync": 30})
        sync = info["sync"]
        self.assertEqual(sync["ms_per_frame"], 25)
        self.assertEqual(sync["readiness_ms"], {
            "before_last_close": 10, "after_entry": 3, "closed_before_entry": 12})
        self.assertEqual(sync["sender_wait_ms"], {"wait": 15, "outside": 10})
        self.assertEqual(sync["largest_wait_handles_ms"], [15])
        self.assertEqual(sync["last_closer_ms"], {"other": 22})
        self.assertEqual(sync["fence_coincidence_ms"], {"any_reach_inside": 25})
        self.assertEqual(sync["between_calls_cycles_per_us"]["p50"], 1)
        self.assertEqual(sync["inside_calls_cycles_per_us"]["p50"], 2)
        self.assertEqual(sync["last_list_ms"], {"before_reset": 0, "reset_to_close": 10, "closed": 12})
        self.assertEqual(sync["closer_wait_ms"], {"wait": 11, "outside": 11})
        self.assertEqual(sync["closer_open_ms"]["same_thread_open"], 10)

    def test_nested_open_list_windows(self):
        windows = merged([(2, 9), (4, 8), (1, 7), (11, 13)])
        self.assertEqual(windows, [(9, 1), (13, 11)])
        self.assertEqual(length(windows, 3, 12), 7)

    def test_reset_invalidates_old_close(self):
        self.path.write_text(self.text.replace("1035000\t4", "1032000\t2\tR\t5\t0\t0\n1035000\t4"))
        s = report(self.folder)["sync"]
        self.assertEqual(s["readiness_ms"], {"unmatched": 22, "after_entry": 3})
        self.assertEqual(s["close_to_entry_us"]["n"], 0)

    def test_detect_repeated_list(self):
        self.path.write_text(self.text.replace("1042000\t4\tQ\t2\t1", "1042000\t4\tQ\t2\t2")
                             .replace("1050000\t4\tB", "1042000\t4\tM\t2\t5\t1\n1050000\t4\tB"))
        self.assertEqual(report(self.folder)["sync"]["matched_counts"]["contains_repeat"], 1)

    def test_group_closes_partition_by_distinct_threads_and_ignore_unrelated_lists(self):
        group = """1011000\t11\tR\t6\t1000\t1
1012000\t12\tR\t7\t2000\t2
1013000\t12\tR\t8\t2500\t2
1014000\t13\tR\t9\t2800\t3
1025000\t11\tC\t6\t8000\t1
1026000\t12\tC\t8\t9500\t2
1027000\t12\tC\t7\t62000\t4
1029000\t13\tC\t9\t65000\t3
"""
        rows = "".join(f"1042000\t4\tM\t2\t{k}\t{i}\n" for i, k in enumerate([6, 7, 8], 1))
        self.path.write_text(self.text.replace("1030000\t2", group + "1030000\t2")
                             .replace("1042000\t4\tQ\t2\t1", "1042000\t4\tQ\t2\t4")
                             .replace("1050000\t4\tB", rows + "1050000\t4\tB"))
        info = report(self.folder)["sync"]
        self.assertEqual(info.get("paired_close_ms"), {
            "before_penultimate_peer": 5, "last_peer": 2, "last_closer": 3, "closed": 12})
        self.assertEqual(info["last_peer_ids_ms"], {"12": 2})
        self.assertEqual(info["last_peer_cycles_per_us"]["p50"], 4)
        self.assertEqual(info["last_peer_counts"]["changed_processor"], 1)
        self.assertEqual(info.get("last_peer_activity_ms"), {"open": 2})
        self.assertEqual(info.get("last_peer_state_share", {}).get("n"), 0)
        detail = self.path.read_text().replace("1012000\t12\tR", "1012000\t12\tD\t7\t10000\t2500\n1012000\t12\tR")
        detail = detail.replace("1027000\t12\tC", "1027000\t12\tD\t7\t20000\t9000\n1027000\t12\tC")
        self.path.write_text(detail)
        measured = report(self.folder)["sync"]["last_peer_state_share"]
        self.assertEqual(measured["n"], 1)
        self.assertEqual(measured["p50"], 0.65)
        # The late worker also has a nested member. Keep both when
        # comparing total work and preserve the actual order in Q.
        full = sidecar(self.path, 1000000, 1100000, members=True)
        self.assertEqual([m[:4] for m in full.calls[2].windows],
                         [(2, 0, 1010000, 1030000), (11, 1, 1011000, 1025000),
                          (12, 2, 1012000, 1027000), (12, 3, 1013000, 1026000)])
        self.assertIsNone(sidecar(self.path, 1000000, 1100000).calls[2].windows)

    def test_recording_detail_must_belong_to_corresponding_list(self):
        for detail in ("1010000\t2\tD\t4\t32000\t10", "1009999\t2\tD\t5\t35000\t10"):
            self.path.write_text(self.text.replace("1010000\t2\tR", detail + "\n1010000\t2\tR"))
            with self.assertRaisesRegex(ValueError, "recording detail"):
                report(self.folder)

    def detail_text(self):
        fields = [(1010000, 62), (110, 50), (10, 3200),
                  (500, 1700), (8, 2000), (1200, 800)]
        rows = "".join(f"1030000\t2\tD{i}\t5\t{x}\t{y}\n" for i, (x, y) in enumerate(fields))
        return (self.text.replace("1010000\t2\tR", "1010000\t2\tD\t5\t300\t100\n1010000\t2\tR")
                .replace("1030000\t2\tC", rows + "1030000\t2\tD\t5\t10300\t6500\n1030000\t2\tC"))

    def test_detail_ticks_and_scope_follow_the_matching_close_only(self):
        self.path.write_text(self.detail_text())
        data = sidecar(self.path, 1000000, 1100000)
        self.assertEqual(len(data.breakdowns), 1)
        row = data.breakdowns[2, 1010000, 1030000]
        self.assertEqual(row["phase"], 62)
        self.assertEqual(row["calls"], 110)
        self.assertEqual(row["binds"], 10)
        self.assertEqual(row["stages"], 8)
        self.assertEqual(row["callback_us"], 12800)
        self.assertEqual(row["bind_us"], 6400)
        self.assertEqual(row["lock_us"], 100)
        self.assertEqual(row["roots_us"], 3400)
        self.assertEqual(row["tables_us"], 4000)
        self.assertEqual(row["build_us"], 2400)
        self.assertEqual(row["work_us"], 1600)

    def test_pre_reset_cycles_use_adjacent_list_events_on_the_same_thread(self):
        def read(before):
            text = self.detail_text().replace("1010000\t2\tD", before + "1010000\t2\tD")
            text = text.replace("R\t5\t0\t0", "R\t5\t17000\t4").replace("C\t5\t0\t0", "C\t5\t26000\t4")
            self.path.write_text(text)
            return sidecar(self.path, 1000000, 1100000, members=True).pre_reset

        prior = "1005000\t2\tC\t6\t2000\t1\n"
        # Unsubmitted close on a different processor. A later event from
        # another thread must not replace it or interfere with its pairing.
        self.assertEqual(read(prior + "1009000\t3\tC\t9\t8000\t3\n"),
                         {(2, 1010000, 1030000): (5000, 15000)})
        for before in ("", "1009000\t3\tC\t9\t8000\t3\n",
                       prior + "1006000\t2\tR\t7\t3000\t1\n",
                       prior.replace("1005000", "999999"),
                       prior.replace("1005000", "1010000"),
                       prior.replace("2000", "0"), prior.replace("2000", "19000")):
            with self.subTest(before=before):
                self.assertEqual(read(before), {})

    def test_missing_reordered_or_mispaired_counter_rows_are_rejected(self):
        for a, b in [("D0\t5\t1010000", "D0\t5\t1010001"), ("D1\t5", "D2\t5"),
                     ("D2\t5", "D2\t6"), ("D3\t5", "D3\t4"),
                     ("1030000\t2\tD4", "1030001\t2\tD4"),
                     ("\t62\n", "\t258\n"), ("1030000\t2\tD5\t5\t1200\t800\n", "")]:
            with self.subTest(change=a):
                self.path.write_text(self.detail_text().replace(a, b))
                with self.assertRaisesRegex(ValueError, "breakdown"):
                    sidecar(self.path, 1000000, 1100000)

    def test_late_peer_reset_splits_its_tail_without_double_counting_waits(self):
        group = """1011000\t11\tR\t6\t0\t0
1021000\t11\tC\t6\t0\t0
1023000\t12\tR\t7\t0\t0
1026000\t12\tW\t8\t500\t4000
1027000\t12\tC\t7\t0\t0
"""
        rows = "".join(f"1042000\t4\tM\t2\t{k}\t{i}\n" for i, k in enumerate([6, 7], 1))
        self.path.write_text(self.text.replace("1030000\t2", group + "1030000\t2")
                             .replace("1042000\t4\tQ\t2\t1", "1042000\t4\tQ\t2\t3")
                             .replace("1050000\t4\tB", rows + "1050000\t4\tB"))
        info = report(self.folder)["sync"]
        self.assertEqual(info["paired_close_ms"]["last_peer"], 6)
        self.assertEqual(info.get("last_peer_activity_ms"), {
            "before_reset": 1, "before_reset_wait": 1, "open_wait": 3, "open": 1})
        self.assertEqual(info["last_peer_cycles_per_us"]["n"], 0)

    def test_single_closer_has_no_peer_data(self):
        info = report(self.folder)["sync"]
        self.assertEqual(info.get("paired_close_ms"), {"no_peer": 22})
        self.assertEqual(info["last_peer_cycles_per_us"]["n"], 0)

    def test_trace_integrity(self):
        for text in [self.text.replace("1101000\t0\tH\t0", "1101000\t0\tH\t1"),
                     self.text.split("1101000")[0], self.text.replace("2\t5\t0\n1050000", "2\t5\t1\n1050000")]:
            self.path.write_text(text)
            with self.assertRaises(ValueError):
                sidecar(self.path, 1000000, 1100000)
        self.path.write_text(self.text.replace("1050000\t4\tB", "1050000\t8\tB"))
        with self.assertRaisesRegex(ValueError, "sender mismatch"):
            report(self.folder)

    def test_overlap_clipped_once(self):
        times, ids = clipped_waits([(8, 0, "sleep", 0), (10, 7, "wait", 3)], 3, 9)
        self.assertEqual(times, {"sleep": 5, "wait": 1, "outside": 0})
        self.assertEqual(ids, {3: 1})


if __name__ == "__main__":
    unittest.main()
