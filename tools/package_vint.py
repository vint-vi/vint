"""Build a local Windows release ZIP from a Vint release build and a trusted runtime bin.

Use --runtime for the regular package or --native-runtime for the matching
optional EngineHook add-on. Supply matching source with any binary release.
Never copy an entire installed directory into a release.
"""
import argparse
from datetime import datetime
import hashlib
import io
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
# AMD FSR SDK v2.4.0, revision 7539ae8b6568ad29ed78a753404351daf3b5cca7.
# The fourth AMD DLL ships in the release tree with the matching notices.
DENOISER = 'fsr/amd_fidelityfx_denoiser_dx12.dll'
VENDORED = {
    # The official runner bundle, unmodified. It carries Kerosene and its licence. User plugins never enter this manifest.
    'addons/VISE-1.2.2.zip': '06f92c6684e45f3eb51930889db33a2e8033fbecb0dd18bd5c2ab4086c249cdd',
    'vise-scripts/nofilter.luau': '47f89606b9300943b028f3b5bf1adf1f21942a0dc77ea65db5d40464314df885',
    # XeSS 3x and 4x frame generation on AMD cards. See optiscaler/version.txt.
    'optiscaler/OptiScaler.dll': '30cff75ae4a2c0631592b740af31f3e1a86ec4a5ec1d32cd70094bb1b3335748',
    'optiscaler/plugins/MFGUnlocker.asi': 'ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c',
    'bin/licenses/NoFilter-GPL-3.0.txt': '3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986',
    'bin/licenses/VINT-OSD.txt': 'dedb1df6465d296352297672efc643090bb207ffbcc535ad0977128d32ccd03b',
    'bin/fsr/amd_fidelityfx_denoiser_dx12.dll': '4ca5182d5c8a855441e0c82673716e4776f9afcfadfdb4225d2fc6113b0f853c',
    'bin/fsr/FidelityFX-SDK-LICENSE.md': '32357259b965d6a8001e9e508ba60eda6034027c5923a7d226ffbaff813c2bfb',
    'bin/fsr/FidelityFX-SDK-3rdpartynotice.md': '3b69b1a1011622557a81b55a9a211dd797d01b8160924a5ec51b4c3432d33a4f',
    'bin/licenses/SDL3.txt': '1c040b8271b37e5076359f8fd54240e371114112924d2df81ef87c7d6a1dfdfd',
    'bin/licenses/DirectX-1.621.0.txt': 'c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af',
    'bin/licenses/DirectX-1.621.0-distributable-files.txt': '18be111795af241547e17596a010cb7606aa8670d9a26096425ba46a0f76ef9e',
}
# Approved existing dependencies. Never take the executable or user data from here.
RUNTIME = {
    'fsr/amd_fidelityfx_loader_dx12.dll': 'e2191d3c0828be45eb8affd4e3ec0378f2293adc345b772a7170edcf3b021ecb',
    'fsr/amd_fidelityfx_upscaler_dx12.dll': 'aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace',
    'fsr/amd_fidelityfx_framegeneration_dx12.dll': 'e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6',
    'SDL3.dll': '66844f10251cc1c10619ed5d8e4e3224f564900ee6d69ba87d63de782addae40',
    'D3D12/D3D12Core.dll': '156098a8827828f378fc62d1a148b44cd062429e7dec14f109540f7b5b2048df',
    'D3D12/d3d12SDKLayers.dll': 'c88965578df1e99c12beb178c77aee0c0359c85f0f50e506cb08afe12ec10cdd',
}
# The plain D3D12 native build stages its own libraries beside vint-native.exe.
# Keep this list in step with native/crates/enginehook-d3d12/build_vendor.rs.
# No debug layers, compiler, AGS, profiles, plugins or converted game data.
NATIVE_RUNTIME = {
    'D3D12/D3D12Core.dll': RUNTIME['D3D12/D3D12Core.dll'],
    'licenses/D3D12/LICENSE.txt': VENDORED['bin/licenses/DirectX-1.621.0.txt'],
    'dstorage.dll': '7f8d110fff4aaba15ba50135daf0584faa098942dc24f5853abfc66bd617e19d',
    'dstoragecore.dll': '7a5d3c9b5dee9ac9ac10af6761f5bb46b498f57c45b87bfa50aaf95210490cd8',
    'licenses/DirectStorage/LICENSE.txt': 'bb689acff3c600d66216dab91dfcec34016cb0b7dffd7a19bd8b761df7932803',
    'licenses/DirectStorage/NOTICES.txt': 'f4fa68f4ac01bc7ec29c589fb819225f0c360f710ee53d6066c356f2b18cdd90',
    'amd_fidelityfx_loader_dx12.dll': RUNTIME['fsr/amd_fidelityfx_loader_dx12.dll'],
    'amd_fidelityfx_upscaler_dx12.dll': RUNTIME['fsr/amd_fidelityfx_upscaler_dx12.dll'],
    'amd_fidelityfx_framegeneration_dx12.dll': RUNTIME['fsr/amd_fidelityfx_framegeneration_dx12.dll'],
    'amd_fidelityfx_denoiser_dx12.dll': VENDORED['bin/' + DENOISER],
    'licenses/FidelityFX/license.md': VENDORED['bin/fsr/FidelityFX-SDK-LICENSE.md'],
    'licenses/FidelityFX/3rdpartynotice.md': VENDORED['bin/fsr/FidelityFX-SDK-3rdpartynotice.md'],
}
# Only VINT_D3D12_DEBUG loads the debug layer. Developers get it from fetch_runtime.py.
NOT_PACKAGED = {'D3D12/d3d12SDKLayers.dll'}
# The release server's proxy refuses larger uploads. release.py checks this before it publishes.
MAX_UPLOAD = 100_000_000
TRAINING = 'tools/pgo-source.zip'
LAUNCHER = (
    'Vint Launcher.cmd', 'launch-variables.txt', 'bench-watch.ps1', 'vint.ico',
    'vint-wordmark.svg',
    'optiscaler/OptiScaler.ini', 'optiscaler/version.txt',
    'optiscaler/Licenses/DirectX_LICENSE.txt', 'optiscaler/Licenses/FidelityFX_v1_LICENSE.md',
    'optiscaler/Licenses/FidelityFX_v2_LICENSE.md', 'optiscaler/Licenses/XeSS_LICENSE.txt',
    'optiscaler/plugins/LICENSE-MFGUnlocker.txt',
)


