"""Timing boundaries for the repeated-sync reader."""
import tempfile
import unittest
from pathlib import Path

from sync_profile import SYNC, partition, report


class SyncTests(unittest.TestCase):
    def test_partition(self):
        events = [(5, 0, "queue"), (7, 7, "lock"), (12, 10, "plan"),
                  (18, 14, "texture"), (20, 17, "execute")]
        self.assertEqual(partition(events, 5, 22), {
            "before_first": 5, "plan": 2, "between_stages": 2, "texture": 4,
            "execute": 2, "after_last": 2,
        })
        self.assertEqual(partition(events, 8, 9), {"no_stage": 1})
        self.assertEqual(partition(events, 16, 17), {"texture": 1})

    def test_only_next_sender_before_send(self):
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            (folder/"tp-log.txt").write_text("lap 1 start unix=1\nlap 1 end unix=1.100\n")
            (folder/"frames-1.csv").write_text("unix_us,interval_us\n1100000,100000\n")
            (folder/"gpu-1.tsv").write_text(f"""vint-gpu-v1
H\t999999\t0
N\t0\t\t{SYNC}
N\t1\tlighting\tcompute a
S\t0\t1\t990000\t1000000\t990000\t990000\t1\t0\t0
S\t0\t2\t1050000\t1000000\t1050000\t1050000\t4\t1\t7
C\t1\t1\t1040000\t10000
C\t4\t11\t1055000\t15000
L\t0\t2\t1070000\t1110000\t1:40000
L\t0\t1\t999000\t1020000\t0:21000
L\t0\t1\t1025000\t1030000\t0:5000
H\t1101000\t0
""")
            r = report(folder)
            self.assertEqual(r["unsent_ms"], {"all": 20, "sync": 20})
            self.assertEqual(r["sync_prefix_ms"], {"lighting": 10})
            self.assertEqual(r["sync_sender_ms"], {"before_first": 10, "texture": 10})
            self.assertEqual(r["sync_thread_ms"], {"changed": 20})
            self.assertEqual(r["prefix_neighbors_ms"], {"unknown -> texture": 10})
            self.assertEqual(r["prefix_p95_us"], 10000)
