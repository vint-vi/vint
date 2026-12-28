"""Exercise only synthetic files and a stand-in for the VINT process."""
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import house_run as runner


class IndoorRunTests(unittest.TestCase):
    def test_picture_runs_are_unscored_and_exclude_overlay(self):
        env = runner.switches("pictures", ["VINT_HUSTLER_GI=1"], "4k-native-pro")
        self.assertEqual(env["VINT_PICTURE_CAPTURES"], "1")
        self.assertEqual(env["VINT_HUSTLER_GI"], "1")
        for name in ("PERF_OVERLAY", "OSD_REFERENCES", "HOUSE_REFERENCES"):
            self.assertEqual(env["VINT_"+name], "0")
        for mode in ("screen", "score", "profile"):
            with self.assertRaisesRegex(ValueError, "pictures mode"):
                runner.switches(mode, ["VINT_PICTURE_CAPTURES=1"])

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        for name in ("runtime/fsr", "game", "seed/example", "saves", "history"):
            (self.root/name).mkdir(parents=True)
        self.args = SimpleNamespace(
            exe=self.root/"runtime/vint.exe", game=self.root/"game/title.exe",
            seed=self.root/"seed", saves=self.root/"saves", history=self.root/"history",
            cache=self.root/"cache", folder=self.root/"test", mode="score", preset=runner.DEFAULT_PRESET, set=[], card_budget=None)
        for src in (self.args.exe, self.args.game, self.args.saves/"one", self.args.seed/"example/save"):
            src.write_bytes(b"origin")
        for name in runner.HISTORY:
            (self.args.history/name).write_text(name)
        (self.args.seed/"example/settings.ini").write_bytes(
            b"[picture]\r\nupscaler_mode = native\r\nresolution = 800x600\r\n"
            b"frame_rate = 240\r\nframe_gen = 3x\r\nfsr_version = 3\r\nother = keep\r\n")

    def test_pro_profile_owns_details_but_native_aa_wins(self):
        import re
        source = (runner.ROOT/"crates/vint-hle/src/settings/ps5_pro.rs").read_text()
        keys = set(re.findall(r'^\s*\("(\w+)", "', source, re.M))
        self.assertEqual(runner.PRO_DETAILS, keys - {"upscaler_mode"})
        ini = self.args.seed/"example/settings.ini"
        ini.write_bytes(ini.read_bytes() + b"vrs_enabled = on\r\ntimecycle_quality = high\r\n")
        runner.prepare_settings(self.args.seed, runner.DEFAULT_PRESET)
        self.assertIn(b"vrs_enabled = default\r\ntimecycle_quality = default\r\n", ini.read_bytes())
        self.assertIn(b"upscaler_mode = native\r\n", ini.read_bytes())

    def test_native_score_requires_runtime_settings_and_panel(self):
        from route_report import verify_native
        output, log = self.root/"out.log", self.root/"err.log"
        settings = ("options set: frame_rate=60, resolution=3840x2160, frame_pacing=smooth, "
                    "frame_gen=off, frame_generation=off, upscaler_mode=native, fsr_version=4.1"
                    "; fixed by the environment: frame_generation=off (VINT_FRAME_GENERATION)\n")
        panel = "F9 performance panel initial state 2 (expanded)\n"
        output.write_text(settings)
        log.write_text(panel)
        verify_native(self.root, "series-x")
        with self.assertRaisesRegex(ValueError, "runtime settings"):
            verify_native(self.root, "ps5-pro")
        pro = ("vrs_enabled=off, timecycle_quality=medium, volumetrics_lighting_quality=medium, "
               "bvh_quality=ultra, ")
        output.write_text(settings.replace("frame_rate=60", pro + "frame_rate=60"))
        verify_native(self.root, "ps5-pro")
        output.write_text(settings)
        for text, error in (("", "expanded F9"), (panel + "cannot start Smooth", "fell back"),
                            (panel + "reverting to Immediate", "fell back")):
            log.write_text(text)
            with self.assertRaisesRegex(ValueError, error):
                verify_native(self.root, "series-x")
        log.write_text(panel)
        for key in ("frame_generation=off", "upscaler_mode=native", "frame_pacing=smooth"):
            output.write_text(settings.replace(key, key + "2"))
            with self.assertRaisesRegex(ValueError, "runtime settings"):
                verify_native(self.root, "series-x")

    def test_existing_pacing_field_and_legacy_generation(self):
        cfg = self.args.seed/"example/settings.ini"
        cfg.write_bytes(b"frame_generation = 2x\nframe_pacing = immediate\n" + cfg.read_bytes())
        runner.prepare_settings(self.args.seed, "4k-native")
        self.assertTrue(cfg.read_bytes().startswith(b"frame_generation = off\nframe_pacing = smooth\n"))
        self.assertEqual(cfg.read_bytes().count(b"frame_pacing"), 1)
        self.assertEqual(runner.switches("score", [])["VINT_OSD_REFERENCES"], "1")
        cfg.write_bytes(cfg.read_bytes() + b"frame_pacing = immediate\n")
        with self.assertRaisesRegex(ValueError, "duplicate frame_pacing"):
            runner.prepare_settings(self.args.seed, "4k-native")

    def test_historical_quality_and_overrides(self):
        runner.prepare_settings(self.args.seed, "1440p-quality")
        raw = (self.args.seed/"example/settings.ini").read_bytes()
        self.assertIn(b"upscaler_mode = quality\r\n", raw)
        self.assertNotIn(b"frame_pacing", raw)
        env = runner.switches("score", [], "1440p-quality")
        self.assertEqual(env["VINT_FG_SCHEDULER"], "immediate")
        self.assertNotIn("VINT_PERF_OVERLAY", env)
        for key in ("VINT_FG_SCHEDULER", "VINT_PERF_OVERLAY", "VINT_UPSCALER_SCALE"):
            with self.assertRaises(ValueError):
                runner.switches("score", [key + "=1"])

    def test_all_modes_enforce_the_real_60_fps_walk(self):
        for preset in runner.INDOOR_PRESETS:
            runner.prepare_settings(self.args.seed, preset)
            self.assertIn(b"frame_rate = 60\r\n", (self.args.seed/"example/settings.ini").read_bytes())
            for mode in ("precompile", "screen", "score", "profile", "train"):
                env = runner.switches(mode, [], preset)
                self.assertEqual((env["VINT_FRAME_RATE"], env["VINT_FRAME_GENERATION"]), ("60", "off"))
                for option in ("VINT_FRAME_RATE=0", "VINT_TITLE_FPS=120", "VINT_FRAME_GENERATION=1"):
                    with self.assertRaises(ValueError):
                        runner.switches(mode, [option], preset)

    def test_16gb_sharing_default_and_reproducible_separate_control(self):
        for preset in runner.INDOOR_PRESETS:
            for mode in ("score", "precompile", "profile"):
                self.assertEqual(runner.switches(mode, [], preset)["VINT_ALIAS_SHARE"], "1")
                self.assertEqual(runner.switches(mode, ["VINT_ALIAS_SHARE=0"], preset)["VINT_ALIAS_SHARE"], "0")

    def test_fixed_preset_and_diagnostics(self):
        self.assertEqual(runner.switches("score", [])["VINT_VRAM_PACK"], "1")
        self.assertEqual(runner.switches("score", ["VINT_VRAM_PACK=0"])["VINT_VRAM_PACK"], "0")
        self.assertEqual(runner.switches("score", [])["VINT_UPLOAD_SPANS"], "1")
        self.assertEqual(runner.switches("score", ["VINT_UPLOAD_SPANS=0"])["VINT_UPLOAD_SPANS"], "0")
        env = runner.switches("score", ["VINT_UPLOAD_SPANS=1", "VINT_SHADER_TUNE=0123456789abcdef=0x40000"])
        self.assertEqual(env["VINT_FRAME_GENERATION"], "off")
        self.assertEqual(env["VINT_UPLOAD_SPANS"], "1")
        self.assertEqual(env["VINT_CARD_TIMES"], "0")
        self.assertEqual(runner.switches("profile", ["VINT_UPLOAD_PROFILE=2"])["VINT_GPU_PROFILE"], "1")
        for bad in [["PATH=1"], ["VINT_INPUT_LIVE=1"], ["VINT_DRIVE_DIR=1"],
                    ["VINT_SHADER_TUNE=bad"], ["VINT_SHADER_TUNE=0123456789abcdef=256"],
                    ["VINT_SHADER_TUNE=ffffffffffffffff=0,FFFFFFFFFFFFFFFF=0"], ["VINT_CAPTURE=1"], ["VINT_CPU_PROFILE=1"],
                    ["VINT_UPLOAD_SPANS=1"]*2]:
            with self.assertRaises(ValueError):
                runner.switches("score", bad)

    def test_mesh_guards_combine_with_an_independent_control_selection(self):
        tune = "0123456789abcdef=2443182080,1111111111111111=8192"
        for mode in ("precompile", "screen", "score", "profile"):
            env = runner.switches(mode, [f"VINT_SHADER_TUNE={tune}"], "4k-native-pro")
            self.assertEqual(env["VINT_SHADER_TUNE"], tune)
            self.assertEqual(env["VINT_MESH_COUNTS"], "exact")
            self.assertEqual(env["VINT_ALIAS_SHARE"], "1")

    def test_driver_wait_is_bounded_and_offline_only(self):
        key = "VINT_PRECOMPILE_IDLE_SECONDS"
        self.assertEqual(runner.switches("precompile", [key+"=480"])[key], "480")
        for mode, value in [("precompile", "59"), ("precompile", "601"), ("profile", "480"),
                            ("score", "480"), ("screen", "480")]:
            with self.assertRaises(ValueError):
                runner.switches(mode, [f"{key}={value}"])

    def test_lighting_queries_are_diagnostic_only(self):
        key = "VINT_LIGHTING_PROFILE"
        self.assertEqual(runner.switches("profile", [f"{key}=1"])[key], "1")
        for mode in ("score", "screen", "train", "precompile"):
            with self.assertRaises(ValueError):
                runner.switches(mode, [f"{key}=1"])
        self.assertEqual(runner.switches("profile", [f"{key}=2"])[key], "2")
        self.assertEqual(runner.switches("profile", [f"{key}=3"])[key], "3")
        for bad in ([f"{key}=4"], [f"{key}=2", "VINT_DRAW_WORK=1"], [f"{key}=3", "VINT_DRAW_WORK=1"]):
            with self.assertRaises(ValueError):
                runner.switches("profile", bad)

    def test_material_readback_requires_profile_and_proven_direct_views(self):
        key = "VINT_NATIVE_MATERIAL_AUDIT"
        both = [key + "=1", "VINT_NATIVE_RESOLVED=7"]
        for mode in ("precompile", "train", "score", "screen"):
            with self.assertRaises(ValueError):
                runner.switches(mode, both)
        for bad in ([key+"=1"], [key+"=2"], [key+"=1", "VINT_NATIVE_RESOLVED=1"]):
            with self.assertRaises(ValueError):
                runner.switches("profile", bad)
        self.assertEqual(runner.switches("profile", both)[key], "1")

    def test_native_dispatch_sampling_needs_command_profile(self):
        audit = "VINT_NATIVE_OVERLAP_AUDIT"
        self.assertEqual(runner.switches("profile", [audit+"=1"])[audit], "1")
        for key in ("TEMPORAL", "MASKS", "LUMINANCE", "BLUR", "RADIANCE", "RECONSTRUCTION", "BENT_AO", "DISOCCLUSION", "DEFERRED", "LIGHT_RECORDS", "LIGHT_ROWS", "RESOLVED", "COMPACT"):
            switch = "VINT_NATIVE_" + key
            for mode in ("score", "screen", "train", "precompile"):
                self.assertEqual(runner.switches(mode, [switch+"=1"])[switch], "1")
                for bad in (switch+"=2", audit+"=1"):
                    with self.assertRaises(ValueError):
                        runner.switches(mode, [bad])
            for value in ("1", "2"):
                self.assertEqual(runner.switches("profile", [switch+"=2", "VINT_LIGHTING_PROFILE="+value])[switch], "2")
            for extra in ([], ["VINT_LIGHTING_PROFILE=3"]):
                with self.assertRaises(ValueError):
                    runner.switches("profile", extra + [switch+"=2"])
        for mode in ("score", "screen", "train", "precompile", "profile"):
            self.assertEqual(runner.switches(mode, ["VINT_NATIVE_BLUR=3"])["VINT_NATIVE_BLUR"], "3")
            with self.assertRaises(ValueError):
                runner.switches(mode, ["VINT_NATIVE_BLUR=4"])
            for fixed, alternating in (("3", "4"), ("5", "6"), ("7", "8")):
                name = "VINT_NATIVE_RESOLVED"
                self.assertEqual(runner.switches(mode, [f"{name}={fixed}"])[name], fixed)
                with self.assertRaises(ValueError):
                    runner.switches(mode, [f"{name}={alternating}"])
        for profile in ("1", "2"):
            env = runner.switches("profile", ["VINT_NATIVE_BLUR=4", "VINT_LIGHTING_PROFILE=" + profile])
            self.assertEqual(env["VINT_NATIVE_BLUR"], "4")
            for alternating in ("4", "6", "8"):
                env = runner.switches("profile", ["VINT_NATIVE_RESOLVED=" + alternating, "VINT_LIGHTING_PROFILE=" + profile])
                self.assertEqual(env["VINT_NATIVE_RESOLVED"], alternating)
        # Mode 2 of a compiler experiment is a fixed shader variant.
        self.assertEqual(runner.switches("score", ["VINT_NATIVE_MARCH=2"])["VINT_NATIVE_MARCH"], "2")

    def test_per_program_address_passes(self):
        key = "VINT_SHADER_TUNE"
        for mask in ("0x40200000", "0x80000000", "2443182080", "16384"):
            value = f"0123456789abcdef={mask}"
            self.assertEqual(runner.switches("score", [f"{key}={value}"])[key], value)
        with self.assertRaises(ValueError):
            runner.switches("score", [f"{key}=0123456789abcdef=0x100000000"])

    def test_draw_work_is_diagnostic_only(self):
        key = "VINT_DRAW_WORK"
        self.assertEqual(runner.switches("profile", [key+"=1"])[key], "1")
        for mode, value in [("score", "1"), ("screen", "1"), ("profile", "2")]:
            with self.assertRaises(ValueError):
                runner.switches(mode, [key+"="+value])

    def test_pair_specific_mesh_trial(self):
        key = "VINT_MESH_TRIM"
        pair = "abcdef1234567890:1234567890abcdef"
        for value in ("0", "1", pair, pair + "," + pair[::-1]):
            self.assertEqual(runner.switches("score", [key + "=" + value])[key], value)
        for value in ("2", pair[:-1], pair + ",", pair + "," + pair):
            with self.assertRaises(ValueError):
                runner.switches("score", [key + "=" + value])

    def test_compute_capture_only_during_precompile(self):
        ps = "VINT_ANALYSE_PIXEL"
        value = "48e74d16cbfa45e3"
        self.assertEqual(runner.switches("precompile", [ps + "=" + value])[ps], value)
        for mode in ("screen", "score", "profile", "train"):
            with self.assertRaises(ValueError):
                runner.switches(mode, [ps + "=" + value])
        key = "VINT_ANALYSE_COMPUTE"
        names = [f"{i:016x}" for i in range(33)]
        valid = ",".join(names[:32])
        self.assertEqual(runner.switches("precompile", [key + "=" + valid])[key], valid)
        for mode in ("score", "profile", "train"):
            with self.assertRaises(ValueError):
                runner.switches(mode, [key + "=" + valid])
        for bad in ("", "A"*16, names[0] + "," + names[0], ",".join(names), "file/path"):
            with self.assertRaises(ValueError):
                runner.switches("precompile", [key + "=" + bad])

    def test_refuses_overlapping_and_non_private_outputs(self):
        root = self.root
        with self.assertRaisesRegex(ValueError, "overlapping"):
            runner.guard([root/"out", root/"out/cache"], [])
        with self.assertRaisesRegex(ValueError, "overlapping"):
            runner.guard([root/"saves/new", root/"test-cache"], [root/"saves"])
        with patch.object(runner.subprocess, "run", side_effect=RuntimeError("guard")):
            with self.assertRaisesRegex(RuntimeError, "guard"):
                runner.run(self.args)
        self.assertFalse(self.args.folder.exists())
        self.assertFalse(self.args.cache.exists())

    def test_only_own_cache_restored_and_cannot_overlap(self):
        a = self.args
        with self.assertRaisesRegex(ValueError, "dedicated"):
            with runner.use_cache(a.history, a.history):
                self.fail("adopted existing cache")
        with runner.use_cache(a.cache, a.history) as before:
            with self.assertRaises(FileExistsError):
                with runner.use_cache(a.cache, a.history):
                    self.fail("overlapping writers")
            p = a.cache/"pipelines"/runner.HISTORY[0]
            p.write_bytes(b"learned")
            sentinel = p.parent/"unrelated"
            sentinel.write_text("retained")
        with runner.use_cache(a.cache, a.history) as after:
            self.assertEqual(before, after)
            self.assertEqual(runner.digest(p), before[p.name])
            self.assertEqual(sentinel.read_text(), "retained")

    def test_precompile_never_copies_a_save_or_loads_the_title(self):
        a = self.args
        a.game = a.seed = a.saves = None
        a.mode = "precompile"
        with (patch.object(runner.subprocess, "run"),
              patch.object(runner.subprocess, "Popen", side_effect=RuntimeError("offline"))):
            with self.assertRaisesRegex(RuntimeError, "offline"):
                runner.run(a)
        manifest = json.loads((a.folder/"manifest.json").read_text())
        self.assertEqual(manifest["args"], [str(a.exe), "precompile"])
        self.assertNotIn("VINT_GAME_DIR", manifest["env"])
        self.assertEqual(list((a.folder/"data").iterdir()), [])

    def test_profile_identifies_unmodified_seed(self):
        a = self.args
        a.mode = "profile"
        before = runner.snapshot(a.seed)
        with (patch.object(runner.subprocess, "run"),
              patch.object(runner.subprocess, "Popen", side_effect=RuntimeError("offline"))):
            with self.assertRaisesRegex(RuntimeError, "offline"):
                runner.run(a)
        manifest = json.loads((a.folder/"manifest.json").read_text())
        self.assertEqual(manifest["seed_sha256"],
                         runner.hashlib.sha256(json.dumps(before, sort_keys=True).encode()).hexdigest())

    def test_only_edits_the_independent_copy_and_records_failures(self):
        a = self.args
        a.card_budget = 8192
        original = runner.snapshot(a.seed)
        with (patch.object(runner.subprocess, "run") as guard,
              patch.object(runner.subprocess, "Popen", side_effect=RuntimeError("trial launch"))):
            with self.assertRaisesRegex(RuntimeError, "trial launch"):
                runner.run(a)
        self.assertIn("guard", guard.call_args.args[0])
        self.assertEqual(runner.snapshot(a.seed), original)
        self.assertTrue((a.folder/"verified").is_file())
        cfg = (a.folder/"data/example/settings.ini").read_bytes()
        self.assertIn(b"upscaler_mode = native\r\n", cfg)
        self.assertIn(b"resolution = 3840x2160\r\n", cfg)
        self.assertIn(b"frame_pacing = smooth\r\n", cfg)
        self.assertIn(b"frame_gen = off\r\n", cfg)
        self.assertIn(b"other = keep\r\n", cfg)
        manifest = json.loads((a.folder/"manifest.json").read_text())
        self.assertEqual(manifest["sha256"], runner.digest(a.exe))
        self.assertIn("ps5-pro", manifest["args"])
        wrong = dict(manifest, args=[x if x != "ps5-pro" else "series-x" for x in manifest["args"]])
        (a.folder/"manifest.json").write_text(json.dumps(wrong))
        with self.assertRaisesRegex(ValueError, "console profile"):
            runner.settings(a.folder)
        for key in ("VINT_FG_SCHEDULER", "VINT_PERF_OVERLAY", "VINT_FRAME_GENERATION", "VINT_RESOLUTION"):
            wrong = dict(manifest, env=manifest["env"] | {key: "1"})
            (a.folder/"manifest.json").write_text(json.dumps(wrong))
            with self.assertRaises(ValueError):
                runner.settings(a.folder)
        self.assertEqual(manifest["env"]["VINT_DATA_DIR"], str(a.folder/"data"))
        self.assertEqual(manifest["args"][2], str(a.game))
        self.assertEqual(manifest["args"][-4:], ["--card-budget", "8192", "--", "-skipToIIS"])
        with patch.object(runner.subprocess, "run"), self.assertRaises(FileExistsError):
            runner.run(a)

    def test_detects_source_changes_even_if_the_run_fails(self):
        a = self.args

        def change(*_):
            (a.saves/"one").write_text("changed")

        with (patch.object(runner.subprocess, "run"),
              patch.object(runner, "launch", change),
              self.assertRaisesRegex(ValueError, "saves or seed changed")):
            runner.run(a)
        self.assertFalse((a.folder/"verified").exists())
