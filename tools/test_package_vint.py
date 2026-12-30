"""Offline checks for the Vint release layout. No device, network or DLL execution."""
import hashlib
import io
import re
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

import package_vint as pack


DENOISER = 'bin/fsr/amd_fidelityfx_denoiser_dx12.dll'
NOTICE = 'bin/fsr/FidelityFX-SDK-LICENSE.md'
OFL = 'assets/fonts/kumbh-sans/OFL.txt'


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


class Release(unittest.TestCase):
    def test_vise_files_match_the_official_checksums_and_no_filter_is_separate(self):
        release = pack.ROOT / 'release'
        with ZipFile(release / 'addons/VISE-1.2.2.zip') as archive:
            prefix = 'VISE-Runner-Bundle-1.2.2-windows-x64/'
            rows = archive.read(prefix + 'SHA256SUMS.txt').decode('utf-8-sig').splitlines()
            files = {row[66:]: row[:64] for row in rows}
            names = {name.removeprefix(prefix) for name in archive.namelist() if not name.endswith('/')}
            self.assertEqual(set(files) | {'SHA256SUMS.txt'}, names)
            for name, digest in files.items():
                self.assertEqual(hashlib.sha256(archive.read(prefix + name)).hexdigest(), digest, name)
            self.assertIn('ViceHook.dll', names)
            self.assertIn(b'MIT License', archive.read(prefix + 'licenses/Kerosene.txt'))
            with ZipFile(io.BytesIO(archive.read(prefix + 'optional/kerosene.zip'))) as kerosene:
                self.assertEqual([n for n in kerosene.namelist() if n.lower().endswith(('.asi', '.dll', '.exe', '.bat'))],
                                 ['mods/Kerosene.asi'])
            self.assertNotIn('scripts/nofilter.luau', names)
        self.assertEqual(pack.VENDORED['vise-scripts/nofilter.luau'],
                         '47f89606b9300943b028f3b5bf1adf1f21942a0dc77ea65db5d40464314df885')
        self.assertIn('GNU GENERAL PUBLIC LICENSE', (release / 'bin/licenses/NoFilter-GPL-3.0.txt').read_text('utf-8'))

    def test_actual_denoiser_and_notices_are_the_reviewed_release(self):
        for name, digest in pack.VENDORED.items():
            self.assertEqual(hashlib.sha256((pack.ROOT / 'release' / name).read_bytes()).hexdigest(), digest)
        self.assertEqual(pack.VENDORED[DENOISER],
                         '4ca5182d5c8a855441e0c82673716e4776f9afcfadfdb4225d2fc6113b0f853c')
        self.assertIn('amd_fidelityfx_denoiser_dx12.dll', (pack.ROOT / 'release' / NOTICE).read_text('utf-8'))

    def setUp(self):
        storage = tempfile.TemporaryDirectory()
        self.addCleanup(storage.cleanup)
        base = Path(storage.name).resolve()
        self.src = base / 'source'
        self.runtime = base / 'runtime [test]'
        self.out = base / 'out'
        self.version = '2026.12.14.1'
        for name in pack.LAUNCHER:
            write(self.src / 'release' / name, name.encode())
        write(self.src / 'release/README.md', b'Player guide')
        write(self.src / 'tools/play_profile.py', b'Profile reader')
        for name in ('Cargo.toml', 'Cargo.lock', '.vint-root', '.cargo/config.toml', 'rust-toolchain.toml',
                     'tools/build_vint.py', 'crates/vint-formats/src/bcpack-tables.bin',
                     'assets/fonts/kumbh-sans/KumbhSans-Bold.ttf','assets/fonts/kumbh-sans/KumbhSans-Medium.ttf'):
            write(self.src / name, b'build fixture')
        for name in ['LICENSE', 'README.md', 'target/release/vint.exe', 'target/release/vint-launcher.exe']:
            write(self.src / name, name.encode())
        for asset in ('assets/fonts/vint-figures/VINTFigures-Regular.ttf',
                      'assets/fonts/vint-figures/VINTFigures-Bold.ttf', 'assets/fonts/vint-figures/OFL.txt',
                      'shaders/renodx/LICENSE.txt', 'assets/dusk.png', 'assets/vint.ico', 'assets/fonts/bebas-neue/BebasNeue.ttf', 'assets/fonts/bebas-neue/OFL.txt'):
            write(self.src / asset, (pack.ROOT / asset).read_bytes())
        write(self.src / OFL, (pack.ROOT / OFL).read_bytes())
        for name, payload in [('0000000000000001.compute.hlsl', b'shader'),
                              ('vignette/0000000000000002.pixel.hlsl', b'vignette'),
                              ('0000000000000001.compute.views', b'view')]:
            write(self.src / 'shaders/replace' / name, payload)
            write(self.src / 'target/shader-replace' / name.replace('.hlsl', '.dxil'), payload)
        for prefix, names in [(self.src / 'release', pack.VENDORED), (self.runtime, pack.RUNTIME)]:
            for name in names:
                write(prefix / name, name.encode())

    def build(self):
        def pins(files):
            return {p: hashlib.sha256(p.encode()).hexdigest() for p in files}
        with patch.object(pack, 'RUNTIME', pins(pack.RUNTIME)), patch.object(pack, 'VENDORED', pins(pack.VENDORED)):
            return pack.package(self.src, self.runtime, self.out, self.version)

    def test_bundled_once_with_matching_runtime_and_no_private_inputs(self):
        for name in ['vint.exe', 'cache/pipelines.txt', 'bindings.ini', 'mods/x.dll',
                     'fsr/unknown.dll', 'data/saves/example', 'temp.log']:
            write(self.runtime / name, b'private')
        write(self.src / 'release/vint.ps1', b'obsolete')
        write(self.src / 'release/vint.ini', b'private')
        write(self.src / 'release/logs/profiles/play-1.jsonl', b'private')
        write(self.src / 'release/vise/plugins/hello.asi', b'private')
        write(self.src / 'release/vise-scripts/local.luau', b'private')
        write(self.src / 'target/shader-replace/1111111111111111.pixel.dxil', b'private')
        result = self.build()
        self.assertEqual(result.name, 'vint-v2026.12.14.1.zip')
        with ZipFile(result) as z:
            names = z.namelist()
            self.assertNotIn("vint.ps1", names)
            self.assertEqual(len(set(n.lower() for n in names)), len(names))
            for name in ['bin/vint.exe', 'vint-launcher.exe', 'Vint Launcher.cmd', 'vint-wordmark.svg', DENOISER, NOTICE,
                         'bin/fsr/amd_fidelityfx_loader_dx12.dll', 'bin/fsr/amd_fidelityfx_upscaler_dx12.dll',
                         'bin/fsr/amd_fidelityfx_framegeneration_dx12.dll', 'bin/SDL3.dll', 'bin/D3D12/D3D12Core.dll',
                         'bin/shader-replace/vignette/0000000000000002.pixel.dxil', 'LICENSE']:
                self.assertIn(name, names)
            self.assertEqual(z.read('version.txt').decode().strip(), self.version)
            self.assertEqual(z.read(DENOISER), DENOISER.encode())
            self.assertEqual(z.read('bin/vint.exe'), b'target/release/vint.exe')
            self.assertEqual(z.read('README.md'), b'Player guide')
            self.assertEqual(z.read('tools/play_profile.py'), b'Profile reader')
            self.assertEqual(z.read('vint-launcher.exe'), b'target/release/vint-launcher.exe')
            self.assertEqual(z.read('bin/licenses/VINT-Figures-OFL.txt'),
                             (self.src / 'assets/fonts/vint-figures/OFL.txt').read_bytes())
            self.assertEqual(z.read('bin/licenses/Kumbh-Sans-OFL.txt'), (self.src / OFL).read_bytes())
            self.assertIn('bin/licenses/VINT-OSD.txt', names)
            self.assertIn('addons/VISE-1.2.2.zip', names)
            self.assertIn('vise-scripts/nofilter.luau', names)
            self.assertIn('bin/licenses/NoFilter-GPL-3.0.txt', names)
            self.assertFalse(any(n.startswith(('bin/plugins/', 'bin/scripts/', 'vise/')) for n in names))
            self.assertNotIn(b'private', [z.read(n) for n in names])
            self.assertNotIn('bin/D3D12/d3d12SDKLayers.dll', names)
            self.assertNotIn(pack.TRAINING, names)
            self.assertTrue(all(i.compress_type in (0, 8) for i in z.infolist()))
            # The launcher checks the separately downloaded sources against the package.
            with ZipFile(result.with_name('vint-v2026.12.14.1-cpu-training.zip')) as extra:
                self.assertEqual(extra.namelist(), [pack.TRAINING])
                training = extra.read(pack.TRAINING)
            self.assertEqual(training, pack.training_source(self.src))
            sums = z.read('SHA256SUMS.txt').decode().splitlines()
            self.assertEqual(set(sums), {hashlib.sha256(z.read(n)).hexdigest() + '  ' + n
                                        for n in names if n != 'SHA256SUMS.txt'}
                             | {hashlib.sha256(training).hexdigest() + '  ' + pack.TRAINING})
        with self.assertRaises(FileExistsError):
            self.build()
        self.out = self.out.parent / 'second'
        self.assertEqual(result.read_bytes(), self.build().read_bytes())

    def test_personal_source_is_reproducible_and_excludes_local_outputs(self):
        write(self.src/"crates/vint-gpu/src/pgo.rs", b"training")
        write(self.src/"crates/vint-gpu/target/private.rs", b"private")
        write(self.src/"crates/vint-gpu/private.profraw", b"private")
        data = pack.training_source(self.src)
        self.assertEqual(data, pack.training_source(self.src))
        with ZipFile(io.BytesIO(data)) as z:
            self.assertIn("crates/vint-gpu/src/pgo.rs", z.namelist())
            self.assertIn("tools/build_vint.py", z.namelist())
            # The build script embeds it.
            self.assertIn("assets/vint.ico", z.namelist())
            self.assertFalse(any("private" in n for n in z.namelist()))

    def test_corrupt_or_absent_dependency_never_publishes(self):
        for path in [self.src / 'release' / DENOISER, self.src / 'release' / NOTICE, self.src / OFL,
                     self.runtime / 'fsr/amd_fidelityfx_loader_dx12.dll',
                     self.runtime / 'fsr/amd_fidelityfx_upscaler_dx12.dll']:
            original = path.read_bytes()
            with self.subTest(path=path.name):
                path.write_bytes(original + b'changed')
                with self.assertRaises(ValueError):
                    self.build()
                path.unlink()
                with self.assertRaises(FileNotFoundError):
                    self.build()
                path.write_bytes(original)
        self.assertEqual(list(self.out.glob('*.zip')), [])

    def test_competing_files_and_invalid_version(self):
        extra = self.runtime / 'amd_fidelityfx_denoiser_dx12.dll'
        write(extra, DENOISER.encode())
        with self.assertRaises(ValueError):
            self.build()
        extra.unlink()
        selected = self.runtime / 'fsr' / extra.name
        write(selected, b'another version')
        with self.assertRaises(ValueError):
            self.build()
        write(selected, DENOISER.encode())
        self.version = '../escape'
        with self.assertRaises(ValueError):
            self.build()
        self.assertEqual(list(self.out.glob('*.zip')), [])

    def test_missing_compiled_replacement_is_fatal(self):
        (self.src / 'target/shader-replace/vignette/0000000000000002.pixel.dxil').unlink()
        with self.assertRaises(FileNotFoundError):
            self.build()
        self.assertEqual(list(self.out.glob('*.zip')), [])

    def test_version_must_round_trip_in_windows_and_zip(self):
        for bad in ['2026.02.29.1', '2026.01.01.0', '2026.01.01.01', '2026.01.01.65536',
                    '1979.01.01.1', '2108.01.01.1', '2026.1.1.1', '2026.12.15.1-rc']:
            with self.subTest(version=bad), self.assertRaises(ValueError):
                pack.release_date(bad)
        self.assertEqual(pack.release_date('2028.02.29.65535').day, 29)

    def test_external_update_assets_match_the_exact_release_zip(self):
        package = self.build()
        write(self.src / 'target/release/vint.exe', b'second build')
        pack.release_assets(package)
        runner = self.out / 'vint-v2026.12.14.1-windows-x64.exe'
        self.assertEqual(runner.read_bytes(), b'target/release/vint.exe')
        self.assertEqual((self.out / 'SHA256SUMS.txt').read_text().splitlines(), [
            f'{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}' for p in [
                package, runner, self.out / 'vint-v2026.12.14.1-cpu-training.zip']])
        with self.assertRaises(FileExistsError):
            pack.release_assets(package)


