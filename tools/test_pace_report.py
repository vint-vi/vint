import unittest

from pace_report import report


def row(frame, start, ready, due, step=0.0):
    return dict(unix_us=start, frame=frame, start_us=start, step_begin_s=step, step_return_s=0.0,
                ready_us=ready, blocked_us=0, due_us=due, returned_us=due + 100)


class PaceReport(unittest.TestCase):
    def test_motion_error_ignores_uneven_spacing_that_follows_the_game(self):
        starts = [0, 20_000, 50_000, 72_000]
        rows = [row(i + 1, s, s + 20_000 + 5_000 * (i % 2), s + 26_000, .02) for i, s in enumerate(starts)]
        out = report(rows)
        self.assertEqual(out["planned"]["max_ms"], 0)
        self.assertEqual(out["returned"]["max_ms"], 0)
        self.assertEqual(out["unpaced"]["max_ms"], 5)
        self.assertEqual(out["unpaced"]["over_4ms_pct"], 100)
        self.assertEqual(out["start_against_step_begin_s"]["max_ms"], 10)
        self.assertNotIn("start_against_step_return_s", out)

    def test_skipped_frames_and_stalls_are_not_steps(self):
        rows = [row(1, 0, 1, 1), row(2, 20_000, 1, 20_001), row(3, 40_000, 1, 40_001),
                row(5, 80_000, 1, 80_001), row(6, 900_000, 1, 900_001)]
        out = report(rows)
        self.assertEqual((out["frames"], out["broken"], out["planned"]["count"]), (5, 2, 2))
        with self.assertRaises(ValueError):
            report(rows[2:])


if __name__ == "__main__":
    unittest.main()
