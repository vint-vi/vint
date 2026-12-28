"""Synthetic positions only. No game session or real input."""
import math
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import house_walk as walk
from house_walk import CENTER, DOOR, FRONT, LIVING, Pose, steering, route_metrics, latest, threshold, WalkError


class Course(unittest.TestCase):
    def test_automatic_start_waits_without_writing_inputs_or_retrying(self):
        driver = walk.Pad.__new__(walk.Pad)
        with tempfile.TemporaryDirectory() as d, patch("house_walk.time.sleep"):
            driver.folder = Path(d)
            driver.pad = driver.folder/"pad.txt"
            driver.pad.touch()
            unknown = Pose(0., 0, CENTER, LIVING, 7., 2.)
            for name, p in [("sofa", Pose(1., 100, CENTER+.25, LIVING-4.91, 7., 66.)),
                            ("deck", Pose(1., 100, -2354., -5523., 7., 118.))]:
                late = p._replace(unix_s=1.6, frame=128)
                with patch.object(driver, "pose", side_effect=[unknown, p, p, p, late]):
                    self.assertEqual(driver.find_start(), name)
                self.assertEqual(driver.pad.read_bytes(), b"")
            with patch("house_walk.time.monotonic", side_effect=[0., 71.]), self.assertRaises(WalkError):
                driver.find_start()
            for f in ("walk-setup.json", "walk-before", "walk-start.json", "walk.json", "finish"):
                marker = driver.folder/f
                marker.touch()
                with self.assertRaises(WalkError):
                    driver.find_start()
                marker.unlink()
            driver.pad.write_text("press X 200")
            with self.assertRaisesRegex(WalkError, "fresh walk"):
                driver.find_start()

    def test_optional_approach_precedes_references_and_runs_at_most_once(self):
        driver = walk.Pad.__new__(walk.Pad)
        a, b, c = (Pose(t, t*30, CENTER, y, 7., 0.) for t, y in
                   [(1, LIVING), (8, FRONT), (15, LIVING)])
        with tempfile.TemporaryDirectory() as d, patch.object(driver, "pose", return_value=a), \
             patch.object(driver, "circuit", return_value=(a, b, c)) as move, patch("time.sleep"):
            driver.folder = Path(d)
            for marker in ("walk-before", "walk-start.json", "walk.json", "finish"):
                path = driver.folder / marker
                path.touch()
                with self.assertRaises(WalkError):
                    driver.settle_route()
                path.unlink()
            move.assert_not_called()
            driver.settle_route()
            self.assertEqual(list(driver.folder.iterdir()), [driver.folder/"walk-setup.json"])
            self.assertEqual(json.loads((driver.folder/"walk-setup.json").read_text()),
                             dict(start=1, turn=8, end=15))
            with self.assertRaises(WalkError):
                driver.settle_route()
            move.assert_called_once()

    def test_aborted_approach_does_not_arm_recorder_or_retry(self):
        driver = walk.Pad.__new__(walk.Pad)
        with tempfile.TemporaryDirectory() as d, patch.object(driver, "pose",
                return_value=Pose(1, 30, CENTER, LIVING, 7., 0.)), \
             patch.object(driver, "circuit", side_effect=WalkError("blocked")) as move:
            driver.folder = Path(d)
            for _ in range(2):
                with self.assertRaises(WalkError):
                    driver.settle_route()
            move.assert_called_once()
            self.assertFalse((driver.folder / "walk-start.json").exists())

    def test_one_round_trip_and_centre_even_when_blocked(self):
        driver = walk.Pad.__new__(walk.Pad)
        def p(y, t):
            return Pose(t, 30*t, CENTER, y, 7., 0.)
        with patch.object(driver, "pose", return_value=p(LIVING, 0)), \
             patch.object(driver, "cross", side_effect=[p(FRONT, 7), p(LIVING, 14)]) as move, \
             patch.object(driver, "center") as center:
            start, turn, end = driver.circuit()
            self.assertEqual([call.args[0] for call in move.call_args_list], [-1, 1])
            self.assertEqual((start.y, turn.y, end.y), (LIVING, FRONT, LIVING))
            self.assertFalse(move.call_args.kwargs)
            center.assert_called_once()
        with patch.object(driver, "pose", return_value=p(LIVING, 0)), \
             patch.object(driver, "cross", side_effect=[p(FRONT, 7), p(LIVING, 14)]) as move, \
             patch.object(driver, "center"):
            driver.circuit(setup=True)
            move.assert_called_with(1, coast=.25)
        with patch.object(driver, "pose", return_value=p(LIVING, 0)), \
             patch.object(driver, "cross", side_effect=WalkError("blocked")), \
             patch.object(driver, "center") as center:
            with self.assertRaises(WalkError):
                driver.circuit()
            center.assert_called_once()
        with patch.object(driver, "pose", return_value=p(FRONT, 0)), \
             patch.object(driver, "cross") as move:
            with self.assertRaises(WalkError):
                driver.circuit()
            move.assert_not_called()

    def test_pad_targets_only_an_opted_in_isolated_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp).resolve()
            pad = folder / "pad.txt"
            pad.touch()
            (folder / "data").mkdir()
            (folder / "track.csv").write_text("unix_s,frame,x,y,z,heading\n")
            env = dict(VINT_HOUSE_WALK="1", VINT_DRIVE_BENCH="1", VINT_DATA_DIR=str(folder/"data"),
                       VINT_DRIVE_MANUAL="0", VINT_DRIVE_DIR=str(folder), VINT_INPUT_LIVE=str(pad))
            def attach(values):
                (folder/"manifest.json").write_text(json.dumps(dict(env=values)))
                return walk.Pad(folder)
            driver = attach(env)
            driver.stick("l", .25, .5)
            driver.stick("l", .25, .5)
            driver.center()
            self.assertEqual(pad.read_text().splitlines(), ["stick l 0.250 0.500", "stick l 0.000 0.000"])
            for changes in (dict(VINT_HOUSE_WALK="0"), dict(VINT_DRIVE_MANUAL="1"),
                            dict(VINT_DATA_DIR=str(folder.parent)), dict(VINT_INPUT_LIVE="../pad.txt")):
                with self.assertRaises(WalkError):
                    attach(env | changes)
            (folder/"finish").touch()
            with self.assertRaises(WalkError):
                attach(env)

    def test_track_uses_last_complete_row_and_rejects_stale_samples(self):
        record = b"unix_s,frame,x,y,z,heading\n1.56,47,1,2,3,4\n1.67,48,1,"
        self.assertEqual(latest(record, 1.7), Pose(1.56, 47, 1, 2, 3, 4))
        for invalid in [record[:-22], b"1.56,48,nan,1,2,3\n", b"1.56,48,1,2,3\n"]:
            with self.assertRaises(WalkError):
                latest(invalid, 1.7)
        with self.assertRaises(WalkError):
            latest(record, 3.0)

    def test_steering_recovers_stick_drift_in_both_directions(self):
        for towards in [-1, 1]:
            for drift in [-.16, 0, .16]:
                x, y, vx = CENTER + .34, -5528., 0.
                for t in range(45):
                    sx, sy = steering(x, vx, towards)
                    self.assertLessEqual(math.hypot(sx, sy), 1.00001)
                    self.assertEqual(math.copysign(1, sy), -towards)
                    vx = vx * .6 + (-sx + drift) * .4
                    x += vx * .12
                    y += towards * .11
                self.assertLess(abs(x - CENTER), .2)

    def test_threshold_and_door(self):
        self.assertTrue(threshold(*DOOR))
        self.assertFalse(threshold(*[DOOR[0] + 1.8, DOOR[1]]))
        self.assertFalse(threshold(CENTER, FRONT))

    def test_only_align_to_the_door_from_the_expected_deck(self):
        spawn = Pose(0, 123, -2353.12, -5522.59, 7.018, 117.78)
        self.assertTrue(walk.on_deck(spawn))
        self.assertFalse(walk.on_deck(spawn._replace(heading=73)))
        self.assertFalse(walk.on_deck(spawn._replace(z=1)))
        self.assertFalse(walk.on_deck(spawn._replace(y=-5526.4)))
        self.assertFalse(walk.at_handle(spawn))
        self.assertTrue(walk.at_handle(spawn._replace(x=-2351.06, y=-5524.21)))
        self.assertFalse(walk.at_handle(spawn._replace(x=CENTER, y=LIVING)))
        self.assertFalse(walk.at_handle(spawn._replace(x=-2351.06, y=-5524.21, z=0)))

    def test_sofa_correction_tracks_motion_with_a_turned_camera(self):
        for yaw in (-55, -30, 0, 30, 55):
            p = Pose(0., 0, CENTER-.3, LIVING-4.2, 7., 0.)
            aim = (.4, -math.sqrt(.96**2-.4**2))
            self.assertEqual(walk.sofa_aim(aim, p, p), aim)
            vx, vy = 0., 0.
            for step in range(64):
                bearing = math.atan2(aim[0], -aim[1]) + math.radians(yaw)
                vx = .53*vx - .47*math.sin(bearing)
                vy = .53*vy + .47*math.cos(bearing)
                q = Pose((step+1)*.1, (step+1)*4, p.x+vx*.115, p.y+vy*.115, 7., 0.)
                aim = walk.sofa_aim(aim, p, q)
                self.assertAlmostEqual(math.hypot(*aim), .96)
                self.assertLess(aim[1], 0.)
                p = q
                if p.y >= LIVING-.63:
                    break
            self.assertTrue(walk.at_start(p))
            self.assertLess(abs(p.x-CENTER), .16)

    def test_sidestep_adjusts_camera_only_on_a_shallow_exit(self):
        p = Pose(18., 734, CENTER-.55, LIVING-4.17, 7., 46.)
        self.assertAlmostEqual(walk.sidestep_turn(p), .522)
        self.assertLess(walk.sidestep_turn(p._replace(heading=61.)), .3)
        self.assertEqual(walk.sidestep_turn(p._replace(heading=67.)), 0.)
        self.assertEqual(walk.sidestep_turn(p._replace(y=LIVING-.8)), 0.)

    def test_sidestep_tracks_motion_when_the_camera_turns_sideways(self):
        # Reproduce an exit where the view rotates beyond the old
        # forward-only clamp. Steering keeps the same stick speed.
        p = Pose(1., 12, CENTER-.4, LIVING-4.3, 7., 0.)
        aim = (.4, -math.sqrt(.96**2-.4**2))
        past_side = False
        for step in range(60):
            yaw = math.radians(-min(126, 32+step*3.5))
            bearing = math.atan2(aim[0], -aim[1]) + yaw
            q = Pose(p.unix_s+.1, p.frame+4, p.x-.115*math.sin(bearing),
                     p.y+.115*math.cos(bearing), 7., 0.)
            aim = walk.sofa_aim(aim, p, q, sidestep=True)
            self.assertAlmostEqual(math.hypot(*aim), .96)
            past_side |= aim[1] > 0.
            p = q
            if p.y >= LIVING-.63:
                break
        self.assertTrue(past_side)
        self.assertTrue(walk.at_start(p))

    def test_sidestep_leaves_clearance_at_the_chair_only(self):
        aim = (.4, -math.sqrt(.96**2-.4**2))
        for offset in (2.5, 1.5, .9):
            p = Pose(20., 830, CENTER, LIVING-offset, 7., 0.)
            before = p._replace(y=p.y-.11)
            shifted = walk.sofa_aim(aim, before, p, sidestep=True)
            direct = walk.sofa_aim(aim, before, p)
            if offset > 1.:
                self.assertGreater(shifted[0], direct[0])
            else:
                self.assertEqual(shifted, direct)
            self.assertAlmostEqual(math.hypot(*shifted), .96)

    def test_outside_approach_turn_is_bounded_and_tracks_exit_angle(self):
        edge = Pose(12., 520, CENTER-1.26, LIVING-3.32, 7., 54.)
        self.assertAlmostEqual(walk.outside_turn(edge), .30)
        self.assertAlmostEqual(walk.outside_turn(edge._replace(heading=62.)), .38)
        self.assertAlmostEqual(walk.outside_turn(edge._replace(heading=76.)), .52)
        self.assertAlmostEqual(walk.outside_turn(edge._replace(heading=88.)), .54)
        corner = edge._replace(x=CENTER-1.06, y=LIVING-3.98, heading=71.)
        self.assertAlmostEqual(walk.outside_turn(corner), .47)
        self.assertEqual(walk.outside_turn(corner._replace(heading=62.)), 0.)
        for change in (dict(heading=20.), dict(x=CENTER-.98), dict(y=LIVING-2.5)):
            self.assertEqual(walk.outside_turn(edge._replace(**change)), 0.)

    def test_pro_sofa_exit_uses_feedback_without_extra_camera_turn(self):
        # Observed just before walking into the chair in the unscored approach.
        p = Pose(14., 1004, -2351.314, -5529.573, 6.997, 58.5)
        self.assertEqual(walk.outside_turn(p), 0.)
        self.assertTrue(walk.outside_steering(p))
        for q in (p._replace(x=CENTER-.7), p._replace(y=LIVING-2.), p._replace(heading=29.)):
            self.assertFalse(walk.outside_steering(q))
        q = p._replace(x=p.x+.03, y=p.y+.10)
        aim = (-.82, -.499)
        self.assertLess(walk.sofa_aim(aim, p, q)[0], aim[0])

    def test_sofa_approach_clears_the_outside_corner_before_turning(self):
        seated = Pose(1., 100, CENTER+.25, LIVING-4.91, 7., 66.)
        still = seated._replace(unix_s=1.6, frame=126)
        outside = Pose(14., 548, CENTER-1.61, LIVING-3.75, 7., 72.)
        ready = Pose(18., 676, CENTER+.1, LIVING-.3, 7., 10.)
        steps = [seated._replace(unix_s=t, frame=100+t*32) for t in range(2, 9)]
        with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"):
            pad = walk.Pad.__new__(walk.Pad)
            pad.folder = Path(tmp)
            pad.pad = pad.folder / "pad.txt"
            pad.sticks = {"l": (0., 0.), "r": (0., 0.)}
            samples = [seated, still, *steps, outside, outside,
                       outside._replace(unix_s=15., frame=580), outside, ready, ready]
            with patch.object(pad, "pose", side_effect=samples):
                pad.enter("sofa")
            actions = pad.pad.read_text().splitlines()
            self.assertIn("stick r 0.850 0.000", actions)
            self.assertIn("stick l -0.820 -0.499", actions)
            self.assertFalse((pad.folder / "walk-start.json").exists())

    def test_sofa_setup_checks_a_stable_pose_and_stops_before_timing(self):
        seated = Pose(1., 100, -2349.86, -5530.92, 7., 66.)
        still = seated._replace(unix_s=1.6, frame=126)
        self.assertTrue(walk.at_sofa(seated))
        edge = seated._replace(x=-2350.7664, y=-5530.43, heading=64.)
        self.assertTrue(walk.at_sofa(edge))
        self.assertFalse(walk.at_sofa(edge._replace(y=-5530.84)))
        with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"):
            pad = walk.Pad.__new__(walk.Pad)
            pad.folder = Path(tmp)
            pad.pad = pad.folder / "pad.txt"
            pad.pad.touch()
            pad.sticks = {"l": (0., 0.), "r": (0., 0.)}
            for bad in [seated._replace(x=CENTER, y=LIVING), seated._replace(z=8.),
                        seated._replace(heading=39.)]:
                self.assertFalse(walk.at_sofa(bad))
                with patch.object(pad, "pose", return_value=bad), self.assertRaises(WalkError):
                    pad.enter("sofa")
            for second in [seated, still._replace(x=seated.x+.2), still._replace(heading=68.)]:
                with patch.object(pad, "pose", side_effect=[seated, second]), self.assertRaises(WalkError):
                    pad.enter("sofa")
            for marker in ["walk-before", "walk-start.json", "walk.json"]:
                (pad.folder / marker).touch()
                with self.assertRaises(WalkError):
                    pad.enter("sofa")
                (pad.folder / marker).unlink()
            self.assertEqual(pad.pad.read_bytes(), b"")

            # One retry beside the chair with no adjustment to the timed start bounds.
            steps = [Pose(t, 100+t*32, -2349.15, -5530.31, 7., 40.) for t in range(2, 12)]
            approach = Pose(13., 516, CENTER, -5529., 7., 45.)
            off_axis = Pose(17., 644, CENTER+1.02, LIVING-.48, 7., -59.)
            ready = Pose(19., 708, CENTER+.12, LIVING-.4, 7., 10.)
            self.assertFalse(walk.at_start(off_axis))
            # The old time-only step sometimes stopped while still near
            # the chair. Keep the stick down through that sample.
            short = steps[-1]._replace(x=CENTER+.09)
            cross = short._replace(unix_s=12., frame=484, x=CENTER-.04)
            turned = approach._replace(unix_s=14., frame=557, heading=62.)
            slow = still._replace(frame=112)
            with patch.object(pad, "pose", side_effect=[seated, slow, slow]), self.assertRaises(WalkError):
                pad.enter("sofa")
            samples = [seated, slow, still._replace(unix_s=1.8), *steps[:-1], short, cross, approach, approach, turned,
                       approach, off_axis, off_axis, ready]
            with patch.object(pad, "pose", side_effect=samples):
                pad.enter("sofa")
            actions = pad.pad.read_text().splitlines()
            self.assertEqual(actions.count("press X 200"), 1)
            self.assertIn("stick l 0.970 0.000", actions)
            self.assertEqual(actions.count("stick l 0.970 0.000"), 1)
            self.assertEqual(actions.count("stick r -0.850 0.000"), 3)
            self.assertEqual(actions[-2:], ["stick l 0.940 -0.120", "stick l 0.000 0.000"])
            self.assertFalse((pad.folder / "walk-start.json").exists())

    def test_door_is_only_opened_at_the_handle_and_must_finish_aligning(self):
        driver = walk.Pad.__new__(walk.Pad)
        outside = Pose(0, 10, -2351.06, -5524.21, 7.018, -98.)
        inside = Pose(3, 111, *DOOR, 7.018, -180.)
        with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"):
            driver.folder = Path(tmp)
            driver.pad = driver.folder / "pad.txt"
            driver.pad.touch()
            with patch.object(driver, "pose", return_value=outside._replace(y=-5526)):
                with self.assertRaises(WalkError):
                    driver.open_door()
                self.assertEqual(driver.pad.read_bytes(), b"")
            with patch.object(driver, "pose", side_effect=[outside, outside]):
                with self.assertRaises(WalkError):
                    driver.open_door()
            with patch.object(driver, "pose", side_effect=[outside, inside]):
                self.assertEqual(driver.open_door(), inside)
            self.assertEqual(driver.pad.read_text().splitlines(), ["press Y 230"] * 2)

    def test_recover_recorded_door_approaches_before_timing(self):
        cases = [
            [(-2350.85, -5523.611, -98.26), (-2351.349, -5524.206, 144.52),
             (-2350.25, -5524.03, -108.), (-2350.96, -5524.06, 162.),
             (-2351.29, -5525.39, 143.), (-2350.57, -5526.29, -138.)],
            [(-2350.78, -5523.56, -107.), (-2351.16, -5524.20, 153.),
             (-2350.24, -5524.03, -116.), (-2351.06, -5524.20, 150.),
             (-2351.45, -5525.56, 134.), (-2350.66, -5526.35, -131.)],
            [(-2350.85, -5523.58, -94.), (-2351.36, -5524.18, 145.),
             (-2350.25, -5524.03, -108.), (-2350.96, -5524.06, 162.),
             (-2351.29, -5525.39, 143.), (-2350.57, -5526.29, -138.)],
        ]
        for samples in cases:
            miss, handle, jamb, clear, table, living = [
                Pose(i * 3, i * 100, x, y, 7.018, h) for i, (x, y, h) in enumerate(samples)
            ]
            threshold_pose = Pose(5., 150, *DOOR, 7.018, -180.)
            with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"):
                driver = walk.Pad.__new__(walk.Pad)
                driver.folder = Path(tmp)
                driver.pad = driver.folder / "pad.txt"
                driver.pad.touch()
                driver.sticks = {"l": (0., 0.), "r": (0., 0.)}
                with patch.object(driver, "pose", side_effect=[miss, handle, threshold_pose]):
                    self.assertEqual(driver.open_door(), threshold_pose)
                with patch.object(driver, "pose", side_effect=[clear, table, living]):
                    self.assertEqual(driver.clear_jamb(jamb), living)
                commands = driver.pad.read_text().splitlines()
                self.assertEqual(commands.count("press Y 230"), 1)
                self.assertEqual(commands.count("stick l 0.000 0.000"), 4)
                self.assertEqual(commands[-1], "stick l 0.000 0.000")

    def test_recovery_stops_on_unknown_pose_unexpected_motion_or_a_started_circuit(self):
        jamb = Pose(6, 180, -2350.25, -5524.03, 7.018, -108.)
        with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"):
            driver = walk.Pad.__new__(walk.Pad)
            driver.folder = Path(tmp)
            driver.pad = driver.folder / "pad.txt"
            driver.pad.touch()
            driver.sticks = {"l": (0., 0.), "r": (0., 0.)}
            for wrong in (jamb._replace(z=6.), jamb._replace(x=-2351.),
                          jamb._replace(heading=35.), jamb._replace(y=LIVING)):
                with self.assertRaises(WalkError):
                    driver.clear_jamb(wrong)
            self.assertEqual(driver.pad.read_text(), "")
            with patch.object(driver, "pose", return_value=jamb):
                with self.assertRaises(WalkError):
                    driver.clear_jamb(jamb)
            before = driver.pad.read_text().splitlines()
            self.assertEqual(len(before), 2)
            self.assertEqual(before[-1], "stick l 0.000 0.000")
            (driver.folder / "walk-start.json").touch()
            with self.assertRaises(WalkError):
                driver.clear_jamb(jamb)
            self.assertEqual(driver.pad.read_text().splitlines(), before)

    def test_short_step_at_the_table_needs_one_extra_correction(self):
        samples = [(-2350.24, -5524.03, -106.), (-2351.02, -5524.17, 153.),
                   (-2351.26, -5524.92, 158.), (-2351.19, -5525.33, -173.),
                   (-2350.56, -5525.74, -120.)]
        poses = [Pose(i * 2, i * 70, x, y, 7., h) for i, (x, y, h) in enumerate(samples)]
        driver = walk.Pad.__new__(walk.Pad)
        with patch.object(driver, "reposition", side_effect=poses[1:]) as step:
            self.assertTrue(walk.at_start(driver.clear_jamb(poses[0])))
            self.assertEqual(step.call_count, 4)
        with patch.object(driver, "reposition", side_effect=poses[1:3]+[poses[1]]) as step:
            with self.assertRaises(WalkError):
                driver.clear_jamb(poses[0])
            self.assertEqual(step.call_count, 3)

    def test_clear_a_partial_return_to_the_jamb_before_timing(self):
        samples = [(-2350.24, -5524.03, -105.), (-2350.79, -5524.02, 150.),
                   (-2350.64, -5524.02, -171.), (-2351.71, -5524.34, 112.),
                   (-2351.72, -5525.31, 145.), (-2350.65, -5525.97, -109.)]
        poses = [Pose(i * 2, i * 70, x, y, 7., h) for i, (x, y, h) in enumerate(samples)]
        driver = walk.Pad.__new__(walk.Pad)
        with patch.object(driver, "reposition", side_effect=poses[1:]) as step:
            self.assertEqual(driver.clear_jamb(poses[0]), poses[-1])
            self.assertEqual(step.call_count, 5)
        for i in (3, 4):
            with patch.object(driver, "reposition", side_effect=poses[1:i]+[poses[0]]) as step:
                with self.assertRaises(WalkError):
                    driver.clear_jamb(poses[0])
                self.assertEqual(step.call_count, i)

    def test_table_correction_near_the_open_edge(self):
        samples = [(-2350.24, -5524.03, -101.), (-2351.01, -5524.13, 142.),
                   (-2351.109, -5525.2803, 143.45),
                   (-2350.55, -5526.184, -139.88)]
        poses = [Pose(i * 2, i * 70, x, y, 7., h) for i, (x, y, h) in enumerate(samples)]
        with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"):
            driver = walk.Pad.__new__(walk.Pad)
            driver.folder = Path(tmp)
            driver.pad = driver.folder / "pad.txt"
            driver.pad.touch()
            driver.sticks = {"l": (0., 0.), "r": (0., 0.)}
            with patch.object(driver, "pose", side_effect=poses[1:]):
                self.assertEqual(driver.clear_jamb(poses[0]), poses[-1])
            self.assertIn('stick l -0.440 0.850', driver.pad.read_text())
            with patch.object(driver, "pose", side_effect=[poses[1], poses[2]._replace(heading=60.)]):
                with self.assertRaises(WalkError):
                    driver.clear_jamb(poses[0])

    def test_turn_at_the_jamb_has_one_bounded_fallback(self):
        samples = [(-2350.24, -5524.03, -101.), (-2350.24, -5524.03, 156.),
                   (-2351.55, -5524.08, 117.), (-2351.56, -5525.53, 123.),
                   (-2350.80, -5526.31, -133.)]
        poses = [Pose(i * 2, i * 70, x, y, 7., h) for i, (x, y, h) in enumerate(samples)]
        with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"):
            driver = walk.Pad.__new__(walk.Pad)
            driver.folder = Path(tmp)
            driver.pad = driver.folder / "pad.txt"
            driver.pad.touch()
            driver.sticks = {"l": (0., 0.), "r": (0., 0.)}
            with patch.object(driver, "pose", side_effect=poses[1:]):
                self.assertEqual(driver.clear_jamb(poses[0]), poses[-1])
            with patch.object(driver, "pose", return_value=poses[1]._replace(heading=60.)):
                with self.assertRaises(WalkError):
                    driver.clear_jamb(poses[0])

    def test_must_clear_the_chair_before_timing(self):
        chair = Pose(1., 10, -2350.4392, -5525.4937, 6.997488, -120.75427)
        self.assertFalse(walk.at_start(chair))
        self.assertTrue(walk.at_start(chair._replace(x=-2350.5576, y=-5525.7373)))
        self.assertTrue(walk.at_start(chair._replace(x=-2350.7935, y=-5526.417)))

    def test_enter_rejects_a_different_save_and_stops_both_sticks_on_failure(self):
        driver = walk.Pad.__new__(walk.Pad)
        p = Pose(1, 32, CENTER, FRONT, 7., 90.)
        with patch.object(driver, "pose", return_value=p), \
             patch.object(driver, "stick") as move, patch.object(driver, "center") as center:
            with self.assertRaises(WalkError):
                driver.enter()
            move.assert_not_called()
            center.assert_called_once()

    def test_steering_releases_at_the_recorders_exact_boundary(self):
        # This actual front crossing rounds to a distance just over 0.35 m
        # if the controller subtracts the two world coordinates first.
        driver = walk.Pad.__new__(walk.Pad)
        for direction, coast, y in [(-1, 0., -5533.12),
                                    (1, 0., LIVING - walk.TOLERANCE),
                                    (1, walk.SETUP_COAST, LIVING - walk.SETUP_COAST - walk.TOLERANCE)]:
            edge = Pose(10., 300, CENTER, y, 7., 0.)
            with self.subTest(direction=direction, coast=coast), patch.object(driver, "active"), \
                 patch.object(driver, "pose", side_effect=[edge, edge._replace(unix_s=10.1, y=y+direction*.1)]), \
                 patch.object(driver, "stick") as move:
                self.assertEqual(driver.cross(direction, coast=coast), edge)
                move.assert_not_called()

    def test_scorer_is_single_use_and_excludes_setup_and_partial_rows(self):
        driver = walk.Pad.__new__(walk.Pad)
        rows = [Pose(2, 62, CENTER, LIVING, 7., -180.)]
        for a, b in [(LIVING, FRONT), (FRONT, LIVING)]:
            for i in range(1, 71):
                rows.append(Pose(2 + .1*len(rows), 62 + 3*len(rows), CENTER, a+(b-a)*i/70, 7., 0.))
        with tempfile.TemporaryDirectory() as tmp, patch.object(walk.time, "sleep"), \
             patch.object(driver, "pose", return_value=rows[0]), \
             patch.object(driver, "circuit", return_value=(rows[0], rows[70], rows[-1])) as lap:
            driver.folder = Path(tmp)
            driver.track = driver.folder / "track.csv"
            driver.references = True
            def circuit():
                self.assertTrue((driver.folder / "walk-before").exists())
                self.assertFalse((driver.folder / "walk-after").exists())
                return rows[0], rows[70], rows[-1]
            lap.side_effect = circuit
            driver.track.write_text("unix_s,frame,x,y,z,heading\n0,0,0,0,0,0\n" +
                                    "".join(",".join(map(str, p)) + "\n" for p in rows) + "16.12,2,")
            driver.record()
            self.assertTrue((driver.folder / "walk-after").exists())
            meta = json.loads((driver.folder / "walk.json").read_text())
            self.assertEqual(meta["laps"], 1)
            self.assertEqual(meta["route"], route_metrics(rows, 1))
            self.assertEqual([meta[k] for k in ("start", "turn", "end")], [2, 9, 16])
            self.assertTrue((driver.folder / "finish").exists())
            (driver.folder / "finish").unlink()
            with self.assertRaises(WalkError):
                driver.record()
            self.assertEqual(lap.call_count, 1)

    def test_approach_scales_to_the_spawn_and_steers_into_the_passage(self):
        for dx in (1.4, 1.88, 3.56):
            x, y = walk.approach_stick(dx, 1.5)
            self.assertLess(x, -.3)
            self.assertGreater(y, .3)
            self.assertLessEqual(math.hypot(x, y), 1.)
        self.assertLess(walk.approach_stick(3.56, 1.5)[0], walk.approach_stick(1.4, 1.5)[0])
        self.assertLess(walk.entry_stick(CENTER-.8, -5525.2, 0.)[0], -.35)
        self.assertGreater(walk.entry_stick(CENTER+.2, -5525.2, .1)[0], 0.)

    def test_approach_corrects_for_camera_turn_and_offset_before_the_door(self):
        # Simple inertial model, including an initial yaw error and delayed camera follow.
        for x0, y0 in [(-2355.016, -5523.555), (-2354.2, -5523.13), (-2353.12, -5522.59)]:
            for yaw0 in [-8., 0., 8.]:
                p = Pose(0., 20, x0, y0, 7.018, 117.)
                vx = vy = 0.
                aim = walk.approach_stick(-2351.24-p.x, p.y+5524.10)
                for step in range(47):
                    yaw = yaw0 + min(52., max(0., p.unix_s-.97)*28.)
                    heading = math.atan2(-aim[0], aim[1]) + math.radians(yaw)
                    vx = .57*vx + .43*1.17*math.sin(heading)
                    vy = .57*vy - .43*1.17*math.cos(heading)
                    q = Pose(p.unix_s+.107, p.frame+3, p.x+.107*vx, max(-5524.21, p.y+.107*vy), 7.018, 0.)
                    if q.x >= -2351.48:
                        break
                    aim = walk.trim_approach(aim, p, q)
                    self.assertLessEqual(math.hypot(*aim), 1.)
                    p = q
                final = q._replace(x=q.x+.21*vx, y=max(-5524.21, q.y+.21*vy))
                self.assertTrue(walk.at_handle(final), (x0, y0, yaw0, final))
        self.assertEqual(walk.trim_approach(aim, p, p), aim)

    def test_validate_each_crossing_speed_and_missing_data(self):
        rows = []
        def sample(y):
            return Pose(0.1 * len(rows), len(rows)*3, CENTER, y, 7, 0)
        rows.append(sample(LIVING))
        for start, end in [(LIVING, FRONT), (FRONT, LIVING)]:
            for i in range(1, 71):
                rows.append(sample(start + (end-start)*i/70))
        result = route_metrics(rows, 1)
        self.assertEqual(result["crossings"], 2)
        self.assertAlmostEqual(result["meters"], 2*(LIVING-FRONT), places=4)
        self.assertAlmostEqual(result["mps"], result["meters"]/14, places=4)
        for broken in [rows[:72], rows[:20]+rows[39:], rows[:18]+[rows[9]]+rows[19:],
                       [p._replace(y=LIVING) for p in rows],
                       [p._replace(x=CENTER + 1.4) for p in rows],
                       [p._replace(unix_s=p.unix_s/3) for p in rows],
                       [p._replace(z=1) for p in rows]]:
            with self.assertRaises(WalkError):
                route_metrics(broken, 1)


if __name__ == "__main__":
    unittest.main()
