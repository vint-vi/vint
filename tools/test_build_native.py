"""Check the independent build without installing toolchains or touching the title."""
import os
from pathlib import Path
import unittest
from unittest.mock import patch

import build_native


class NativeBuildTests(unittest.TestCase):
    @patch("build_native.subprocess.run")
    @patch("build_native.subprocess.check_output")
    @patch("build_native.shutil.which", return_value="rustup")
    def test_uses_native_workspace_pinned_compiler_and_config(self, which, output, run):
        cargo = Path("toolchain/bin/cargo.exe")
        output.side_effect = [str(cargo) + "\n", "rustc 1.100.1 (test)"]
        run.return_value.returncode = 17
        with patch.dict(os.environ, {"RUSTFLAGS": "other", "CARGO_ENCODED_RUSTFLAGS": "other"}):
            self.assertEqual(build_native.build(), 17)
            self.assertEqual(os.environ["RUSTFLAGS"], "other")
        self.assertEqual(output.call_args_list[0].args[0], ["rustup", "which", "--toolchain", "1.100.1", "cargo"])
        cmd, options = run.call_args.args[0], run.call_args.kwargs
        self.assertEqual(cmd, [str(cargo), "build", "--release", "--offline", "--locked", "--bin", "vint-native"])
        self.assertEqual(options["cwd"], Path(__file__).resolve().parents[1] / "native")
        env = options["env"]
        self.assertNotIn("RUSTFLAGS", env)
        self.assertNotIn("CARGO_ENCODED_RUSTFLAGS", env)
        self.assertEqual(env["RUSTC"], str(cargo.with_name("rustc.exe")))
        self.assertEqual(env["CARGO_NET_OFFLINE"], "true")

    @patch("build_native.subprocess.run")
    @patch("build_native.subprocess.check_output", return_value="rustc 1.100.1 (test)")
    @patch("build_native.shutil.which", return_value=None)
    def test_runtime_does_not_follow_a_shared_cargo_directory(self, which, output, run):
        shared = build_native.NATIVE.parent / "target"
        for override in ("", "separate-output"):
            with self.subTest(override=override), patch.dict(os.environ, {
                "CARGO_TARGET_DIR": str(shared),
                "CARGO_BUILD_BUILD_DIR": str(shared),
                "VINT_NATIVE_TARGET_DIR": override,
            }):
                build_native.build()
                env = run.call_args.kwargs["env"]
                expected = Path(override or build_native.NATIVE / "target").resolve()
                self.assertEqual(env["CARGO_TARGET_DIR"], str(expected))
                self.assertEqual(env["CARGO_BUILD_BUILD_DIR"], str(expected))
                self.assertEqual(os.environ["CARGO_TARGET_DIR"], str(shared))

    @patch("build_native.subprocess.run")
    @patch("build_native.subprocess.check_output", return_value="rustc 1.100.1 (test)")
    @patch("build_native.shutil.which", return_value=None)
    def test_package_build_remaps_paths_and_keeps_native_cpu_flags(self, which, output, run):
        target = (build_native.NATIVE.parent.parent / "separate native target").resolve()
        with patch.dict(os.environ, {"VINT_NATIVE_TARGET_DIR": str(target), "RUSTFLAGS": "untrusted"}):
            build_native.build(for_package=True)
        env = run.call_args.kwargs["env"]
        self.assertNotIn("RUSTFLAGS", env)
        flags = env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        self.assertEqual(flags[:2], ["-C", "target-cpu=x86-64-v3"])
        for old, new in ((target, "/build"), (build_native.NATIVE.parent, "/vint"), (Path.home(), "/builder")):
            self.assertIn(f"--remap-path-prefix={old}={new}", flags)
        self.assertEqual(env["CARGO_PROFILE_RELEASE_DEBUG"], "0")
        self.assertEqual(env["CARGO_NET_OFFLINE"], "true")

    @patch("build_native.subprocess.run")
    def test_refuses_the_vint_target_even_as_an_explicit_override(self, run):
        shared = build_native.NATIVE.parent / "target"
        with patch.dict(os.environ, {"VINT_NATIVE_TARGET_DIR": str(shared)}):
            with self.assertRaisesRegex(RuntimeError, "separate"):
                build_native.build()
        run.assert_not_called()

    @patch("build_native.subprocess.run")
    @patch("build_native.subprocess.check_output", return_value="rustc 1.100.0 (test)")
    @patch("build_native.shutil.which", return_value=None)
    def test_refuses_wrong_standalone_toolchain(self, which, output, run):
        with self.assertRaisesRegex(RuntimeError, "native requires Rust"):
            build_native.build()
        run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
