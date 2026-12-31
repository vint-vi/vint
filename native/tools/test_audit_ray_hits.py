"""Synthetic tests for the read-only, final-bytecode ray checker."""
import struct
import sys
import tempfile
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from audit_ray_hits import audit, stages, uses_rays  # noqa: E402

TRACE = "call void @dx.op.rayQuery_TraceRayInline(i32 179, i32 %q)"
TEST = """
%s = call i32 @dx.op.rayQuery_StateScalar.i32(i32 184, i32 %q)
%hit = icmp ne i32 %s, 0
"""
BRANCH = "br i1 %hit, label %yes, label %done"
READ = "%p = call i32 @dx.op.rayQuery_StateScalar.i32(i32 210, i32 %q)"
RETURN = "ret void"


def misses(*lines):
    text = "\n".join(("define void @main() {", "entry:", *lines, RETURN, "}"))
    return [m["opcode"] for m in audit(text)["misses"]]


class RayTests(unittest.TestCase):
    def test_select_does_not_guard_its_input(self):
        self.assertEqual(misses(TRACE, TEST, READ, "%v = select i1 %hit, i32 %p, i32 0"), [210])
        self.assertEqual(misses(TRACE, READ.replace("210", "200")), [200])
        self.assertEqual(misses(TRACE, TEST, READ.replace("210", "204")), [])  # Candidate.

    def test_conditional_branch_must_guard_the_same_query(self):
        tail = ["br label %done", "done:"]
        self.assertEqual(misses(TRACE, TEST, BRANCH, "yes:", READ, *tail), [])
        self.assertEqual(misses(TRACE, TEST, BRANCH, "yes:", *tail, READ), [210])
        self.assertEqual(misses(TRACE, TEST, BRANCH, "yes:", READ.replace("%q", "%other"), *tail), [210])
        self.assertEqual(misses(TRACE, TEST.replace(" ne ", " eq "), BRANCH, "yes:", READ, *tail), [210])

    def test_a_new_trace_kills_the_old_proof(self):
        self.assertEqual(misses(TRACE, TEST, TRACE, BRANCH, "yes:", READ, "br label %done", "done:"), [210])
        self.assertEqual(misses(TRACE, TEST, BRANCH, "yes:", TRACE, READ, "br label %done", "done:"), [210])

    def test_optional_scene_can_only_use_false_as_the_fallback(self):
        body = ["br i1 %scene, label %asked, label %check", "asked:", TRACE, TEST,
                "br label %check", "check:"]
        tail = [BRANCH.replace("%hit", "%ok"), "yes:", READ, "br label %done", "done:"]
        for constant, expected in [("false", []), ("true", [210])]:
            phi = f"%ok = phi i1 [ {constant}, %entry ], [ %hit, %asked ]"
            self.assertEqual(misses(*body, phi, *tail), expected)

    def test_dxc_labels_and_unknown_ray_calls(self):
        text = "\n".join(("define void @main() {", TRACE, TEST, BRANCH,
                          "; <label>:yes    ; preds = %0", READ, "br label %done",
                          "; <label>:done   ; preds = %yes, %0", RETURN, "}"))
        self.assertEqual(audit(text), dict(traces=1, reads=1, misses=[]))
        with self.assertRaises(ValueError):
            audit(text.replace("210", "999"))

    def test_back_edge_can_invalidate_the_proof(self):
        self.assertEqual(misses(TRACE, TEST, BRANCH, "yes:", READ, TRACE,
                                "br i1 %repeat, label %yes, label %done", "done:"), [210])

    def test_switch_is_never_silently_skipped(self):
        with self.assertRaises(ValueError):
            misses("switch i32 %x, label %tail []", "tail:", READ)

    def test_cache_only_counts_the_last_row_for_each_key_and_rejects_a_cut(self):
        head = b"EHPSET\0\0\x01" + bytes(31)
        first = b"\x01" + bytes(16) + struct.pack("<B16sI", 1, b"first", 34)
        last = b"\x01" + bytes(16) + struct.pack("<B16sI", 3, bytes(16), 0)
        content = head + b"".join(struct.pack("<IQ", len(row), 0) + row for row in (first, last))
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp, "0" * 32 + ".index")
            path.write_bytes(content)
            self.assertEqual(stages(path), {"0" * 32: (bytes(16), 0)})
            path.write_bytes(content[:-1])
            with self.assertRaises(ValueError):
                stages(path)

    def test_missing_flags_are_not_a_clean_result(self):
        def shader(flags):
            header = b"DXBC" + bytes(20) + struct.pack("<IIII", 64, 2, 40, 56)
            return header + struct.pack("<4sIQ4sI", b"SFI0", 8, flags, b"DXIL", 0)
        self.assertTrue(uses_rays(shader(0x100000)))
        self.assertFalse(uses_rays(shader(0)))
        with self.assertRaises(ValueError):
            uses_rays(shader(0).replace(b"SFI0", b"????"))


if __name__ == "__main__":
    unittest.main()
