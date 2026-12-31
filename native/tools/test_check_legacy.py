"""Tests of the contract and runtime-switch checks in check_legacy.py (run: python -m unittest tools/test_check_legacy.py)."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_legacy as c  # noqa: E402


class UnknownInImplementedContract(unittest.TestCase):
    def test_implemented_with_unknown_field_fails(self):
        text = "# X\n\nStatus: implemented, unreviewed\n\n- Purpose: **Unknown**\n"
        self.assertEqual([n for n, _ in c.unknown_lines(text)], [5])

    def test_draft_is_not_checked(self):
        self.assertEqual(c.unknown_lines("Status: draft\n\n- Purpose: **Unknown**\n"), [])
        self.assertEqual(c.unknown_lines("Status: partly implemented\n\n- Q: Unknown\n"), [])

    def test_refusal_names_and_prose_are_not_open_fields(self):
        text = "Status: implemented\n\n`texture-unknown-key`, `-unknown-base`; an unknown shape is refused.\n"
        self.assertEqual(c.unknown_lines(text), [])

    def test_lowercase_field_value_counts(self):
        self.assertEqual(len(c.unknown_lines("Status: implemented\n\n| Readback | unknown |\n- Size: unknown\n")), 2)


class RuntimeSwitch(unittest.TestCase):
    def hits(self, path, line):
        return "runtime-switch" in c.scan_line(path, line)

    def test_scope_refuses_every_read(self):
        self.assertTrue(self.hits("crates/enginehook-d3d12/src/a.rs", 'std::env::var("ENGINEHOOK_LOG_FILE")'))

    def test_launcher_picture_and_pad_names_are_scoped_to_their_owners(self):
        owners = {
            "apps/enginehook/src/run/mod.rs": "VINT_THEME_BG VINT_THEME_ACCENT VINT_EXPOSURE VINT_FSR_FG_VERSION",
            "crates/enginehook-pads/src/settings.rs": "VINT_DS_TRIGGER_STRENGTH",
            "crates/enginehook-pads/src/haptics/mod.rs": "VINT_DS_HAPTICS VINT_HAPTICS_GAIN_DB",
        }
        for owner, names in owners.items():
            for name in names.split():
                for path in [*owners, "crates/enginehook-d3d12/src/picture.rs"]:
                    self.assertEqual(self.hits(path, f"std::env::var({name})"), owner != path)
                self.assertTrue(self.hits(owner, 'std::env::var(VINT_UNLISTED)'))

    def test_a_read_by_a_bare_name_is_refused_at_its_import(self):
        for path in ("crates/enginehook-d3d12/src/a.rs", "crates/enginehook-hle/src/a.rs"):
            self.assertTrue(self.hits(path, "use std::env::var;"))
            self.assertTrue(self.hits(path, "use std::env::{args, var_os};"))
            self.assertTrue(self.hits(path, "    use env::vars;"))
            self.assertFalse(self.hits(path, "use std::env::{args, temp_dir};"))
            self.assertFalse(self.hits(path, "use std::env;"))
            self.assertFalse(self.hits(path, "use std::env::consts::ARCH; // var"))
        self.assertTrue(self.hits("crates/enginehook-d3d12/src/a.rs", "for (k, v) in std::env::vars() {"))
        self.assertFalse(self.hits("crates/enginehook-hle/tests/a.rs", "use std::env::var;"))

    def test_other_product_source_takes_listed_names_only(self):
        path = "crates/enginehook-hle/src/a.rs"
        self.assertFalse(self.hits(path, 'std::env::var_os("ENGINEHOOK_LOG_FILE")'))
        self.assertTrue(self.hits(path, 'std::env::var_os("ENGINEHOOK_NEW_PATH")'))
        self.assertTrue(self.hits(path, "std::env::var(name)"))
        self.assertTrue(self.hits(path, "std::env::var("))
        self.assertTrue(self.hits(path, "for (k, v) in std::env::vars() {"))
        self.assertTrue(self.hits(path, 'env::var("HOME").or(env::var("ENGINEHOOK_NEW_PATH"))'))

    def test_tests_and_build_scripts_are_not_product_source(self):
        for path in ("crates/enginehook-hle/tests/a.rs", "apps/enginehook/build.rs"):
            self.assertFalse(self.hits(path, "std::env::var(name)"))


class StateWrite(unittest.TestCase):
    LINE = "    std::fs::write(&path, text)?;"

    def test_a_plain_write_or_rename_is_refused(self):
        for line in (self.LINE, "    fs::rename(&tmp, &path)"):
            self.assertTrue(c.state_write("crates/enginehook-keys/src/bindings.rs", line))
        self.assertFalse(c.state_write("crates/enginehook-keys/src/bindings.rs", "    durable::save(&path, text)?;"))

    def test_dumps_tests_and_tools_are_no_state(self):
        for path in ("crates/enginehook-contract/src/durable.rs", "crates/enginehook-d3d12/src/measure/gpu_time/stops.rs",
                     "crates/enginehook-host/src/config_file_tests.rs", "crates/enginehook-hle/src/x/tests/a.rs",
                     "crates/enginehook-adapter/examples/a.rs", "crates/enginehook-decompiler/src/bin/a.rs"):
            self.assertFalse(c.state_write(path, self.LINE), path)

    def test_the_tests_at_the_end_of_a_file_are_left_out(self):
        text = "fn a() {}\n" + self.LINE + "\n#[cfg(test)]\nmod tests {\n" + self.LINE + "\n}\n"
        lines = [("crates/enginehook-host/src/a.rs", n, l) for n, l in enumerate(text.splitlines(), 1)]
        self.assertEqual([n for _, n, _ in c.state_writes(lines, lambda _: text)], [2])

    def test_every_listed_file_is_there(self):
        self.assertEqual([p for p in sorted(c.PLAIN_WRITES) if not (c.ROOT / p).is_file()], [])


if __name__ == "__main__":
    unittest.main()
