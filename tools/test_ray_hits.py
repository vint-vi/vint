#!/usr/bin/env python3
"""A ray query's hit getters are read only behind a test that it hit.

On a miss D3D12 leaves every Committed* getter but the status and the ray's t undefined, and the AMD
driver reads some of them through a pointer it never set: a page fault that stops the card.
"""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCES = sorted([*(ROOT / 'shaders').rglob('*.hlsl*'), *(ROOT / 'crates/vint-gpu/src').rglob('*.hlsl*')])

COMMENT = re.compile(r'//[^\n]*|/\*.*?\*/', re.S)
TOKEN = re.compile(r'[{};]|\bif\s*\(|\b(?P<query>\w+)\s*\.\s*Committed(?!Status\b|RayT\b)\w+\s*\(')
STATUS = re.compile(r'\b(\w+)\s*\.\s*CommittedStatus\s*\(\s*\)')
HIT = re.compile(r'\s*==\s*(?:1u?|COMMITTED_TRIANGLE_HIT)\b')
KEPT = re.compile(r'\b(\w+)\s*=\s*(\w+)\s*\.\s*CommittedStatus\s*\(\s*\)([^;]*);')


def unguarded(text):
    """The lines that read a hit getter of a query outside a block entered only on its hit."""
    text = COMMENT.sub(lambda m: re.sub(r'[^\n]', ' ', m[0]), text)
    # The names given a query's status, or whether it hit, by where they are given it.
    given = [(m.end(), m[1], m[2], bool(HIT.fullmatch(m[3].rstrip()))) for m in KEPT.finditer(text)]

    def hits(condition, at):
        """The queries a true `condition` says hit: its terms joined by && alone."""
        found = set()
        kept = {name: (query, is_hit) for end, name, query, is_hit in given if end <= at}
        if '||' in condition or '?' in condition:
            return found
        for term in condition.split('&&'):
            term = term.strip()
            while term.startswith('(') and term.endswith(')') and balanced(term[1:-1]):
                term = term[1:-1].strip()
            m = STATUS.match(term)
            if m and HIT.fullmatch(term[m.end():]):
                found.add(m[1])
            m = re.match(r'\w+', term)
            if m and m[0] in kept:
                query, is_hit = kept[m[0]]
                rest = term[m.end():]
                if (is_hit and not rest) or (not is_hit and HIT.fullmatch(rest)):
                    found.add(query)
        return found

    bad, blocks = [], []  # for each open block, the queries that hit inside it
    pending = set()  # those of an `if` whose block or single statement comes next
    end = 0
    for m in TOKEN.finditer(text):
        if m['query']:
            condition = m.start() < end  # inside an if's own brackets: only what is around it counts
            if not any(m['query'] in b for b in blocks) and (condition or m['query'] not in pending):
                bad.append(text.count('\n', 0, m.start()) + 1)
        elif m.start() < end:
            continue
        elif m[0] == '{':
            blocks.append(pending)
            pending = set()
        elif m[0] == '}':
            blocks and blocks.pop()
        elif m[0] == ';':
            pending = set()
        else:
            end = closing(text, m.end() - 1)
            pending = pending | hits(text[m.end():end], m.start())
    return bad


def balanced(text):
    depth = 0
    for c in text:
        depth += (c == '(') - (c == ')')
        if depth < 0:
            return False
    return depth == 0


def closing(text, start):
    depth = 0
    for i in range(start, len(text)):
        depth += (text[i] == '(') - (text[i] == ')')
        if depth == 0:
            return i
    raise ValueError('an if without its closing bracket')


class RayHits(unittest.TestCase):
    def test_the_check_tells_a_guarded_read_from_an_unguarded_one(self):
        self.assertEqual(unguarded('uint s = q.CommittedStatus(); uint p = q.CommittedPrimitiveIndex();'), [1])
        self.assertEqual(unguarded('if (q.CommittedStatus() == 1u) { } p = q.CommittedPrimitiveIndex();'), [1])
        self.assertEqual(unguarded('if (q.CommittedStatus() == 1u) { } else { p = q.CommittedPrimitiveIndex(); }'), [1])
        self.assertEqual(unguarded('if (r.CommittedStatus() == 1u) { p = q.CommittedPrimitiveIndex(); }'), [1])
        self.assertEqual(unguarded('if (q.CommittedStatus() == 1u || x) { p = q.CommittedPrimitiveIndex(); }'), [1])
        self.assertEqual(unguarded('if (q.CommittedStatus() != 1u) p = q.CommittedPrimitiveIndex();'), [1])
        self.assertEqual(unguarded('uint s = q.CommittedStatus(); float t = q.CommittedRayT();'), [])
        self.assertEqual(unguarded('uint s = q.CommittedStatus(); [branch] if (s == 1u) { p = q.CommittedPrimitiveIndex(); }'), [])
        self.assertEqual(unguarded('if (x && q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) p = q.CommittedPrimitiveIndex();'), [])
        self.assertEqual(unguarded('bool h = q.CommittedStatus() == 1u; if (h) { if (y) { p = q.CommittedPrimitiveIndex(); } }'), [])
        self.assertEqual(unguarded('bool h; h = q.CommittedStatus() == 1u; p = h ? q.CommittedPrimitiveIndex() : 0u;'), [1])

    def test_every_shader_reads_a_hit_only_when_there_is_one(self):
        self.assertTrue(SOURCES)
        bad = {str(p.relative_to(ROOT)): lines for p in SOURCES if (lines := unguarded(p.read_text(encoding='utf-8')))}
        self.assertEqual(bad, {})


if __name__ == '__main__':
    unittest.main()
