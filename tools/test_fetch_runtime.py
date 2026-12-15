"""Verify the CI dependency staging boundary with synthetic, local archives only."""
import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import fetch_runtime as fetch


def digest(data):
    return hashlib.sha256(data).hexdigest()


class StageRuntime(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.downloads = Path(temp.name)
        self.out = self.downloads / 'runtime'
        self.sdk = self.downloads / 'test.zip'
        self.dll = self.downloads / 'sdk.dll'
        self.dll.write_bytes(b'sdk')
        with ZipFile(self.sdk, 'w') as z:
            z.writestr('verified/item', b'core')
            z.writestr('../outside', b'never extract this')

    def stage(self, payload=b'core', archive_hash=None):
        expected = {'fsr/sdk.dll': digest(b'sdk'), 'test/core.dll': digest(payload)}
        files = [('https://example.invalid/test.zip', archive_hash or digest(self.sdk.read_bytes()),
                  {'test/core.dll': 'verified/item'})]
        with patch.multiple(fetch, ARCHIVES=files, RUNTIME=expected), patch.object(
                fetch, 'urlopen', side_effect=AssertionError('unexpected network')):
            return fetch.stage(self.out, self.downloads)

    def test_fixed_paths_only_and_no_overwrite(self):
        self.assertEqual(self.stage(), 2)
        self.assertEqual((self.out / 'test/core.dll').read_bytes(), b'core')
        self.assertFalse((self.downloads / 'outside').exists())
        with self.assertRaises(FileExistsError):
            self.stage()

    def test_invalid_payload_or_container_fails_before_writing(self):
        with self.assertRaises(ValueError):
            self.stage(payload=b'changed')
        with self.assertRaises(ValueError):
            self.stage(archive_hash=digest(b'different'))
        self.dll.write_bytes(b'modified')
        with self.assertRaises(ValueError):
            self.stage()
        self.assertFalse(self.out.exists())
