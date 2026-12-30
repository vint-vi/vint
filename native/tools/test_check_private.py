"""Tests of check_private.py (run: python -m unittest tools/test_check_private.py).

Fixtures are assembled from pieces (`J(...)`) so this file passes the gate itself.
"""

import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_private as c  # noqa: E402


def J(*parts):
    return "".join(parts)


CHECK = c.Checker()


def cats(line, checker=CHECK):
    return {k for k, _ in checker.scan_line(line)}


class Generic(unittest.TestCase):
    CASES = {
        "user-path": [
            J("C:", "\\Users\\alice\\proj"), J("C:", "/Users/alice/x"),
            J("/c", "/Users/alice/x"), J("/mnt/c", "/Users/alice"), J("C:", "\\\\Users\\\\alice"),
        ],
        "home-path": [J("/ho", "me/alice/src")],
        "sid": [J("S-1-5-", "21-1234567-2345678-3456789-1001")],
        "luid-value": [J("adapter lu", "id=0001", "0001:00000000"), J("const LU", "ID: u32 = 0x0001_0001;")],
        "host-name": [J("DESK", "TOP-AB12CD3")],
        "machine-id": [J("Machine", "Guid = x"), J("XU", "ID: 0x0009000012345678")],
        "private-ip": [J("192.", "168.1.20"), J("10.", "0.0.7"), J("172.", "20.3.4")],
        "cred-url": [J("https://alice:", "s3cret", "@", "host.example/x")],
        "token": [J("gh", "p_", "A" * 36), J("glp", "at-", "x" * 20), J("s", "k-", "a" * 30),
                  J("api_key = ", "\"", "0123456789abcdef" * 2, "\"")],
        "personal-email": [J("alice.smith", "@", "gmail.com")],
    }

    def test_each_category_is_caught(self):
        for cat, lines in self.CASES.items():
            for line in lines:
                with self.subTest(cat=cat, line=line):
                    self.assertIn(cat, cats(line))

    def test_placeholders_and_safe_shapes_pass(self):
        safe = [
            J("C:", "\\Users\\<user>\\x"), J("C:", "/Users/Public/x"), "%USERPROFILE%\\x",
            "<origin-home>/src", "fn uses_rasterizer_ordered_views()", "Windows SDK 10.0.26100.0",
            "version 10.0.22621.1", "127.0.0.1", "luid `[1, 0]`", "luid=<luid>",
            J("enginehook", "@users.noreply.github.com"),
            J("test", "@example.invalid"), J("https://lists.example.org/cfe-commits", "@lists.llvm.org/m.html"),
            "let token = next_token();", "call void @dx.op.barrier(", "let mut xuid = 0;",
            J("noreply", "@github.com"), J("git", "@github.com:org/repo.git"),
        ]
        for line in safe:
            with self.subTest(line=line):
                self.assertEqual(cats(line), set())

    def test_allow_marker_needs_a_reason_and_covers_generic_only(self):
        line = J("10.", "0.0.7")
        self.assertEqual(cats(line + "  // check_private: allow test fixture"), set())
        self.assertIn("private-ip", cats(line + "  // check_private: allow"))
        owner = c.Checker([("private-pattern#1", re.compile("(?i)zorblax"))])
        self.assertIn("private-pattern#1", cats("Zorblax // check_private: allow x", owner))


class Names(unittest.TestCase):
    def test_blocked_file_names(self):
        for p in ["tools/__pycache__/a.cpython-312.pyc", "run.log", "crash.dmp", "x/.env",
                  "a.i64", ".git/info/private-patterns"]:
            with self.subTest(p=p):
                self.assertIn("blocked-file", {k for k, _ in CHECK.scan_name(p)})
        self.assertEqual(CHECK.scan_name("tools/check_private.py"), [])

    def test_name_with_private_literal(self):
        owner = c.Checker([("private-pattern#1", re.compile("(?i)zorblax"))])
        self.assertTrue(owner.scan_name("docs/notes/zorblax-machine.md"))


class Mask(unittest.TestCase):
    def test_match_is_never_echoed(self):
        line = J("path ", "C:", "\\Users\\alice\\x and ", "192.", "168.0.9")
        out = c.mask(line, [s for _, s in CHECK.scan_line(line)])
        self.assertNotIn("alice", out)
        self.assertNotIn("168.0.9", out)


class PrivateFile(unittest.TestCase):
    def test_comments_blank_and_bad_regex(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "private-patterns"
            p.write_text("# owner literals\n\n(?i)zorblax\n(unclosed\n", encoding="utf-8")
            pats, errors = c.load_private(p)
            self.assertEqual([n for n, _ in pats], ["private-pattern#3"])
            self.assertEqual(len(errors), 1)
            self.assertEqual(c.load_private(Path(d) / "missing"), (None, []))


class Message(unittest.TestCase):
    def test_message_mode(self):
        with tempfile.TemporaryDirectory() as d:
            msg = Path(d) / "COMMIT_EDITMSG"
            msg.write_text(J("fix: probe\n\n# DESK", "TOP-AB12CD3 in a comment\n",
                             "seen on DESK", "TOP-XY98ZW7\n",
                             c.SCISSORS, "\n+ 192.", "168.1.1\n"), encoding="utf-8")
            empty = Path(d) / "pp"
            empty.write_text("", encoding="utf-8")
            res = subprocess.run([sys.executable, str(Path(c.__file__)), "--patterns", str(empty),
                                  "--message", str(msg)], capture_output=True, text=True)
            self.assertEqual(res.returncode, 1, res.stdout + res.stderr)
            self.assertIn("commit-message:4: host-name", res.stdout)
            self.assertNotIn("private-ip", res.stdout)
            self.assertNotIn("XY98ZW7", res.stdout)


if __name__ == "__main__":
    unittest.main()
