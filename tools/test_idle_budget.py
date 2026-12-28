"""Synthetic dependency and overlap checks for the idle budget."""
import unittest
from unittest.mock import patch

from idle_budget import budget, callback_overlap, clock_bounds, report
from producer_profile import Call, Producers, GraphicsTrace


class ClockBoundsTests(unittest.TestCase):
    def setUp(self):
        # One complete idle interval. The last list of send 1 must have
        # ended before 1200. Send 3 gives the tightest start constraint.
        self.data = Producers()
        self.data.tasks.idle = [(1200, 1860, 0, 0)]
        times = [800, 1050, 1850, 3800, 4600]
        self.data.sends = {(0, i): (0, t, 4) for i, t in enumerate(times)}
        sends = {(0, i): (t-1, 4, 0, 0) for i, t in enumerate(times)}
        batch = [(930, 980, 0, b"1:50"), (1240, 1260, 1, b"1:20"),
                 (1270, 1300, 1, b"1:30"), (1970, 2050, 2, b"1:80"),
                 (3910, 4000, 3, b"1:90"), (4800, 5200, 4, b"1:400")]
        self.trace = GraphicsTrace(self.data, batch, sends, {1: ("phase", "title")},
                                   {4: []}, lambda t: t, 1000, 5000, 1, 0)

    def test_replay_moves_lists_only_and_keeps_raw_report(self):
        original = list(self.trace.batch)
        with patch("idle_budget.graphics_trace", return_value=self.trace):
            raw = report(None)
            replay = report(None, clock_sensitivity=True)
        bounds = replay.pop("clock_sensitivity")
        self.assertEqual(raw, replay)
        self.assertEqual(self.trace.batch, original)
        self.assertEqual((bounds["lower_us"], bounds["upper_us"]), (100, 110))
        self.assertEqual(bounds["matched_idle"], 1)
        self.assertEqual(bounds["sends"], 4)
        for name in ("lower", "upper"):
            corrected = bounds[name]
            self.assertEqual(corrected["idle_ms"], .66)
            self.assertEqual(corrected["gaps_ms"]["inside"], .01)
            self.assertEqual(corrected["partition_ms"]["other_prefix"], .649)
            self.assertEqual(corrected["partition_ms"]["outside_unsent"], .011)
        self.assertEqual(raw["partition_ms"]["outside_unsent"], .111)

    def test_incompatible_constraints_rejected(self):
        self.data.tasks.idle = [(1150, 1860, 0, 0)]
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            clock_bounds(self.trace)

    def test_ambiguous_send_in_idle_cannot_bound_completion(self):
        self.data.sends[0, 5] = (0, 1830, 4)
        with self.assertRaisesRegex(ValueError, "no matched"):
            clock_bounds(self.trace)

    def test_compute_queue_cannot_supply_graphics_completion(self):
        self.data.sends[1, 5] = (0, 2000, 4)
        with self.assertRaisesRegex(ValueError, "graphics-only"):
            clock_bounds(self.trace)

    def test_unmatched_send_invalidates_clock_check(self):
        del self.data.sends[0, 3]
        with self.assertRaisesRegex(ValueError, "missing producer"):
            clock_bounds(self.trace)
        self.data.sends[0, 3] = (0, 3800, 5)
        with self.assertRaisesRegex(ValueError, "unmatched graphics"):
            clock_bounds(self.trace)


