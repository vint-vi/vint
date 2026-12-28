import unittest

from fg_report import arrival_budget, input_timing, timing


class Timing(unittest.TestCase):
    def test_input_window_and_timeouts(self):
        lines = ["1970-01-01T00:00:00Z GameInput pad sample age_us=50000",
                 "1970-01-01T00:00:01Z GameInput pad sample age_us=400",
                 "1970-01-01T00:00:01Z GameInput refresh wait_us=501 ready=false",
                 "1970-01-01T00:00:02Z GameInput pad sample age_us=600"]
        result = input_timing(lines, 0, 2000000)
        self.assertEqual(result["pad_age"]["median_ms"], .5)
        self.assertEqual(result["refresh"]["p95_ms"], .501)
        self.assertEqual(result["missed"], 1)
        with self.assertRaises(ValueError):
            input_timing(lines, 2000000, 3000000)
        with self.assertRaises(ValueError):
            input_timing(lines + ["1970-01-01T00:00:01Z GameInput refresh wait_us=150"], 0, 2000000)

    def setUp(self):
        self.rows = [dict(unix_us=1000000 + i * 10000, return_us=i * 10000 + 20000,
                          arrival_us=i // 2 * 20000, generated=1 - i % 2, result=0)
                     for i in range(100)]

    def test_delayed_pairs(self):
        result = timing(self.rows, 999999, 1990000)
        self.assertEqual(result["original"]["median_ms"], 30)
        self.assertEqual(result["generated"]["median_ms"], 20)
        self.assertEqual(result["swap"]["count"], 99)
        self.assertEqual(result["swap"]["variance_ms2"], 0)
        self.assertEqual(result["midpoint"]["p95_abs_ms"], 0)

    def test_bounded_reserve_absorbs_only_the_headroom_available(self):
        # Real arrivals at 0, 22, 40, 68 and 80 ms. With a 3 ms hold
        # the deadlines are 3, 23, 43, 68, 83. Keep the short recovery.
        rows = [dict(unix_us=1_001_000 + x, return_us=1000 + x, arrival_us=x,
                     generated=0, result=0, proxy_generated=1)
                for x in (0, 22000, 40000, 68000, 80000)]
        result = arrival_budget(rows, 999999, 1082000, 50, 3)
        self.assertEqual(result["intervals"], 4)
        self.assertEqual(result["observed"]["over_by_1ms"], 2)
        self.assertEqual(result["observed"]["max_ms"], 28)
        self.assertEqual(result["model"]["over_by_1ms"], 1)
        self.assertEqual(result["model"]["max_ms"], 25)
        self.assertEqual(result["model"]["min_ms"], 15)
        self.assertEqual(result["mean_hold_ms"], 2)

    def test_manual_pair_is_one_arrival_and_zero_hold_is_identity(self):
        result = arrival_budget(self.rows, 999999, 1990000, 50, 0)
        self.assertEqual(result["observed"], result["model"])
        self.assertEqual(result["intervals"], 49)
        self.assertEqual(result["observed"]["max_ms"], 20)

    def test_replay_rejects_unusable_clocks_or_partial_pairs(self):
        for rate, hold in ((0, 1), (30, -1), (30, float("nan"))):
            with self.subTest(rate=rate, hold=hold), self.assertRaises(ValueError):
                arrival_budget(self.rows, 999999, 1990000, rate, hold)
        with self.assertRaises(ValueError):
            arrival_budget(self.rows[:32] + self.rows[33:], 999999, 1990000, 50, 1)

    def test_proxy_does_not_invent_generated_flip_times(self):
        rows = [dict(row, proxy_generated=1) for row in self.rows[1::2]]
        result = timing(rows, 999999, 1990000)
        self.assertEqual(result["original"]["count"], 50)
        self.assertEqual(result["generated"], {"count": 50})
        self.assertEqual(result["proxy_calls"]["count"], 49)
        self.assertIsNone(result["swap"])
        self.assertIsNone(result["midpoint"])
        for field in ("generated", "result", "proxy_generated"):
            broken = rows.copy()
            broken[20] = dict(broken[20], **{field: 0 if field == "proxy_generated" else 1})
            with self.subTest(field=field), self.assertRaises(ValueError):
                timing(broken, 999999, 1990000)

    def test_reject_missing_pair_or_coverage(self):
        with self.assertRaises(ValueError):
            timing(self.rows[:50], 999999, 1990000)
        with self.assertRaises(ValueError):
            timing(self.rows[:40] + self.rows[41:], 999999, 1990000)

    def test_delay_tail_includes_single_slow_return(self):
        self.rows[-1]["return_us"] += 40000
        result = timing(self.rows, 999999, 1990000)
        self.assertEqual(result["original"]["median_ms"], 30)
        self.assertEqual(result["original"]["p95_ms"], 30)
        self.assertEqual(result["original"]["p99_ms"], 70)
        self.assertEqual(result["original"]["max_ms"], 70)
        self.assertEqual(result["generated"]["max_ms"], 20)

    def test_reject_failure_or_wrong_source(self):
        for k in ("result", "arrival_us"):
            with self.subTest(k=k), self.assertRaises(ValueError):
                timing([self.rows[0], dict(self.rows[1], **{k: 1}), *self.rows[2:]], 999999, 1990000)