class NativeRelease(unittest.TestCase):
    """Only fake executables and SDK bytes. No native build, installs or game data."""

    def setUp(self):
        storage = tempfile.TemporaryDirectory()
        self.addCleanup(storage.cleanup)
        base = Path(storage.name).resolve()
        self.runtime = base / 'native target' / 'release'
        self.exe = self.runtime / 'vint-native.exe'
        self.version = '2026.12.30.1'
        self.out = base / 'out'
        write(self.exe, b'MZ fixture --progress-json')
        for name in pack.NATIVE_RUNTIME:
            write(self.runtime / name, name.encode())
        for name in ('LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES.txt'):
            write(self.runtime / 'licenses/EngineHook' / name, (pack.ROOT / 'native' / name).read_bytes())

    def build(self, *, verify=False):
        pins = {name: hashlib.sha256(name.encode()).hexdigest() for name in pack.NATIVE_RUNTIME}
        with patch.object(pack, 'NATIVE_RUNTIME', pins):
            return pack.package_native(pack.ROOT, self.runtime, self.out, self.version, verify=verify)

    def test_pins_match_the_native_build_manifest(self):
        source = (pack.ROOT / 'native/crates/enginehook-d3d12/build_vendor.rs').read_text('utf-8')
        beside = {name: digest for digest, name in re.findall(
            r'"([a-f0-9]{64})",\s*Some\("([^"]+)"\)', source)}
        for name in ('D3D12/d3d12SDKLayers.dll', 'amd_ags_x64.dll', 'licenses/AGS/LICENSE.txt'):
            del beside[name]
        self.assertEqual(pack.NATIVE_RUNTIME, beside)

    def test_isolated_overlay_round_trip_with_its_own_notices_and_checksums(self):
        for name in ('D3D12/d3d12SDKLayers.dll', 'dxcompiler.dll', 'vint-native.pdb', 'licenses/private.txt',
                     'amd_fidelityfx_unapproved.dll', 'enginehook.toml', 'data/saves/story', 'cache/log.txt'):
            write(self.runtime / name, b'private')
        standard = ['SHA256SUMS.txt', 'vint-v2026.12.30.1.zip', 'vint-v2026.12.30.1-windows-x64.exe']
        for name in standard:
            write(self.out / name, b'standard')
        result = self.build()
        self.assertEqual(result.name, 'vint-v2026.12.30.1-native.zip')
        self.assertEqual(self.build(verify=True), result)
        with self.assertRaises(FileExistsError):
            self.build()
        for name in standard:
            self.assertEqual((self.out / name).read_bytes(), b'standard')
        digest = hashlib.sha256(result.read_bytes()).hexdigest()
        self.assertEqual(result.with_suffix('.zip.sha256').read_bytes(), f'{digest}  {result.name}\n'.encode())
        prefix = 'bin/native/'
        with ZipFile(result) as archive:
            names = archive.namelist()
            self.assertTrue(all(name.startswith(prefix) for name in names))
            self.assertEqual(len(names), len(set(n.lower() for n in names)))
            self.assertEqual(archive.read(prefix + 'vint-native.exe'), self.exe.read_bytes())
            self.assertEqual(archive.read(prefix + 'version.txt'), (self.version + '\r\n').encode('ascii'))
            for name in pack.NATIVE_RUNTIME:
                self.assertEqual(archive.read(prefix + name), name.encode())
            for name in ('EngineHook/UPSTREAM.md', 'EngineHook/provenance.tsv', 'EngineHook/LICENSE',
                         'EngineHook/NOTICE', 'EngineHook/THIRD-PARTY-NOTICES.txt', 'RenoDX.txt',
                         'RenoDX-SOURCE.txt', 'Kumbh-Sans-OFL.txt', 'VINT-Figures-OFL.txt',
                         'Bebas-Neue-OFL.txt', 'VINT-OSD.txt', 'DirectX-1.621.0-distributable-files.txt'):
                self.assertIn(prefix + 'licenses/' + name, names)
            self.assertNotIn(b'private', [archive.read(name) for name in names])
            sums = prefix + 'SHA256SUMS.txt'
            self.assertEqual(archive.read(sums).decode().splitlines(), [
                f'{hashlib.sha256(archive.read(name)).hexdigest()}  {name}' for name in sorted(names) if name != sums])

    def test_rejects_bad_sdk_stale_notice_and_wrong_binary_before_writing(self):
        for name in ('dstoragecore.dll', 'licenses/FidelityFX/license.md', 'licenses/EngineHook/NOTICE',
                     'amd_fidelityfx_framegeneration_dx12.dll', 'amd_fidelityfx_denoiser_dx12.dll'):
            path = self.runtime / name
            original = path.read_bytes()
            with self.subTest(name=name):
                path.write_bytes(b'stale')
                with self.assertRaises(ValueError):
                    self.build()
                path.unlink()
                with self.assertRaises(FileNotFoundError):
                    self.build()
                path.write_bytes(original)
        write(self.runtime / 'amd_ags_x64.dll', b'wrong flavour')
        with self.assertRaises(ValueError):
            self.build()
        (self.runtime / 'amd_ags_x64.dll').unlink()
        for content in (b'MZ other', b'MZ --progress-json run/camera-bench',
                        b'MZ --progress-json ' + str(Path.home()).encode('utf-16-le')):
            self.exe.write_bytes(content)
            with self.assertRaises(ValueError):
                self.build()
        self.assertFalse(self.out.exists())

    def test_verification_does_not_trust_a_modified_zip_or_checksum(self):
        result = self.build()
        sums = result.with_suffix('.zip.sha256')
        sums.write_bytes(b'wrong')
        with self.assertRaisesRegex(ValueError, 'checksum'):
            self.build(verify=True)
        with ZipFile(result, 'a') as archive:
            archive.writestr('bin/vint.exe', b'wrong location')
        digest = hashlib.sha256(result.read_bytes()).hexdigest()
        sums.write_bytes(f'{digest}  {result.name}\n'.encode())
        with self.assertRaisesRegex(ValueError, 'entries'):
            self.build(verify=True)
