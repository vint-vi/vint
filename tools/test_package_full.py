"""The GitHub release is the checked union of the three installation ZIPs."""
import hashlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo

import package_full as full
import package_vint as pack


def zipped(files):
    data = io.BytesIO()
    with ZipFile(data, 'w') as z:
        for name, payload in files.items():
            z.writestr(name, payload)
    return data.getvalue()


def manifest(files):
    return ''.join(f'{hashlib.sha256(data).hexdigest()}  {name}\n'
                   for name, data in sorted(files.items())).encode('ascii')


class FullRelease(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.standard, self.native, self.out = root / 'regular', root / 'native', root / 'GitHub assets'
        self.native.mkdir()
        self.version = '2026.12.30.2'
        self.base = 'vint-v' + self.version
        self.training = zipped({'Cargo.toml': b'fixture'})
        regular = dict.fromkeys(pack.LAUNCHER, b'launcher support')
        regular.update({'vint-launcher.exe': b'launcher', 'bin/vint.exe': b'runner'})
        native = {name: b'notice' for name in ('licenses/EngineHook/LICENSE', 'licenses/EngineHook/NOTICE',
                  'licenses/EngineHook/THIRD-PARTY-NOTICES.txt', 'licenses/EngineHook/provenance.tsv',
                  'licenses/RenoDX.txt')}
        native.update({'vint-native.exe': b'native', 'version.txt': (self.version + '\r\n').encode()})
        for attr, target, prefix in [('VENDORED', regular, ''), ('RUNTIME', regular, 'bin/'),
                                     ('NATIVE_RUNTIME', native, '')]:
            pins = {name: hashlib.sha256(name.encode()).hexdigest() for name in getattr(pack, attr)}
            target.update({prefix + name: name.encode() for name in pins if name not in pack.NOT_PACKAGED})
            override = patch.object(pack, attr, pins)
            override.start()
            self.addCleanup(override.stop)
        self.main = pack.write_release(regular, self.training, self.standard, self.version)
        pack.release_assets(self.main)
        self.addon = self.native / (self.base + '-native.zip')
        self.overlay = {full.NATIVE + name: data for name, data in native.items()}
        self.write_native()

    def write_native(self):
        data = zipped({**self.overlay, full.NATIVE + full.SUMS: manifest(self.overlay)})
        self.addon.write_bytes(data)
        self.addon.with_suffix('.zip.sha256').write_bytes(manifest({self.addon.name: data}))

    def build(self, verify=False):
        return full.package(self.standard, self.native, self.out, self.version, verify=verify)

    def test_all_assets_keep_their_bytes_and_both_internal_manifests(self):
        with patch.object(pack, 'MAX_UPLOAD', 1):
            result = self.build()
        self.assertEqual(result.name, self.base + '-full.zip')
        self.assertEqual(self.build(verify=True), result)
        copied = [self.main, self.addon, self.standard / (self.base + '-cpu-training.zip'),
                  self.standard / (self.base + '-windows-x64.exe')]
        expected = {}
        for path in copied:
            self.assertEqual(path.read_bytes(), (self.out / path.name).read_bytes())
            if path.suffix == '.zip':
                with ZipFile(path) as z:
                    expected.update({name: z.read(name) for name in z.namelist()})
        with ZipFile(result) as z:
            self.assertEqual(sorted(z.namelist()), sorted(expected))
            for name, data in expected.items():
                self.assertEqual(z.read(name), data)
            self.assertEqual(z.read(pack.TRAINING), self.training)
        files = {p.name: p.read_bytes() for p in [*copied, result]}
        self.assertEqual(sorted((self.out / full.SUMS).read_bytes().splitlines()),
                         sorted(manifest(files).splitlines()))
        self.assertEqual({p.name for p in self.out.iterdir()}, {*files, full.SUMS})
        with self.assertRaises(FileExistsError):
            self.build()

    def test_unverified_archives_and_mismatched_runner_never_publish(self):
        for path in [self.main, self.addon, self.standard / full.SUMS, self.addon.with_suffix('.zip.sha256')]:
            before = path.read_bytes()
            with self.subTest(path=path.name), self.assertRaisesRegex(ValueError, 'checksum|SHA256SUMS'):
                path.write_bytes(before + b'changed')
                self.build()
            path.write_bytes(before)
        runner = self.standard / (self.base + '-windows-x64.exe')
        runner.write_bytes(b'other runner')
        training = self.standard / (self.base + '-cpu-training.zip')
        (self.standard / full.SUMS).write_bytes(full.checksums(
            {p.name: p.read_bytes() for p in (self.main, runner, training)}))
        with self.assertRaisesRegex(ValueError, 'standalone runner'):
            self.build()
        self.assertFalse(self.out.exists())

    def test_mismatched_training_is_rejected_even_with_current_outer_digests(self):
        training = self.standard / (self.base + '-cpu-training.zip')
        runner = self.standard / (self.base + '-windows-x64.exe')
        training.write_bytes(zipped({pack.TRAINING: b'from another build'}))
        (self.standard / full.SUMS).write_bytes(full.checksums(
            {p.name: p.read_bytes() for p in (self.main, runner, training)}))
        with self.assertRaisesRegex(ValueError, 'internal manifest'):
            self.build()
        self.assertFalse(self.out.exists())

    def test_wrong_version_replaced_sdk_and_escaped_overlay_are_refused(self):
        for name, error in [('bin/native/version.txt', 'Wrong version'),
                            ('bin/native/dstorage.dll', 'dependency'),
                            ('bin/vint.exe', 'isolated'), ('bin/native/../vint.exe', 'Unsafe')]:
            with self.subTest(name=name), patch.dict(self.overlay, {name: b'other build'}):
                self.write_native()
                with self.assertRaisesRegex(ValueError, error):
                    self.build()
        self.assertFalse(self.out.exists())

    def test_reject_windows_aliases_and_links_before_staging(self):
        link = ZipInfo('linked')
        link.external_attr = 0o120777 << 16
        # ZipInfo normalizes the separator when writing on Windows.
        raw = zipped({'bin/bad': b'other'}).replace(b'bin/bad', br'bin\bad')
        with self.assertRaisesRegex(ValueError, 'Unsafe'):
            full.archive_files(raw)
        for name in ['x', 'bin/../bad', 'foo.', 'bin/aux.txt', 'c:/bad', 'file:stream', link]:
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, 'Unsafe'):
                full.archive_files(zipped({'X': b'one', name: b'other'}))

    def test_full_verification_checks_attributes_even_if_contents_match(self):
        result = self.build()
        with ZipFile(result) as archive:
            files = {i: archive.read(i) for i in archive.infolist()}
            archive.getinfo('bin/vint.exe').external_attr = 0o120777 << 16
        result.write_bytes(zipped(files))
        with self.assertRaisesRegex(ValueError, 'Unsafe'):
            self.build(verify=True)

    def test_final_verification_refuses_extra_files_replaced_assets_or_wrong_full_zip(self):
        result = self.build()
        extra = self.out / 'private.pdb'
        extra.write_bytes(b'private')
        with self.assertRaisesRegex(ValueError, 'Unexpected'):
            self.build(verify=True)
        extra.unlink()
        for name in [self.main.name, self.addon.name, full.SUMS, result.name]:
            path = self.out / name
            before = path.read_bytes()
            with self.subTest(name=name), self.assertRaises(ValueError):
                path.write_bytes(zipped({'other': b'bytes'}))
                self.build(verify=True)
            path.write_bytes(before)
