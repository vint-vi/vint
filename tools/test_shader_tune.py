"""Only synthetic IDs and timings. No device, SDK or previous runs required."""
import tempfile
import unittest
from pathlib import Path

from shader_tune import audit, rank, selection


class ShaderTuningTests(unittest.TestCase):
    def setUp(self):
        self.ms, self.ps, self.cs, self.vs = (c * 16 for c in "abcd")
        kinds = {self.ms: "Ms", self.ps: "Ps", self.cs: "Cs", self.vs: "Vs"}
        self.old = {k: dict(stage=v, dxil="a", bindings="same", status="valid")
                    for k, v in kinds.items()}
        self.new = {k: dict(r, dxil="b") for k, r in self.old.items()}
        self.profile = {f"compute {self.cs}": .6,
                        f"draws: mesh {self.ms} + pixel {self.ps}": .5,
                        f"draws: vertex {self.vs} + pixel {self.ps}": .4,
                        "layer: FSR runtime": 1.5}

    def test_draws_contribute_once_even_when_both_stages_change(self):
        order, total = rank(self.old, self.new, self.profile, set(), 4)
        self.assertEqual(order, [self.ps, self.cs, self.ms, self.vs])
        self.assertAlmostEqual(total, 1.5)
        self.assertEqual(rank(self.old, self.new, self.profile, set(), 1), ([self.ps], .9))

    def test_binding_changes_replacements_and_same_code_are_skipped(self):
        self.new[self.ps]["bindings"] = "changed"
        self.new[self.vs]["dxil"] = "a"
        self.profile[f"draws: vertex {self.ms}"] = 8.
        order, total = rank(self.old, self.new, self.profile, {self.cs}, 10)
        self.assertEqual((order, total), ([self.ms], .5))
        self.assertEqual(selection(order, 0xa00000), f"{self.ms}=10485760")
        self.assertEqual(selection(order, 0x2000000), f"{self.ms}=33554432")
        self.assertEqual(selection([self.cs], 0x4000000), f"{self.cs}=67108864")
        self.assertEqual(selection([self.cs], 0x10000000), f"{self.cs}=268435456")
        self.assertEqual(selection([self.cs], 0x8000000), f"{self.cs}=134217728")
        self.assertEqual(selection([self.cs], 0x20000000), f"{self.cs}=536870912")

    def test_table_mode_only_selects_changed_compute_layouts(self):
        after = {**self.old, self.cs: dict(self.new[self.cs], bindings="table")}
        ids, ms = rank(self.old, after, self.profile, set(), 8, tables=True)
        self.assertEqual((ids, ms), ([self.cs], .6))
        self.assertEqual(selection(ids, 16777216, tables=True), f"{self.cs}=16777216")
        for mask in (16777216, 1048576):
            with self.assertRaises(ValueError):
                selection(ids, mask)
            with self.assertRaises(ValueError):
                selection(ids, mask | 524288, tables=True)
        with self.assertRaises(ValueError):
            rank(self.old, after, self.profile, {self.cs}, 8, tables=True)
        with self.assertRaises(ValueError):
            rank(self.old, after, self.profile, set(), 8)
        after[self.ps] = self.new[self.ps]
        with self.assertRaisesRegex(ValueError, "other stages"):
            rank(self.old, after, self.profile, set(), 8, tables=True)

    def test_validation_regression_or_mismatched_inputs_stop_selection(self):
        self.new[self.ms]["status"] = "invalid"
        with self.assertRaisesRegex(ValueError, "validation"):
            rank(self.old, self.new, self.profile, set(), 1)
        del self.new[self.ms]
        with self.assertRaisesRegex(ValueError, "same input"):
            rank(self.old, self.new, self.profile, set(), 1)
        for mask in (0, -1, 1, 1048576, 4194304, 8388608 | 16):
            with self.assertRaises(ValueError):
                selection([self.ms], mask)

    def test_reader_rejects_duplicate_or_incomplete_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "audit.tsv"
            header = "shader\tstage\tbytes\tdxil\tbindings\tstatus\n"
            row = f"{self.cs}\tCs\t10\t{'1'*64}\t{'f'*64}\tvalid\n"
            p.write_text(header + row)
            self.assertEqual(audit(p)[self.cs]["bindings"], "f"*64)
            for bad in (row, row[:60], row.replace("valid", "error"), "bad\t-"):
                p.write_text(header + row + bad)
                with self.assertRaises(ValueError):
                    audit(p)


if __name__ == "__main__":
    unittest.main()