def read_file(root, name, expected=None):
    path = root / name
    if path.is_symlink() or path.resolve() != path:
        raise ValueError(f'Unexpected linked input: {name}')
    data = path.read_bytes()
    if not data or (expected and hashlib.sha256(data).hexdigest() != expected):
        raise ValueError(f'Empty file or SHA-256 mismatch: {name}')
    return data


def training_source(src):
    # Reproducible, source-only companion for local profile-guided builds.
    # Never collect an installed tree, target/, arbitrary data or logs.
    names = {"Cargo.toml", "Cargo.lock", ".vint-root", ".cargo/config.toml",
             "rust-toolchain.toml", "tools/build_vint.py", "LICENSE",
             "crates/vint-formats/src/bcpack-tables.bin",
             "assets/fonts/kumbh-sans/KumbhSans-Bold.ttf",
             "assets/fonts/kumbh-sans/KumbhSans-Medium.ttf",
             "assets/fonts/vint-figures/VINTFigures-Regular.ttf",
             "assets/fonts/vint-figures/VINTFigures-Bold.ttf", "assets/fonts/vint-figures/OFL.txt",
             "assets/dusk.png", "assets/vint.ico", "assets/fonts/bebas-neue/BebasNeue.ttf",
             "assets/fonts/bebas-neue/OFL.txt", "assets/fonts/kumbh-sans/OFL.txt"}
    for folder, suffixes in (("apps", {".rs", ".toml"}),
                             ("crates", {".rs", ".toml", ".h", ".hlsl", ".cpp", ".c"}),
                             ("shaders", {".hlsl", ".hlsli", ".interface", ".views"}),
                             ("locales", {".json"})):
        for path in (src/folder).rglob("*"):
            name = path.relative_to(src).as_posix()
            if "target" in path.relative_to(src).parts:
                continue
            if (path.suffix in suffixes or path.name in {"LICENSE.txt", "NOTICES.txt"}
                    or name.endswith(".rs.txt")):
                names.add(name)
    out = io.BytesIO()
    with ZipFile(out, "w") as z:
        for name in sorted(names):
            z.writestr(ZipInfo(name), read_file(src, name), compress_type=ZIP_DEFLATED)
    return out.getvalue()


