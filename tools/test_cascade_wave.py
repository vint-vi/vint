"""Regression checks for the opt-in 64-lane cascade exchange."""
from itertools import permutations
from pathlib import Path
from random import Random
import os
import re
import shutil
import subprocess
import tempfile
import unittest

SHADER = Path(__file__).resolve().parents[1] / "shaders/replace/191ecaed66eea3b1.compute.hlsl"
DXC = os.environ.get("DXC") or shutil.which("dxc")


class CascadeTests(unittest.TestCase):
    def test_lane_coverage_and_votes(self):
        # Any atomic assignment order must cover each pixel exactly once.
        rng = Random(191)
        patterns = [0, (1 << 256)-1, *(1 << n for n in (0, 63, 64, 127, 128, 191, 192, 255))]
        patterns.extend(rng.getrandbits(256) & rng.getrandbits(256) for _ in range(24))
        for order in permutations(range(4)):
            waves = [[64 * block + lane for lane in range(64)] for block in order]
            self.assertEqual(sorted((i % 16, i // 16) for w in waves for i in w),
                             [(x, y) for x in range(16) for y in range(16)])
            for mask in patterns:
                flags = [False] * 4
                for i in range(256):
                    if mask & (1 << i):
                        flags[i >> 6] = True
                for wave in waves:
                    vote = any(mask & (1 << i) for i in wave)
                    self.assertTrue(all(flags[i >> 6] == vote for i in wave))

    @unittest.skipUnless(DXC, "set DXC to the Windows SDK shader compiler")
    def test_shader_interface_and_exchange(self):
        with tempfile.TemporaryDirectory() as directory:
            def compile_shader(variant):
                assembly = Path(directory) / "test.ll"
                flags = ["-D", "VINT_CASCADE_WAVE64=1"] if variant else []
                subprocess.run([DXC, "-nologo", "-T", "cs_6_6", "-E", "main", "-HV", "2021",
                                "-O3", "-Qstrip_reflect", *flags, str(SHADER),
                                "-Fo", str(assembly.with_suffix(".dxil")), "-Fc", str(assembly)],
                               check=True)
                return assembly.read_text(encoding="utf8")

            base, wave = compile_shader(False), compile_shader(True)
            for shader in (base, wave):
                self.assertIn("NumThreads=(256,1,1)", shader)
            self.assertIn("WaveSize=64", wave)
            self.assertNotIn("WaveSize=64", base)
            self.assertEqual(base.count("call void @dx.op.barrier"), 3)
            self.assertEqual(wave.count("call void @dx.op.barrier"), 1)
            self.assertEqual(wave.count("call i1 @dx.op.waveAnyTrue"),
                             base.count("call i1 @dx.op.waveAnyTrue") + 2)
            def bindings(shader):
                return re.findall(r"^; [^\n]*\s+(?:cb|t|u|s)\d+(?:,space\d+)?\s+\d+\s*$",
                                  shader, re.MULTILINE)
            self.assertTrue(bindings(base))
            self.assertEqual(bindings(base), bindings(wave))


if __name__ == "__main__":
    unittest.main()
