"""Fast native compatibility checks. Source ZIPs are only needed for the full CLI audit."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import check_native_mod_sites as audit
from check_native_mod_sites import Region


class ModSiteReview(unittest.TestCase):
    def test_locked_tables_and_bundled_profiles(self):
        summary = audit.audit()
        self.assertIn('76 tables, 1061 native sites, 6830 static mod checks', summary[0])
        self.assertIn('Profile review only', summary[1])
        self.assertIn('85 profile locators unresolved', summary[2])

    def test_changed_site_or_title_requires_a_new_review(self):
        with patch.object(audit, 'SITE_DIGEST', '0' * 64):
            with self.assertRaisesRegex(ValueError, 'Unreviewed native tables'):
                audit.audit()
        with patch.object(audit, 'TITLE', '0' * 64):
            with self.assertRaisesRegex(ValueError, 'Title mismatch'):
                audit.sites()

    def test_fingerprint_includes_auxiliary_files_by_name_and_normalizes_crlf(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'z.toml').write_bytes(b'[[row]]\r\n')
            (root / 'a.toml').write_bytes(b'[[slot]]\n')
            expected = hashlib.sha256(b'a.toml\0[[slot]]\n\0z.toml\0[[row]]\n\0').hexdigest()
            self.assertEqual(audit.sites(root), (2, [], expected))
            (root / 'z.toml').write_bytes(b'[[row]]\n')
            self.assertEqual(audit.sites(root)[2], expected)
            (root / 'z.toml').write_bytes(b'[[other]]\n')
            self.assertNotEqual(audit.sites(root)[2], expected)

    def test_guard_write_intersections_and_adjacent_ranges(self):
        native = [Region('writer', 100, 5, True), Region('probe', 200, 8, False)]
        mods = [Region('left edge', 80, 20, True), Region('right edge', 105, 1, True),
                Region('partial guard', 80, 21, False), Region('alias', 200, 1, False),
                Region('overwrite', 207, 2, True), Region('inner', 104, 1, True)]
        self.assertEqual(set(audit.conflicts(native, mods)),
                         {('partial guard', 'writer'), ('overwrite', 'probe'), ('inner', 'writer')})
        with self.assertRaisesRegex(ValueError, 'Invalid region'):
            Region('empty', 0, 0, True)

    def test_literal_review_checks_inside_a_write_and_ignores_comments(self):
        native = [Region('a', 0x2000, 3, True), Region('b', 0x3000, 1, False)]
        src = {'code.cpp': '0x2001u, 0x140002002ULL, 0x2003, 0x3000 // 0x2000\n/*0x2000*/'}
        self.assertEqual(list(audit.literal_hits(src, native)), [('code.cpp', 'a'), ('code.cpp', 'a')])

    def test_source_review_requires_both_pinned_zip_files(self):
        with self.assertRaisesRegex(ValueError, 'Supply both'):
            audit.audit(vise=Path('only-one'))
        with self.assertRaisesRegex(ValueError, 'Unreviewed VISE'):
            audit.audit(Path(__file__), Path(__file__))

    def test_only_the_known_graphics_tab_conflict_is_accepted(self):
        _, native, _ = audit.sites()
        target = next(x for x in native if x.name == audit.TAB_CONFLICT[1])
        other = next(x for x in native if x.writes and not x.name.startswith('title-graphics-tab.'))
        known = Region(audit.TAB_CONFLICT[0], target.start, 1, False)
        changed = Region('extra hook', other.start, 1, True)
        src = {**audit.bundled_profiles(), 'core/src/game_ui.cpp': hex(target.start)}
        for name in (audit.PROFILE, audit.NATIVES):
            src[name] = json.dumps(src[name])
        with patch.object(audit, 'sources', side_effect=lambda *args: src), \
                patch.object(audit, 'vise_regions', return_value=[known]), \
                patch.object(audit, 'kerosene_regions', return_value=[]) as kerosene:
            self.assertIn('row_visibility conflicts', audit.audit('v', 'k')[1])
            kerosene.return_value = [changed]
            with self.assertRaisesRegex(ValueError, 'extra hook'):
                audit.audit('v', 'k')


if __name__ == '__main__':
    unittest.main()