def shader_and_font_notices(src, prefix):
    yield prefix + 'RenoDX.txt', read_file(src, 'shaders/renodx/LICENSE.txt')
    yield prefix + 'Bebas-Neue-OFL.txt', read_file(
        src, 'assets/fonts/bebas-neue/OFL.txt',
        '72082f6cb4d04be2ecf7cc7d9e1e7d73787f0af8a5a278a47cade70c16b78341',
    )
    yield prefix + 'VINT-Figures-OFL.txt', read_file(
        src, 'assets/fonts/vint-figures/OFL.txt',
        'c676351bf8576b9aba743cd5eaa8c0e7ee0d51f805d720447b4df4ddb6a2e416',
    )
    yield prefix + 'Kumbh-Sans-OFL.txt', read_file(
        src, 'assets/fonts/kumbh-sans/OFL.txt',
        'b7057fc68425720a92830bbd18b39f070d784a4551de7b0b7e1ad3cc6747d3fc',
    )


def release_files(src, runtime):
    release = src / 'release'
    # AMD can discover providers in the executable directory as well as the loader folder.
    if any(p.name.lower().startswith('amd_fidelityfx_') and p.suffix.lower() == '.dll'
           for p in runtime.iterdir()):
        raise ValueError('Use a runtime with a single FidelityFX bundle in bin/fsr')
    if (runtime / DENOISER).exists():
        read_file(runtime, DENOISER, VENDORED['bin/' + DENOISER])
    for name, digest in VENDORED.items():
        yield name, read_file(release, name, digest)
    for name, digest in RUNTIME.items():
        if name not in NOT_PACKAGED:
            yield 'bin/' + name, read_file(runtime, name, digest)
    for name in LAUNCHER:
        yield name, read_file(release, name)
    yield 'LICENSE', read_file(src, 'LICENSE')
    yield 'README.md', read_file(release, 'README.md')
    yield 'tools/play_profile.py', read_file(src, 'tools/play_profile.py')
    yield 'bin/vint.exe', read_file(src, 'target/release/vint.exe')
    yield 'vint-launcher.exe', read_file(src, 'target/release/vint-launcher.exe')
    yield from shader_and_font_notices(src, 'bin/licenses/')

    # Mirror build.rs. Ignore stale compiled files with no corresponding source.
    shaders = src / 'shaders/replace'
    count = 0
    for folder in (shaders, shaders / 'vignette'):
        for source in sorted(folder.iterdir()):
            if source.suffix not in ('.hlsl', '.interface', '.views'):
                continue
            if not re.fullmatch(r'[0-9a-f]{16}\.(compute|vertex|pixel|mesh)', source.stem):
                raise ValueError(f'Unexpected shader filename: {source.name}')
            rel = source.relative_to(shaders)
            if source.suffix == '.hlsl':
                rel = rel.with_suffix('.dxil')
                count += 1
            data = read_file(src / 'target/shader-replace', rel)
            if source.suffix != '.hlsl' and data != source.read_bytes():
                raise ValueError(f'Stale shader sidecar: {rel}')
            yield 'bin/shader-replace/' + rel.as_posix(), data
    if not count:
        raise ValueError('No replacement shaders found')


def release_date(version):
    if not re.fullmatch(r'[0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[1-9][0-9]{0,4}', version):
        raise ValueError('Expected YYYY.MM.DD.N')
    date = datetime.strptime(version.rsplit('.', 1)[0], '%Y.%m.%d')
    if not 1980 <= date.year <= 2107 or int(version.rsplit('.', 1)[1]) > 65535:
        raise ValueError('Version outside ZIP date or Windows revision range')
    return date


def seven_zip():
    found = shutil.which('7z') or Path(os.environ.get('ProgramFiles', ''), '7-Zip', '7z.exe')
    if not Path(found).is_file():
        raise FileNotFoundError('Install 7-Zip to package a release')
    return str(found)


