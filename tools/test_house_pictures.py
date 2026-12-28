"""Guard the picture comparison against mismatched benchmark configurations."""
import copy
from pathlib import Path
import json
import tempfile
import unittest

from house_pictures import compare, read
from house_run import switches


class Pictures(unittest.TestCase):
    def setUp(self):
        a = dict(mode="pictures", sha256="exe", fps_cap=60, seed_sha256="seed", history={},
                 game=dict(upscaler_mode="native"), env=switches("pictures", [], "4k-native-pro"))
        self.a = a
        self.b = copy.deepcopy(a)
        self.b["env"].update(VINT_HUSTLER_GI="1", VINT_HUSTLER_REFLECTIONS="1")

    def test_reject_mixed_arms(self):
        compare(self.a, self.b)
        self.b["env"]["VINT_HUSTLER_CONSTANTS"] = "1"
        with self.assertRaisesRegex(ValueError, "unmatched"):
            compare(self.a, self.b)
        del self.b["env"]["VINT_HUSTLER_CONSTANTS"]
        self.b["seed_sha256"] = "wrong"
        with self.assertRaisesRegex(ValueError, "seed_sha256"):
            compare(self.a, self.b)

    def test_reject_unfinished_or_escaped_picture(self):
        with tempfile.TemporaryDirectory() as directory:
            d = Path(directory)
            (d/"verified").write_text("source and seed unchanged")
            (d/"manifest.json").write_text(json.dumps(self.a))
            shot = dict(file="../walk-1.png", scene="sofa", frame=1)
            (d/"pictures.json").write_text(json.dumps([shot]*34))
            with self.assertRaisesRegex(ValueError, "unexpected picture"):
                read(d)
            (d/"pictures.json").write_text("[]")
            with self.assertRaisesRegex(ValueError, "incomplete"):
                read(d)
