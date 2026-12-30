"""Assemble the GitHub release from verified standard and native packages.

The full ZIP is exactly the three installation overlays unpacked together.
The standard manifest already includes the CPU training sources. Keep it
and the independent bin/native manifest byte-for-byte when combining them.
"""
import argparse
import hashlib
import io
from pathlib import Path
import re
import stat
from zipfile import ZipFile

import package_vint as pack

SUMS = 'SHA256SUMS.txt'
NATIVE = 'bin/native/'
RUNNER = 'bin/vint.exe'


def checksums(files):
    return ''.join(f'{hashlib.sha256(data).hexdigest()}  {name}\n'
                   for name, data in files.items()).encode('ascii')


def validate_members(archive):
    # These names become paths in the temporary tree used by 7-Zip.
    # Reject Windows aliases, separators and links before passing them on.
    seen = set()
    for entry in archive.infolist():
        name = entry.filename
        if (entry.orig_filename != name or name.casefold() in seen
                or not re.fullmatch(r'[a-zA-Z0-9_ ./+-]+', name)
                or any(not part or part.endswith((' ', '.')) or re.fullmatch(
                    r'(?i)(?:CON|PRN|AUX|NUL|(?:COM|LPT)[0-9])(?:\..*)?', part)
                    for part in name.split('/'))
                or stat.S_IFMT(entry.external_attr >> 16) not in (0, stat.S_IFREG)
                or entry.external_attr & 0x410):  # directory or reparse point
            raise ValueError(f'Unsafe or duplicate archive member: {name!r}')
        seen.add(name.casefold())


def archive_files(data):
    with ZipFile(io.BytesIO(data)) as archive:
        validate_members(archive)
        return {entry.filename: archive.read(entry) for entry in archive.infolist()}


def verify_overlay(files, prefix, version, required, pins):
    manifest = prefix + SUMS
    if files.get(prefix + 'version.txt') != (version + '\r\n').encode('ascii'):
        raise ValueError(f'Wrong version in {prefix}version.txt')
    if any(not files.get(prefix + name) for name in required):
        raise ValueError(f'Missing required files in {prefix or "standard package"}')
    expected = {name: files[name] for name in sorted(files) if name != manifest}
    if files.get(manifest) != checksums(expected):
        raise ValueError(f'Invalid internal manifest: {manifest}')
    for relative, pin in pins.items():
        name = prefix + relative
        if name not in files or hashlib.sha256(files[name]).hexdigest() != pin:
            raise ValueError(f'Missing or mismatched dependency: {name}')


def inputs(standard, native, version):
    """Check the outer digests, then cross-check both manifests and the runner."""
    base = 'vint-v' + version
    main, runner, training, addon = (base + suffix for suffix in
                                    ('.zip', '-windows-x64.exe', '-cpu-training.zip', '-native.zip'))
    files = {name: pack.read_file(standard, name) for name in (main, runner, training)}
    if pack.read_file(standard, SUMS) != checksums(files):
        raise ValueError('Regular packages do not match SHA256SUMS.txt')
    files[addon] = pack.read_file(native, addon)
    if pack.read_file(native, addon + '.sha256') != checksums({addon: files[addon]}):
        raise ValueError('Native archive checksum mismatch')

    regular = archive_files(files[main])
    sources = archive_files(files[training])
    extra = archive_files(files[addon])
    if set(sources) != {pack.TRAINING} or pack.TRAINING in regular:
        raise ValueError('Expected one separate CPU training payload')
    if (any(name.casefold().startswith(NATIVE) or name.casefold() == NATIVE.rstrip('/') for name in regular)
            or any(not name.startswith(NATIVE) for name in extra)):
        raise ValueError('Keep the optional renderer isolated in bin/native/')
    regular.update(sources)
    if regular.get(RUNNER) != files[runner]:
        raise ValueError('The standalone runner differs from the standard ZIP')
    pins = {**pack.VENDORED, **{'bin/' + path: sha for path, sha in pack.RUNTIME.items()
                               if path not in pack.NOT_PACKAGED}}
    verify_overlay(regular, '', version, [RUNNER, 'vint-launcher.exe', pack.TRAINING, *pack.LAUNCHER], pins)
    verify_overlay(extra, NATIVE, version, ['vint-native.exe', 'licenses/EngineHook/LICENSE',
                   'licenses/EngineHook/NOTICE', 'licenses/EngineHook/THIRD-PARTY-NOTICES.txt',
                   'licenses/EngineHook/provenance.tsv', 'licenses/RenoDX.txt'], pack.NATIVE_RUNTIME)
    return files, {**regular, **extra}


def package(standard, native, output, version, *, verify=False):
    date = pack.release_date(version)
    output = output.resolve()
    full = f'vint-v{version}-full.zip'
    if not verify and output.exists() and any(output.iterdir()):
        raise FileExistsError('Use a new or empty GitHub release directory')
    files, contents = inputs(standard.resolve(), native.resolve(), version)
    if verify:
        if {p.name for p in output.iterdir()} != {*files, full, SUMS}:
            raise ValueError('Unexpected GitHub release directory contents')
        for name, expected in files.items():
            if pack.read_file(output, name) != expected:
                raise ValueError(f'Changed GitHub release asset: {name}')
        files[full] = pack.read_file(output, full)
        with ZipFile(io.BytesIO(files[full])) as archive:
            validate_members(archive)
        pack.check_zip(files[full], contents)
        if pack.read_file(output, SUMS) != checksums(files):
            raise ValueError('GitHub release checksum mismatch')
    else:
        # The other release server's per-file limit does not apply to GitHub.
        files[full] = pack.checked_zip(contents, date)
        output.mkdir(parents=True, exist_ok=True)
        files[SUMS] = checksums(files)
        for name, data in files.items():
            with (output / name).open('xb') as stream:
                stream.write(data)
    return output / full


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--version', required=True, help='Release number YYYY.MM.DD.N')
    parser.add_argument('--input', type=Path, required=True, help='Standard --release-assets directory')
    parser.add_argument('--native', type=Path, help='Verified native ZIP directory (defaults to --input)')
    parser.add_argument('--output', type=Path, required=True, help='Separate GitHub release directory')
    parser.add_argument('--verify', action='store_true', help='Recheck existing outputs against all inputs')
    args = parser.parse_args()
    path = package(args.input, args.native or args.input, args.output, args.version, verify=args.verify)
    print(f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}')