class IdleBudgetTests(unittest.TestCase):
    def test_callback_bounds_do_not_assume_a_uniform_distribution(self):
        # 80 of 100 us in callbacks. The span overlaps 40 us of idle.
        self.assertEqual(callback_overlap(100, 40, .8), (20, 40))
        self.assertEqual(callback_overlap(100, 40, .1), (0, 10))
        self.assertEqual(callback_overlap(100, 40, None), (0, 40))
        for args in [(100, 105, .1), (1, 0, -1), (1, 0, 1.2)]:
            with self.assertRaises(ValueError):
                callback_overlap(*args)

    def setUp(self):
        self.data = Producers()
        self.data.tasks.idle = [(1800, 5500, 0, 0), (6100, 7500, 0, 0)]
        self.groups = {"sync": [(1000, 7800, 4, 2, "upload")], "other": []}
        self.unsent = {"sync": [(1000, 8000)], "other": []}
        call = Call(7500, 4, 3, 0, 0, 0, members=3, last_close=7400, closer=2, end=8100)
        # Two peers, the sender, and a later coordinator. Only peers count.
        call.closes = {2: (7400, 7350, None, 1, 1, None),
                       6: (3000, 2000, 4000000, 4, 5, .2),
                       7: (7000, 2000, 20000000, 6, 6, .8)}
        self.data.calls[2] = call
        self.call = call

    def result(self):
        return budget(self.data, self.groups, self.unsent, 2000, 7400, 1)

    def test_reconcile_idle_with_interrupted_peer_window(self):
        result = self.result()
        self.assertEqual(result["idle_ms"], 4.8)
        self.assertEqual(result["partition_ms"], {"other_prefix": 1.4, "final_peer": 3.4})
        tail = result["peer_ms"]
        self.assertEqual(tail["longer"], 3.4)
        self.assertEqual(tail["measured"], 3.4)
        self.assertEqual(tail["open"], 3.4)
        self.assertEqual(tail["callback_lower"], 2.4)
        self.assertEqual(tail["callback_upper"], 3.4)
        # Hypothetical 20% removal from 4 ms of callbacks advances the
        # finish by 800 us, entirely inside the second idle window.
        self.assertEqual(tail["callback_cut_20"], .8)
        self.assertEqual(tail["callback_cut_50"], 1.4)
        self.assertEqual(tail["same_processor"], 3.4)
        self.assertEqual(result["peer_counts"]["sync"], 1)

    def test_starts_late_and_finishes_with_no_measurement(self):
        self.call.closes[7] = (7000, 6500, None, 0, 0, None)
        result = self.result()
        tail = result["peer_ms"]
        self.assertEqual(tail["later"], 3.4)
        self.assertEqual(tail["open"], .5)
        self.assertEqual(tail["unmeasured"], .5)
        self.assertEqual(tail.get("callback_cut_20", 0), 0)
        self.assertEqual(result["partition_ms"]["final_peer"], 3.4)

    def test_already_closed_and_unknown_members_are_excluded(self):
        self.call.repeated = 1
        self.assertEqual(self.result()["partition_ms"], {"other_prefix": 4.8})
        self.call.repeated = 0
        self.call.unknown = 1
        self.assertEqual(self.result()["partition_ms"], {"other_prefix": 4.8})

    def test_sender_and_coordinator_are_excluded(self):
        self.call.closes[4] = (7399, 5500, None, 0, 0, None)
        self.assertEqual(self.result()["partition_ms"]["final_peer"], 3.4)
        del self.call.closes[7]
        self.assertEqual(self.result()["partition_ms"], {"other_prefix": 4.8})

    def test_stage_and_unattributed_charge_remainder_once(self):
        self.unsent["sync"] = [(2000, 6900)]
        self.groups["sync"] = [(2000, 4000, 4, 2, "upload")]
        parts = self.result()["partition_ms"]
        self.assertEqual(parts, {"final_peer": 1, "other_prefix": 1,
                                 "after_prefix": 2.3, "outside_unsent": .5})
        self.assertEqual(self.result()["peer_ms"]["callback_cut_20"], 0)
        self.assertEqual(sum(parts.values()), 4.8)

    def test_wrong_prefix_position_fails_even_when_its_duration_fits(self):
        self.unsent["sync"] = [(2000, 4800)]
        self.groups["sync"] = [(6400, 6900, 4, 2, "upload")]
        with self.assertRaisesRegex(ValueError, "outside"):
            self.result()

    def test_no_queue_observations_is_not_evidence_of_zero_idle(self):
        self.data.tasks.idle = []
        result = self.result()
        self.assertEqual(result.get("observations"), 0)
        self.assertEqual(result.get("partition_ms"), {})

    def test_only_one_peer_alone_can_explain_the_tail(self):
        self.groups["other"] = [(4600, 5500, 4, 2, "upload")]
        self.unsent["other"] = [(4600, 5500)]
        with self.assertRaisesRegex(ValueError, "overlapping"):
            self.result()

    def test_reference_is_the_previous_peer_of_the_same_batch(self):
        pair = self.result().get("peers", {})
        self.assertEqual(pair.get("matched_pairs"), 1)
        self.assertEqual(pair["last"]["processor_change_pct"], 0)
        self.assertEqual(pair["previous"]["processor_change_pct"], 100)
        self.assertEqual(pair["last"]["span_us"]["p50"], 5000)
        self.assertEqual(pair["previous"]["span_us"]["p50"], 1000)
        self.assertEqual(pair["last"]["cycles_per_us"]["p50"], 4000)
        self.assertEqual(pair["last"]["callback_share"]["p50"], .8)
        self.assertEqual(pair["previous"]["callback_share"]["p50"], .2)

    def test_old_data_does_not_imply_no_processor_changes(self):
        self.call.closes[7] = (7000, 2000, None, 0, 0, None)
        pair = self.result().get("peers", {})
        self.assertEqual(pair.get("matched_pairs"), 1)
        self.assertIsNone(pair["last"]["processor_change_pct"])
        self.assertIsNone(pair["previous"]["processor_change_pct"])
        self.assertEqual(pair["previous"]["cycles_per_us"]["n"], 0)
        self.assertEqual(pair["previous"]["callback_share"]["n"], 0)

    def test_pending_pipeline_overlap_is_a_separate_sensitivity_check(self):
        # The observed pipeline wait occupies 500 us of the first gap.
        result = budget(self.data, self.groups, self.unsent, 2000, 7400, 1,
                        pipelines=[(4500, 1, 500, 2, 1, 1, 1, 1)])
        self.assertEqual(result["partition_ms"]["final_peer"], 3.4)
        self.assertEqual(result["peer_ms"]["pipeline_overlap"], .5)
        self.assertEqual(result["peers"]["matched_pairs"], 1)
        self.assertEqual(result["no_pipeline"]["matched_pairs"], 0)
        self.assertEqual(result["no_pipeline_ms"], {})

    def test_pipeline_before_observed_idle_excludes_entire_list(self):
        result = budget(self.data, self.groups, self.unsent, 2000, 7400, 1,
                        pipelines=[(2600, 1, 500, 2, 1, 1, 1, 1)])
        self.assertEqual(result["peer_ms"].get("pipeline_overlap", 0), 0)
        self.assertEqual(result["no_pipeline"]["matched_pairs"], 0)

    def test_compare_all_members_on_the_two_threads_even_when_nested(self):
        # Order is submission order. Do not count nested list work twice.
        self.call.windows = [
            (6, 0, 1100, 1900, (1000, 200), (1800, 600)),
            (7, 1, 2000, 7000, (2000, 100), (7000, 4100)),
            (6, 2, 2000, 3000, (1900, 600), (2900, 800)),
            (7, 3, 3000, 4500, (3000, 800), (4500, 1800)),
            (2, 4, 7350, 7400, None, None),
        ]
        self.call.count = self.call.members = len(self.call.windows)
        participants = self.result()["batch_peers"]
        self.assertEqual(participants["matched_pairs"], 1)
        prev = participants["previous"]
        last = participants["last"]
        self.assertEqual(prev["members"]["p50"], 2)
        self.assertEqual(prev["span_us"]["p50"], 1900)
        self.assertEqual(prev["open_us"]["p50"], 1800)
        self.assertEqual(prev["callback_us"]["p50"], 600)
        self.assertEqual(last["open_us"]["p50"], 5000)
        self.assertEqual(last["callback_us"]["p50"], 4000)
        self.assertEqual(participants["last_indices_ms"], {"1": 3.4})
        self.call.windows[0] = (6, 0, 0, 1900, None, None)
        self.assertEqual(self.result()["batch_peers"]["matched_pairs"], 0)

    def test_pre_reset_is_separate_from_idle_and_excludes_pipeline_overlap(self):
        self.call.windows = [(6, 0, 2000, 3000, None, None),
                             (7, 1, 2000, 7000, None, None),
                             (2, 2, 7350, 7400, None, None)]
        for tid, _, a, b, *_ in self.call.windows:
            self.data.breakdowns[tid, a, b] = dict(phase=78, callback_us=100)
            self.data.pre_reset[tid, a, b] = 100*tid, 100*tid*tid

        def recording(pipelines=()):
            return budget(self.data, self.groups, self.unsent, 1000, 8000, 1,
                          pipelines=pipelines)["recording"]

        info = recording()
        self.assertEqual(info["covered_ms"], 3.4)
        phase = info["pre_reset"]["78"]
        self.assertEqual(phase["delayed"]["span_us"]["p50"], 700)
        self.assertEqual(phase["delayed"]["cycles_per_us"]["p50"], 7)
        self.assertEqual(phase["other"]["cycles"]["n"], 1)
        self.assertEqual(phase["other"]["cycles"]["p50"], 3600)
        # Pending work only before the delayed reset cannot remove its
        # recording from the existing last-peer budget.
        info = recording([(1350, 1, 40, 0, 0, 1, 1, 2)])
        self.assertEqual(info["covered_ms"], 3.4)
        self.assertEqual(info["pre_reset"]["78"]["delayed"], {})
        self.data.tasks.idle = []
        self.assertEqual(recording()["pre_reset"]["78"]["other"]["span_us"]["n"], 2)
        self.call.repeated = 1
        self.assertNotIn("pre_reset", recording())

    def test_phase_costs_and_unexposed_controls_need_matching_work(self):
        from copy import deepcopy
        self.call.windows = [(6, 0, 2000, 3000, None, None),
                             (7, 1, 2000, 7000, None, None),
                             (2, 2, 7350, 7400, None, None)]
        detail = dict(phase=62, callback_us=4000, calls=80, lock_us=20,
                      binds=10, bind_us=2400, header_us=70, roots_us=1200,
                      stages=9, tables_us=1400, build_us=900, work_us=200)
        self.data.breakdowns[7, 2000, 7000] = detail
        for serial, phase, binds in [(3, 62, 10), (4, 42, 10), (5, 62, 15)]:
            call = deepcopy(self.call)
            shift = 8000*(serial-2)
            call.at += shift
            call.end += shift
            call.last_close += shift
            call.closes = {tid: (b+shift, a+shift, *rest)
                           for tid, (b, a, *rest) in self.call.closes.items()}
            call.windows = [(tid, i, a+shift, b+shift, u, v) for tid, i, a, b, u, v in self.call.windows]
            self.data.calls[serial] = call
            self.data.breakdowns[7, 2000+shift, 7000+shift] = dict(detail, phase=phase, binds=binds, bind_us=2100)
        d = budget(self.data, self.groups, self.unsent, 1000, 33000, 1)["recording"]
        self.assertEqual(d["covered_ms"], 3.4)
        self.assertEqual(d["phases_ms"], {"62": 3.4})
        self.assertEqual(d["cut_20_ms"]["callback"], .8)
        self.assertEqual(d["cut_20_ms"]["bind"], .48)
        self.assertEqual(d["cut_20_ms"]["build"], .18)
        self.assertEqual(d["paired"], 1)
        self.assertEqual(d["exposed"]["bind_us"]["p50"], 2400)
        self.assertEqual(d["control"]["bind_us"]["p50"], 2100)
        self.assertEqual(d["delta"]["bind_us"]["p50"], 300)
        # Exclude whole windows from this view if a pipeline wait intersects.
        d = budget(self.data, self.groups, self.unsent, 1000, 33000, 1,
                   pipelines=[(6100, 1, 300, 0, 0, 1, 1, 2)])["recording"]
        self.assertEqual(d["covered_ms"], 0)
        self.assertEqual(d["paired"], 0)


if __name__ == "__main__":
    unittest.main()
