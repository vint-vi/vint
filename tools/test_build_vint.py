import os
from pathlib import Path
from types import SimpleNamespace
import json
import tempfile
import unittest
from unittest.mock import patch

import build_vint as build


class GuidedRunner(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="runner tests ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.exe = self.root/"vint.exe"
        self.exe.write_bytes(b"trainer")
        self.args = SimpleNamespace(bench=False, native=False, thin=False, learn=None,
                                    prepare=False, no_pgo=False, cache=self.root,
                                    output=self.root/"package")

    def test_keeps_existing_flags_and_separates_profile_paths(self):
        flags = "--remap-path-prefix=C:/User Home=/user\x1f-Cdebuginfo=0"
        with patch.dict(os.environ, CARGO_ENCODED_RUSTFLAGS=flags), patch.object(build, "run") as run:
            self.args.bench = self.args.native = self.args.thin = True
            profile = f"-Cprofile-use={self.root}/test runner.profdata"
            build.compile_runner(self.root, "use", [profile], self.args)
            command, env = run.call_args.args[0], run.call_args.kwargs["env"]
            self.assertIn("--target", command)
            self.assertIn("bench", command)
            self.assertEqual(env["CARGO_PROFILE_RELEASE_LTO"], "thin")
            self.assertEqual(env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f"),
                             [*flags.split("\x1f"), "-Ctarget-cpu=native", profile])
            self.assertNotIn("RUSTFLAGS", env)
        self.assertEqual(build.flags({"RUSTFLAGS": "-Clto=thin --cfg=one"}, False),
                         ["-Clto=thin", "--cfg=one"])
        for inherited in ("-Cprofile-use=x", "-C profile-generate", "--cfg=vint_pgo_train"):
            with self.assertRaisesRegex(ValueError, "inherited"):
                build.flags({"RUSTFLAGS": inherited}, False)

    def test_default_build_uses_only_the_instrumented_binary_for_training(self):
        final = self.root/"final.exe"
        final.write_bytes(b"release")
        profile = self.root/"test.profdata"
        with patch.object(build, "run"), patch.object(build, "profdata", return_value="llvm"), \
                patch.object(build, "output", return_value="vint 1 (PGO)"), \
                patch.object(build, "compile_runner", side_effect=[self.exe, final]) as compile_, \
                patch.object(build, "training_profile", return_value=("offline", profile)) as train:
            build.build(self.args)
        self.assertEqual(compile_.call_count, 2)
        first, second = [c.args for c in compile_.call_args_list]
        self.assertIn("--cfg=vint_pgo_train", first[2])
        self.assertEqual(second[2], [f"-Cprofile-use={profile}"])
        train.assert_called_once_with(self.root, "llvm", self.exe, None)
        self.assertEqual((self.args.output/"final.exe").read_bytes(), b"release")
        self.assertFalse((self.args.output/"vint.exe").exists())

    def test_no_pgo_uses_no_tools_and_version_mismatch_does_not_publish(self):
        self.args.no_pgo = True
        with patch.object(build, "run"), patch.object(build, "profdata") as tool, \
                patch.object(build, "output", return_value="vint 1 (standard)") as version, \
                patch.object(build, "compile_runner", return_value=self.exe) as compile_:
            build.build(self.args)
            tool.assert_not_called()
            compile_.assert_called_once_with(self.root, "plain", [], self.args)
            version.return_value = "vint 1 (PGO training)"
            self.exe.write_bytes(b"wrong")
            with self.assertRaisesRegex(ValueError, "mode"):
                build.build(self.args)
            self.assertEqual((self.args.output/"vint.exe").read_bytes(), b"trainer")

    def test_personal_training_requires_explicit_stop_and_matching_executables(self):
        session = self.root/"capture"
        (session/"bin").mkdir(parents=True)
        (session/"bin/vint.exe").write_bytes(self.exe.read_bytes())
        (session/"trainer.sha256").write_text(build.digest(self.exe))
        raw = session/"personal.profraw"
        raw.write_bytes(b"automatic exit profile")
        with self.assertRaisesRegex(ValueError, "completed capture"):
            build.personal_profile("llvm", self.exe, session)
        (session/"capture.complete").write_text("300")
        (session/"bin/vint.exe").write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "training build changed"):
            build.personal_profile("llvm", self.exe, session)
        (session/"bin/vint.exe").write_bytes(self.exe.read_bytes())
        def merge(command):
            self.assertEqual(command[:4], ["llvm", "merge", raw, "-o"])
            command[-1].write_bytes(b"verified")
        with patch.object(build, "run", side_effect=merge), patch.object(build, "verify_profile") as check:
            source, profile = build.personal_profile("llvm", self.exe, session)
            check.assert_called_once()
            self.assertEqual(source, "personal")
            self.assertEqual(profile.stem, build.digest(profile))
        self.assertFalse((self.root/"profiles").exists())

    def test_personal_finish_does_not_relink_or_use_a_cached_walk(self):
        self.args.session = self.root/"session"
        final = self.root/"vint.exe"
        final.write_bytes(b"optimized")
        with patch.object(build, "run"), patch.object(build, "profdata", return_value="llvm"), \
                patch.object(build, "output", return_value="vint 1 (PGO)"), \
                patch.object(build, "compile_runner", return_value=final) as compile_, \
                patch.object(build, "personal_profile", return_value=("personal", self.root/"personal.profdata")) as learn:
            build.build(self.args)
        learn.assert_called_once_with("llvm", self.root/"train"/build.TARGET/"release/vint.exe", self.args.session)
        self.assertEqual(compile_.call_count, 1)
        self.assertEqual(compile_.call_args.args[1], "use")
        self.assertEqual((self.args.session/"result/vint.exe").read_bytes(), b"optimized")

    def test_profile_validation(self):
        for summary in ("", "Total functions: 2\nMaximum function count: 1",
                        "Instrumentation level: IR\nMaximum function count: 0"):
            with patch.object(build, "output", return_value=summary), self.assertRaises(ValueError):
                build.verify_profile("tool", self.root)
        with patch.object(build, "output", return_value="Instrumentation level: IR\nMaximum function count: 1"):
            build.verify_profile("tool", self.root)

    def test_learn_multiple_complete_walks_and_invalidate_by_identity(self):
        def merge(cmd, **kwargs):
            if cmd[0] == self.exe:
                Path(kwargs["env"]["LLVM_PROFILE_FILE"]).write_bytes(b"offline")
            else:
                self.assertTrue(all("discard" not in str(f) for f in cmd))
                self.assertEqual(cmd[1], "merge")
                files = [p for p in cmd[2:-2] if p != "--sparse"]
                cmd[-1].write_bytes(b"".join(p.read_bytes() for p in files))

        walks = []
        for i in range(2):
            p = self.root/f"walk-{i}"
            walks.append(p)
            p.mkdir()
            (p/"manifest.json").write_text(json.dumps(dict(mode="train", sha256=build.digest(self.exe))))
            (p/"walk.profraw").write_bytes(f"walk{i}".encode())
            (p/"discard.profraw").write_bytes(b"unwanted")
            with self.assertRaisesRegex(ValueError, "incomplete"):
                build.walk_input(p, build.digest(self.exe))
            (p/"walk.json").write_text("{}")
            (p/"verified").touch()
        with patch.object(build, "verify_profile"), patch.object(build, "run", side_effect=merge) as run:
            kind, learned = build.training_profile(self.root, "llvm", self.exe, walks)
            self.assertEqual(kind, "indoor")
            self.assertEqual(learned.read_bytes(), b"walk0walk1")
            self.assertEqual(build.training_profile(self.root, "llvm", self.exe, None), (kind, learned))
            self.assertEqual(run.call_count, 1)
            learned.write_bytes(b"corrupt")
            with self.assertRaisesRegex(ValueError, "changed"):
                build.training_profile(self.root, "llvm", self.exe, None)
            self.exe.write_bytes(b"different trainer")
            with self.assertRaisesRegex(ValueError, "exact"):
                build.training_profile(self.root, "llvm", self.exe, walks)
            kind, auto = build.training_profile(self.root, "llvm", self.exe, None)
            self.assertEqual((kind, auto.read_bytes()), ("offline", b"offline"))
            self.assertIn("--sparse", run.call_args.args[0])
            run.reset_mock()
            self.assertEqual(build.training_profile(self.root, "llvm", self.exe, None),
                             ("offline", auto))
            run.assert_not_called()

    def test_learn_requires_every_pass_of_the_virage_track(self):
        folder = self.root/"track"
        report = folder/"runs/one/run.json"
        report.parent.mkdir(parents=True)

        def write(states=("contaminated", "complete"), track="virage-reference", exe=self.exe):
            report.write_text(json.dumps(dict(
                build=dict(executable_sha256=build.digest(exe)), status=states[0], track=dict(name=track),
                passes=[dict(status=s) for s in states])))

        def merge(cmd, **kwargs):
            self.assertIn("--sparse", cmd)
            cmd[-1].write_bytes(b"merged" + cmd[-3].read_bytes())

        learn = lambda folders=(folder,): build.training_profile(self.root, "llvm", self.exe, folders)
        write()
        (folder/"virage.profraw").write_bytes(b"counts")
        with self.assertRaisesRegex(ValueError, "before the trainer"):
            learn()
        (folder/"virage.complete").write_text("400")
        for bad in (dict(states=("failed", "not_run")), dict(states=("complete", "failed")), dict(track="jason-house")):
            write(**bad)
            with self.assertRaisesRegex(ValueError, "every pass"):
                learn()
        other = self.root/"other.exe"
        other.write_bytes(b"other")
        write(exe=other)
        with self.assertRaisesRegex(ValueError, "exact"):
            learn()
        write()
        with self.assertRaisesRegex(ValueError, "not both"):
            learn((folder, self.root))
        with patch.object(build, "verify_profile"), patch.object(build, "run", side_effect=merge):
            kind, profile = learn()
            self.assertEqual((kind, profile.read_bytes()), ("virage", b"mergedcounts"))
            self.assertEqual(build.training_profile(self.root, "llvm", self.exe, None), (kind, profile))
        (folder/"runs/two").mkdir()
        (folder/"runs/two/run.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "one VIrage run"):
            learn()

    def test_saved_profile_is_named_by_its_digest_and_never_replaced_silently(self):
        profile = self.root/"new.profdata"
        profile.write_bytes(b"counts")
        named = profile.rename(self.root/f"{build.digest(profile)}.profdata")
        with patch.object(build, "verify_profile") as check:
            self.assertEqual(build.saved_profile("llvm", named), ("saved", named.resolve()))
            check.assert_called_once()
            for bad, reason in ((Path("a.profdata"), "full path"), (build.ROOT/"a.profdata", "outside"),
                                (self.root/"none.profdata", "missing")):
                with self.assertRaisesRegex(ValueError, reason):
                    build.saved_profile("llvm", bad)
            named.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                build.saved_profile("llvm", named)
        self.args.profile, self.args.learn = named, [self.root]
        with patch.object(build, "run"), self.assertRaisesRegex(ValueError, "every other kind"):
            build.build(self.args)

    def test_stale_counts_stop_a_saved_profile_before_the_runner_is_replaced(self):
        def warn(name, count):
            return (f"warning: a.profdata: function control flow change detected (hash mismatch) {name} "
                    f"Hash = 12 up to {count} count discarded\n")

        self.args.profile = self.root/"saved.profdata"
        final = self.root/"vint.exe"
        # The same function can be reported by more than one crate.
        for log, passes in (("", True), (warn("f", 30) + warn("f", 30) + warn("g", 20), True),
                            (warn("f", 40) + warn("g", 20), False), ("(hash mismatch) new wording", False)):
            def compile_(work, name, extra, args, runner):
                self.assertEqual((name, extra[0]), ("use", f"-Cprofile-use={self.args.profile}"))
                runner(["cargo"], env={})
                return final

            self.args.output = self.root/f"out-{len(log)}"
            with patch.object(build, "run"), patch.object(build, "profdata", return_value="llvm"), \
                    patch.object(build, "saved_profile", return_value=("saved", self.args.profile)), \
                    patch.object(build, "run_logged", return_value=log), \
                    patch.object(build, "check_names"), \
                    patch.object(build, "compile_runner", side_effect=compile_), \
                    patch.object(build, "output", side_effect=lambda cmd, **_:
                                 "Total count: 1000\n" if "show" in cmd else "vint 1 (PGO)"):
                if passes:
                    build.build(self.args)
                else:
                    with self.assertRaisesRegex(ValueError, "stale|out of date"):
                        build.build(self.args)
            self.assertEqual((self.args.output/"vint.exe").exists(), passes)

    def test_profile_from_other_build_settings_is_refused(self):
        shown = "Counters:\n  _RNvCsAb1_8vint_gpu4copy:\n    Hash: 0x1\n  a.rs;_RNvCsQz9_4core3cmp:\n"
        built = lambda name: f"warning: x: {build.UNPROFILED}{name} Hash = 1 up to 0 count discarded\n"
        with patch.object(build, "output", return_value=shown):
            build.check_names("llvm", "p", built("_RNvCsAb1_8vint_gpu4draw") + built("_RNvCsZz_4vint4main"))
            for log in ("", built("_RNvCsOther_8vint_gpu4copy"), built("_RNvCsAb1_8vint_hle4copy")):
                with self.assertRaisesRegex(ValueError, "do not match"):
                    build.check_names("llvm", "p", log)

    def test_logged_command_returns_messages_and_fails_on_error(self):
        code = "import sys; print('warning: one', file=sys.stderr); sys.exit(int(sys.argv[1]))"
        with patch.object(build.sys, "stderr"):
            self.assertEqual(build.run_logged([build.sys.executable, "-c", code, "0"], None), "warning: one\n")
            with self.assertRaises(build.subprocess.CalledProcessError):
                build.run_logged([build.sys.executable, "-c", code, "3"], None)


if __name__ == "__main__":
    unittest.main()
