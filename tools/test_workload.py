"""Runner tests use synthetic timings and never open a device."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import workload


OK = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out"
SAMPLE = "VINT_SAMPLE copies 1 10\n"


class WorkloadTests(unittest.TestCase):
    def test_offscreen_checks_have_unique_outputs_and_isolated_overrides(self):
        labels = [case[0] for case in workload.CASES]
        self.assertEqual(len(labels), len(set(labels)))
        self.assertEqual(labels[0], "cpu")
        cases = {label: (phases, settings) for label, _, phases, settings in workload.CASES}
        for label in ("tiled-temporal", "tiled-masks", "products", "ray-classes"):
            self.assertEqual(cases[label], ((), {}))
        self.assertEqual(cases["plane-pair"], ((), {"VINT_NATIVE_PLANE_PAIR": "1"}))
        self.assertEqual(cases["panel-source"], ((), {"VINT_NATIVE_PANEL_SOURCE": "1"}))
        self.assertEqual(cases["hustler-gi"], ((), {}))
        self.assertEqual(cases["hustler-masks"], ((), {}))
        self.assertEqual(cases["hustler-constants"], ((), {"VINT_HUSTLER_CONSTANTS": "1"}))
        self.assertEqual(cases["panel-upload"], ((), {"VINT_NATIVE_PANEL_UPLOAD": "1"}))

    def test_requires_exactly_one_success_even_for_untimed_checks(self):
        with self.assertRaises(ValueError):
            workload.parse(OK.replace("1 passed", "0 passed"), (), 1)
        self.assertEqual(workload.parse(OK, (), 1), {})

    def test_requires_complete_positive_ordered_samples(self):
        self.assertEqual(workload.parse(SAMPLE + OK, ["copies"], 1), {"copies": [10]})
        for lines in ("", SAMPLE * 2, SAMPLE.replace("1 10", "2 10"),
                      SAMPLE.replace("10", "0"), SAMPLE.replace("copies", "uploads")):
            with self.subTest(lines=lines), self.assertRaises(ValueError):
                workload.parse(lines + OK, ["copies"], 1)

    def test_compare_matches_settings_and_uses_raw_medians(self):
        current = dict(settings={"profile": "iterate"}, samples_ns={"copies": [5, 9, 500]})
        old = dict(settings=current["settings"], binary_sha256="a" * 64, samples_ns={"copies": [5, 10, 15]})
        self.assertEqual(workload.compare(current, old), {"copies": -10.0})
        for mismatch in ({"settings": {"profile": "release"}}, {"samples_ns": {}}, {"binary_sha256": ""},
                         {"samples_ns": {"copies": [1, 2]}}, {"samples_ns": {"copies": [1, 0, 1]}}):
            with self.subTest(mismatch=mismatch), self.assertRaises(ValueError):
                workload.compare(current, old | mismatch)

    def test_cpu_default_is_isolated_and_discards_parent_switches(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "fake.exe"
            binary.write_bytes(b"test")
            output = "".join(SAMPLE.replace("copies", p) for p in workload.CPU) + OK
            with (patch.dict(os.environ, VINT_DATA_DIR="live", VINT_ONE_QUEUE="1"),
                  patch.object(workload, "build", return_value=binary),
                  patch("subprocess.check_output", return_value="rustc"),
                  patch("subprocess.run", return_value=subprocess.CompletedProcess([], 0, output)) as run):
                report = workload.run("iterate", False, 1)
            self.assertEqual(set(report["samples_ns"]), set(workload.CPU))
            self.assertEqual(run.call_count, 2)  # guard, CPU
            call = run.call_args
            self.assertEqual(call.args[0][:3], [binary, "--exact", "workload::cpu"])
            env = call.kwargs["env"]
            self.assertNotIn("VINT_ONE_QUEUE", env)
            self.assertEqual(Path(env["VINT_DATA_DIR"]), call.kwargs["cwd"] / "data")
            self.assertFalse(call.kwargs["cwd"].exists())

    def test_hardware_failure_cannot_be_scored(self):
        samples = "VINT_SAMPLE record 1 100\n" + OK
        for result in (subprocess.CompletedProcess([], 1, samples), subprocess.CompletedProcess([], 0, samples),
                       subprocess.TimeoutExpired("gpu", 60)):
            with (tempfile.TemporaryDirectory() as tmp, patch("subprocess.run", side_effect=[result]),
                  self.assertRaises(ValueError)):
                workload.run_case("fake", Path(tmp), workload.CASES[1], 1, {})

    def test_hardware_requires_verified_samples_and_adapter(self):
        output = "VINT_ADAPTER test card\nVINT_SAMPLE record 1 100\n" + OK
        with (tempfile.TemporaryDirectory() as tmp,
              patch("subprocess.run", return_value=subprocess.CompletedProcess([], 0, output))):
            result = workload.run_case("fake", Path(tmp), workload.CASES[1], 1, {})
        self.assertEqual(result, ({"record": [100]}, ["test card"]))


if __name__ == "__main__":
    unittest.main()