def compress(files, date):
    """An ordinary Deflate ZIP. 7-Zip makes it a few percent smaller than Python can."""
    if len({name.lower() for name in files}) != len(files):
        raise ValueError('Duplicate release path')
    with tempfile.TemporaryDirectory(prefix='vint-package-') as tmp:
        tree, names, out = Path(tmp, 'tree'), Path(tmp, 'names.txt'), Path(tmp, 'out.zip')
        for name, data in files.items():
            path = tree / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            # Fixed dates and order keep repeat packages byte-identical in the same environment.
            os.utime(path, (date.timestamp(),) * 2)
        names.write_text('\n'.join(files), encoding='utf-8')
        subprocess.run([seven_zip(), 'a', '-tzip', '-mm=Deflate', '-mx=9', '-mpass=5', '-mtc=off', '-scsUTF-8',
                        str(out), '@' + str(names)], cwd=tree, check=True, stdout=subprocess.DEVNULL)
        return out.read_bytes()


def check_zip(data, files):
    # Check against the selected build inputs, not a manifest supplied by the archive.
    with ZipFile(io.BytesIO(data)) as check:
        if sorted(check.namelist()) != sorted(files):
            raise ValueError('Unexpected archive entries')
        for name, expected in files.items():
            if check.getinfo(name).file_size != len(expected) or check.read(name) != expected:
                raise ValueError(f'Corrupt archive entry: {name}')


def checked_zip(files, date):
    data = compress(files, date)
    check_zip(data, files)
    return data


def write_release(files, training, output, version):
    """Write the full ZIP and the separate CPU training sources for the launcher's Train VINT."""
    date = release_date(version)
    dest = output / f'vint-v{version}.zip'
    extra = output / f'vint-v{version}-cpu-training.zip'
    if dest.exists() or extra.exists():
        raise FileExistsError(dest)
    files = dict(files, **{'version.txt': (version + '\r\n').encode('ascii')})
    checksums = {name: hashlib.sha256(data).hexdigest() for name, data in files.items()}
    # The launcher checks the sources against this line after a player adds them.
    listed = dict(checksums, **{TRAINING: hashlib.sha256(training).hexdigest()})
    files['SHA256SUMS.txt'] = ''.join(f'{digest}  {name}\n' for name, digest in sorted(listed.items())).encode()

    data = checked_zip(files, date)
    sources = io.BytesIO()
    with ZipFile(sources, 'w') as archive:
        archive.writestr(ZipInfo(TRAINING, date.timetuple()[:6]), training)
    output.mkdir(parents=True, exist_ok=True)
    for path, payload in ((dest, data), (extra, sources.getvalue())):
        with path.open('xb') as stream:
            stream.write(payload)
    return dest


def package(src, runtime, output, version):
    release_date(version)
    files = {}
    for name, data in release_files(src.resolve(), runtime.resolve()):
        if name in files:
            raise ValueError('Duplicate release path')
        files[name] = data
    return write_release(files, training_source(src.resolve()), output, version)


def local_paths(data, folders):
    """Private folders that appear in data, with either slash and in UTF-16 text."""
    data = data.lower()
    views = [data, data.replace(b"\0", b"")]
    found = []
    for label, folder in folders.items():
        plain = str(folder).lower()
        forms = {plain, plain.replace("\\", "/"), plain.replace("\\", "\\\\")}
        if any(form.encode() in view for form in forms for view in views):
            found.append(label)
    return found


