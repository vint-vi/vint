"""Tests of check_card.py (run: python -m unittest tools/test_check_card.py)."""

import sys
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_card as c  # noqa: E402


class Lines(unittest.TestCase):
    TEST = "crates/enginehook-d3d12/src/pipeline/new_tests.rs"

    def kinds(self, path, text):
        return [k for _, k, _ in c.scan(path, text)]

    def test_every_way_to_a_device_is_refused_in_test_code(self):
        for line in (
            "unsafe { D3D12CreateDevice(None::<&IUnknown>, LEVEL, &mut device) };",
            "let a = factory.EnumAdapters1(0);",
            "let a = factory.EnumAdapterByGpuPreference(0, HIGH);",
            "let a = factory.EnumAdapterByLuid(luid);",
            "let a = factory.EnumWarpAdapter();",
            "D3D12GetInterface(&CLSID_D3D12SDKConfiguration, &mut config);",
            "let d = ags::create_device(&library, &adapter, name, level);",
            "let d = open(AdapterRequest::Default, NATIVE);",
            "let d = open(AdapterRequest::Luid(7), NATIVE);",
            "let d = open_pipeline_device(None, false);",
        ):
            for path in (self.TEST, "crates/x/tests/a.rs", "crates/x/examples/a.rs", "crates/x/benches/a.rs", "crates/x/src/new.rs"):
                self.assertEqual(self.kinds(path, line), ["card-ask"], f"{path}: {line}")

    def test_the_helper_and_the_software_forms_pass(self):
        for line in (
            "let d = enginehook_contract::test_card::warp().device();",
            "let d = enginehook_contract::test_card::card().device();",
            "let d = open(AdapterRequest::Software, NATIVE);",
            "// D3D12CreateDevice(None) was here",
            "let a = f.EnumAdapterByLuid(luid); // card-check: allow(reads the name)",
            '#[ignore = "timing; run in release"]',
        ):
            self.assertEqual(self.kinds(self.TEST, line), [], line)
        self.assertEqual(self.kinds("crates/enginehook-test-card/src/open.rs", "D3D12CreateDevice(a, b, c)"), [])

    def test_a_card_mark_has_one_form(self):
        for why in ("needs the GPU", "real adapter and the SDK", "hardware device: run alone", "on the card", "needs a D3D12 adapter"):
            self.assertEqual(self.kinds(self.TEST, f'#[ignore = "{why}"]'), ["card-mark"], why)

    def test_product_files_are_free_outside_their_test_modules(self):
        ask = "D3D12CreateDevice(adapter, level, &mut device);\n"
        path = "crates/enginehook-d3d12/src/device.rs"
        self.assertEqual(self.kinds(path, ask), [])
        text = ask + "#[cfg(test)]\nmod tests {\n" + ask + "}\n"
        self.assertEqual([n for n, _, _ in c.scan(path, text)], [4])
        self.assertEqual(self.kinds(path, "#[cfg(test)]\nmod tests;\n" + ask), [])


class Makers(unittest.TestCase):
    COMMON = "crates/enginehook-d3d12/src/resource/new.rs"

    def kinds(self, path, text):
        return [k for _, k, _ in c.scan(path, text)]

    def test_a_maker_named_in_common_code_is_refused(self):
        for line in (
            "if crate::gpu_build::NVIDIA || crate::gpu_build::INTEL {",
            "let slots = if gpu_build::INTEL { 8 } else { 16 };",
            "use crate::gpu_build::{AGS, NVIDIA};",
            '#[cfg(feature = "nvidia")]',
            '#[cfg(any(feature = "nvidia", feature = "intel"))]',
            '#[cfg(not(feature="intel"))]',
        ):
            for path in (self.COMMON, "apps/enginehook/src/new.rs", "crates/enginehook-adapter/src/texture/new.rs"):
                self.assertEqual(self.kinds(path, line), ["card-maker"], f"{path}: {line}")

    def test_a_fact_of_the_card_and_the_other_names_pass(self):
        for line in (
            "if crate::gpu_build::STAND_IN_TARGETS {",
            "for row in gpu_build::NVIDIA_STAND_INS {",
            "use crate::gpu_build::{AGS, ROOT_DATA_VOLATILE};",
            "Driver::Nvidia => Faults::NVIDIA,",
            '#[cfg(feature = "amd")]',
            "// was: if gpu_build::NVIDIA",
            '("nvidia-device-not-nvidia", "This is the program for NVIDIA cards."),',
        ):
            self.assertEqual(self.kinds(self.COMMON, line), [], line)

    def test_the_facts_the_listed_files_and_the_tests_may_name_one(self):
        line = 'if gpu_build::NVIDIA { one() }\n#[cfg(feature = "intel")]\n'
        for path in (*c.MAKERS, "crates/enginehook-d3d12/src/pipeline/new_tests.rs",
                     "crates/enginehook-d3d12/src/console/pipeline_stream/tests.rs", "crates/x/tests/a.rs",
                     "crates/enginehook-adapter/src/texture/tests_live_shapes.rs"):
            self.assertEqual(self.kinds(path, line), [], path)

    def test_every_listed_file_is_there_and_names_one(self):
        for path in c.MAKERS:
            self.assertRegex((c.ROOT / path).read_text(encoding="utf-8"), c.MAKER, path)


class Manifests(unittest.TestCase):
    BARRIER = '[dev-dependencies]\nenginehook-contract = { workspace = true, features = ["test-card"] }\n'

    def faults(self, text):
        return c.manifest_faults("crates/x/Cargo.toml", tomllib.loads('[package]\nname = "x"\n' + text))

    def test_a_crate_that_reaches_a_device_needs_the_barrier(self):
        for dep in ("[dependencies]\nenginehook-d3d12.workspace = true\n",
                    "[target.'cfg(windows)'.dependencies]\nwindows = { version = \"1\", features = [\"Win32_Graphics_Direct3D12\"] }\n"):
            self.assertEqual(len(self.faults(dep)), 1, dep)
            self.assertEqual(self.faults(dep + self.BARRIER), [])
        self.assertEqual(self.faults("[dependencies]\ntracing = \"1\"\n"), [])

    def test_the_product_never_gets_the_test_feature(self):
        for text in ('[dependencies]\nenginehook-contract = { workspace = true, features = ["test-card"] }\n',
                     '[dependencies]\nenginehook-test-card.workspace = true\n',
                     '[features]\ntelemetry = ["enginehook-contract/test-card"]\n'):
            self.assertEqual(len(self.faults(text)), 1, text)


class Tree(unittest.TestCase):
    def test_the_tree_as_it_is_passes(self):
        sys.argv = ["check_card.py", "--worktree"]
        self.assertEqual(c.main(), 0)


if __name__ == "__main__":
    unittest.main()
