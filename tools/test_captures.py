"""Shared capture readers on synthetic files, including the runner's coloured logs."""
import io
from contextlib import redirect_stdout
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import captures
import copy_profile
import kb
import perf_reports
from fg_report import input_timing
from house_match import startup


def field(name, value):
    """One key=value field as tracing-subscriber writes it with colours on."""
    return f"\x1b[3m{name}\x1b[0m\x1b[2m=\x1b[0m{value}"


class CaptureTests(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.folder = Path(d.name).resolve()

    def test_coloured_startup_log_is_not_a_missing_probe(self):
        stamp = "\x1b[2m1970-01-01T00:00:01Z\x1b[0m \x1b[32m INFO\x1b[0m "
        lines = [stamp + "judged " + " ".join((field("mean_ms", "0.4"), field("samples", 256), field("cold", "false"))),
                 stamp + " ".join((field("at", '"the end"'), field("loaded_with_blob", 7),
                                   field("made_without", 0), field("damaged", 0), field("refused", 0)))]
        (self.folder/"err.log").write_text("\n".join(lines) + "\n", encoding="utf-8")
        result = startup(self.folder)
        self.assertEqual(result["issues"], [])
        self.assertEqual(result["driver"], dict(ms=.4, samples=256, cold=False))
        pad = captures.plain([stamp + "GameInput pad sample " + field("age_us", 1500)])
        self.assertEqual(input_timing(pad, 0, 2_000_000)["pad_age"]["median_ms"], 1.5)

    def test_left_out_pipelines_come_from_the_house_run_log(self):
        key = "0"*31 + "1"
        (self.folder/"err.log").write_text("pipeline: left out " + field("pipeline", key) + "\n")
        miss = {"E": [(150, 1, 5, 5, 0, 1)]}

        def read(path, lo, hi, records):
            records.update(miss)
            return {}, {}, {}, {}, {}, {}, {}
        with (patch.object(copy_profile, "profile_window", return_value=(None, 100, 200, [1])),
              patch.object(copy_profile, "read", side_effect=read)):
            self.assertEqual(copy_profile.report(self.folder)["render"]["also_logged_left_out"], 1)

    def test_lap_window(self):
        log = self.folder/"tp-log.txt"
        one = "lap 1 start unix=1.0\nlap 1 end unix=2.5\n"
        log.write_text(one)
        self.assertEqual(captures.lap_window(self.folder, single=True), (1_000_000, 2_500_000))
        log.write_text(one + "lap 2 start unix=3\nlap 2 end unix=4\n")
        self.assertEqual(captures.lap_window(self.folder), (1_000_000, 4_000_000))
        with self.assertRaises(ValueError):
            captures.lap_window(self.folder, single=True)
        for bad in ("", one + "lap 2 start unix=3\n", one + "DEATH/RESPAWN 1 seen\n"):
            log.write_text(bad)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                captures.lap_window(self.folder)

    def test_stream_events_stop_at_a_partial_write_and_reject_loss(self):
        path = self.folder/"stream-1.csv"
        head = captures.STREAM_HEADER + b"\n"
        path.write_bytes(head + b"9,4,1,io,2,3,0\n12,1,1,i")
        self.assertEqual(list(captures.stream_events(path)), [(9, 4, b"io", b"2", b"3")])
        for bad in (b"", b"end_us\n", head + b"9,4,1,io,2,3,1\n"):
            path.write_bytes(bad)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                list(captures.stream_events(path))

    def test_nearest_rank(self):
        values = list(range(1, 21))
        self.assertEqual([captures.nearest_rank(values, p) for p in (.5, .95, .99, 1)], [10, 19, 20, 20])
        self.assertEqual(captures.nearest_rank([7], .95), 7)

    def test_text_report_streams_and_hashes_the_whole_log(self):
        log = self.folder/"run.log"
        log.write_bytes(b"".join((
            b"T vint_gpu::host: times between presents over 9 frames: shortest 1 ms, median 2, "
            b"95th percentile 3, 99th 4, longest 5\n",
            b"T vint_gpu::host: 60 fps, 16 ms/frame (1 ms preparing: copies 1 ms 1 MB; 0 ms on the GPU; "
            b"0 ms copying back 0 MB), 5000 draws/frame; dropped per frame: 0 without a host pipeline (0 being made)\n",
            b"T vint_gpu::host: cpu profile ms/frame: sub lock 1 blocked/sweep 1 ask 1 tex 9 small 1 card 1 exec 1 "
            b"land 1 present 1 frame_wait 1\n",
            b"T vint_gpu::host: cpu profile2 ms/frame: tex(mips 1 take 2 drain 3 slots 1)\n",
            b"T vint_gpu::host: cpu profile3 /frame: copy(calls 1/one 1 MB 1 runs 1) mips(ops 1 new 1 bar 1 "
            b"find 1ms rec 1ms exec 1ms post 1ms)\n", b"tail without newline")))
        out = io.StringIO()
        with patch.object(sys, "argv", ["perf_reports.py", str(log)]), redirect_stdout(out):
            perf_reports.main()
        result = json.loads(out.getvalue())
        self.assertEqual((result["complete"], result["incomplete"]), (1, 0))
        self.assertEqual(result["sha256"], captures.digest(log))
        self.assertEqual(result["selected"]["median_of_report_values"]["tex_residual"], 2)

    def test_index_names_an_article_that_links_past_a_shortened_file(self):
        docs = self.folder/"docs/engineering"
        docs.mkdir(parents=True)
        (self.folder/"short.py").write_text("one\ntwo\n")
        page = docs/"page.md"
        for line, fails in ((2, False), (3, True)):
            page.write_text('---\nid: "page"\ntitle: "Page"\nkind: "source"\nrevision: "' + "a"*40 +
                            '"\ntags: ["x"]\nsymbols: ["y"]\n---\n\n# Page\n\n'
                            f"[x](../../short.py#L{line})\n", encoding="utf-8")
            with patch.object(kb, "ROOT", self.folder), patch.object(kb, "DOCS", docs), self.subTest(line=line):
                if fails:
                    with self.assertRaisesRegex(ValueError, "page.md links past the end"):
                        kb.article(page)
                else:
                    self.assertEqual(list(kb.article(page)["sources"].values()), ["two"])


if __name__ == "__main__":
    unittest.main()