def native_files(src, runtime, version):
    """An independent overlay. Even its version and manifest live under bin/native."""
    release_date(version)
    exe = read_file(runtime, 'vint-native.exe')
    if (not exe.startswith(b'MZ') or b'--progress-json' not in exe or b'run/camera-bench' in exe
            or (runtime / 'amd_ags_x64.dll').exists()):
        raise ValueError('Use the plain D3D12 VINT native release build')
    folders = {'checkout': src, 'home': Path.home(), 'build': runtime}
    if local_paths(exe, folders):
        raise ValueError('Local paths in vint-native.exe. Rebuild with tools/build_native.py --for-package')

    root = 'bin/native/'
    files = {root + 'vint-native.exe': exe, root + 'version.txt': (version + '\r\n').encode('ascii')}
    for name, digest in NATIVE_RUNTIME.items():
        files[root + name] = read_file(runtime, name, digest)
    for name in ('LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES.txt'):
        staged = 'licenses/EngineHook/' + name
        source = read_file(src / 'native', name)
        if source != read_file(runtime, staged):
            raise ValueError(f'Stale native notice: {name}')
        files[root + staged] = source

    licenses = root + 'licenses/'
    files[licenses + 'EngineHook/UPSTREAM.md'] = read_file(src, 'native/UPSTREAM.md')
    files[licenses + 'EngineHook/provenance.tsv'] = read_file(src, 'native/docs/provenance.tsv')
    files[licenses + 'RenoDX-SOURCE.txt'] = read_file(src, 'shaders/renodx/SOURCE.txt')
    files.update(shader_and_font_notices(src, licenses))
    for name in ('VINT-OSD.txt', 'DirectX-1.621.0-distributable-files.txt'):
        source = 'bin/licenses/' + name
        files[licenses + name] = read_file(src / 'release', source, VENDORED[source])
    files[root + 'SHA256SUMS.txt'] = ''.join(
        f'{hashlib.sha256(data).hexdigest()}  {name}\n' for name, data in sorted(files.items())
    ).encode('ascii')
    return files


def package_native(src, runtime, output, version, *, verify=False):
    date = release_date(version)
    dest = output / f'vint-v{version}-native.zip'
    sums = dest.with_suffix('.zip.sha256')
    if not verify and any(path.exists() or path.is_symlink() for path in (dest, sums)):
        raise FileExistsError('Native archive or checksum already exists')
    files = native_files(src.resolve(), runtime.resolve(), version)
    if verify:
        data = read_file(output.resolve(), dest.name)
        check_zip(data, files)
    else:
        data = checked_zip(files, date)
    if len(data) > MAX_UPLOAD:
        raise ValueError('Native archive is too large for the release server')
    digest = f'{hashlib.sha256(data).hexdigest()}  {dest.name}\n'.encode('ascii')
    if verify:
        if read_file(output.resolve(), sums.name) != digest:
            raise ValueError('Native archive checksum mismatch')
    else:
        output.mkdir(parents=True, exist_ok=True)
        for path, payload in ((dest, data), (sums, digest)):
            with path.open('xb') as stream:
                stream.write(payload)
    return dest


def release_assets(zip_path):
    """Publish the exact runner in the checked ZIP. Never read a second build."""
    runner = zip_path.with_name(zip_path.stem + '-windows-x64.exe')
    training = zip_path.with_name(zip_path.stem + '-cpu-training.zip')
    sums = zip_path.with_name('SHA256SUMS.txt')
    if runner.exists() or sums.exists():
        raise FileExistsError('Use a clean release directory')
    with ZipFile(zip_path) as archive:
        data = archive.read('bin/vint.exe')
        runner_hash = hashlib.sha256(data).hexdigest()
        if f'{runner_hash}  bin/vint.exe' not in archive.read('SHA256SUMS.txt').decode().splitlines():
            raise ValueError('Packaged runner checksum mismatch')
    with runner.open('xb') as stream:
        stream.write(data)
    with sums.open('x', encoding='ascii', newline='\n') as stream:
        for path in (zip_path, runner, training):
            stream.write(f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    runtime = parser.add_mutually_exclusive_group(required=True)
    runtime.add_argument('--runtime', type=Path, help='Approved bin directory containing fsr, D3D12 and SDL3')
    runtime.add_argument('--native-runtime', type=Path, help='Separate release directory from build_native.py --for-package')
    parser.add_argument('--verify-native', action='store_true', help='Check the existing native ZIP against this build')
    parser.add_argument('--output', type=Path, required=True, help='Destination directory for a new archive')
    parser.add_argument('--version', required=True, help='Release number YYYY.MM.DD.N')
    parser.add_argument('--release-assets', action='store_true', help='Also export runner and SHA256SUMS.txt')
    args = parser.parse_args()
    if args.native_runtime:
        if args.release_assets:
            parser.error('--release-assets applies only to the regular runtime')
        path = package_native(ROOT, args.native_runtime, args.output, args.version, verify=args.verify_native)
    else:
        if args.verify_native:
            parser.error('--verify-native needs --native-runtime')
        path = package(ROOT, args.runtime, args.output, args.version)
        if args.release_assets:
            release_assets(path)
    print(f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}')
