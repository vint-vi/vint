"""Offline compatibility review for the pinned native VISE and Kerosene builds.

Run without arguments for the checked-in tables and runner bundle. Supply both
tagged source ZIPs for the deeper static review. No game, code execution,
extraction, source downloads or third-party source in the release package.
"""
import argparse
from bisect import bisect_left
from dataclasses import dataclass
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import tomllib
from zipfile import BadZipFile, ZipFile

import package_vint

ROOT = package_vint.ROOT
SITES = ROOT / 'native/crates/enginehook-adapter/sites'
TITLE = 'e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993'
# Independent SHA-256 over the same filename, NUL, LF text, NUL stream as native BLAKE3.
SITE_DIGEST = 'e6aa775d43cce8b3661683d4477c2dd0b41f3bf4ff68d15b6d64351b0c91e1c3'
BUNDLE = 'addons/VISE-1.2.2.zip'
PREFIX = 'VISE-Runner-Bundle-1.2.2-windows-x64/'
VISE_SOURCE = '0369b417ff95de094ed3673ca0db11f9cd2c0f72b61014859f59bab00fe33e84'
KEROSENE_SOURCE = '614758440db21c6229fbcf5ccbad8fe75b651ed101609b253898532a1986a067'
MOD_DIGESTS = {
    'vise_core.dll': 'a6651556d28a47e885c646d39a0126f80bf26df468030cbd034b14ec56a455a9',
    'ViceHook.dll': '2a006c2fb1532a7d496fd7c6753493864ba6a39e03c024c3022d40cc6000497a',
    'mods/Kerosene.asi': '6daa7d6bbdc27deffc791898d262d6f075c9f659a11d296479fcc9cb03754d95',
}
PROFILE = 'profiles/1.0.2.1.json'
NATIVES = 'profiles/natives.1.0.2.1.json'
# VISE verifies these bytes. The runtime must leave the entire graphics tab
# uninstalled with VISE. The audit checks for that exact underlying conflict.
TAB_CONFLICT = ('VISE settings.row_visibility', 'title-graphics-tab.row_state')


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


@dataclass(frozen=True)
class Region:
    name: str
    start: int
    size: int
    writes: bool

    def __post_init__(self):
        require(self.start >= 0 and self.size > 0, f'Invalid region: {self.name}')

    def conflicts(self, other):
        return ((self.writes or other.writes)
                and self.start < other.start + other.size and other.start < self.start + self.size)


def sites(path=SITES):
    digest = hashlib.sha256()
    regions = []
    # Include auxiliary tables without [[site]] rows in the lock too. Script
    # bytecode offsets in those tables are not title-image addresses.
    tables = sorted(path.glob('*.toml'), key=lambda p: p.name)
    for table in tables:
        text = table.read_bytes().replace(b'\r\n', b'\n')
        digest.update(table.name.encode() + b'\0' + text + b'\0')
        data = tomllib.loads(text.decode('utf-8'))
        if 'site' in data:
            require(data['image']['sha256'] == TITLE, f'Title mismatch in {table.name}')
        for row in data.get('site', []):
            regions.append(Region(f"{table.stem}.{row['name']}", row['rva'],
                                  len(bytes.fromhex(row['bytes'])), 'writes-code' in row['flags']))
    return len(tables), regions, digest.hexdigest()


def check_digest(data, expected, name):
    require(hashlib.sha256(data).hexdigest() == expected, f'Unreviewed {name} digest')


def bundled_profiles():
    data = package_vint.read_file(ROOT / 'release', BUNDLE, package_vint.VENDORED[BUNDLE])
    with ZipFile(io.BytesIO(data)) as z:
        def read(name):
            return z.read(PREFIX + name)

        manifest = json.loads(read('vise-bundle.json'))
        require((manifest['version'], manifest['target_build'], manifest['bundled_kerosene']['version'])
                == ('1.2.2', '1.0.2.1', 'v0.15.0-alpha'), 'Unexpected mod versions')
        for name in ('vise_core.dll', 'ViceHook.dll'):
            check_digest(read(name), MOD_DIGESTS[name], name)
        with ZipFile(io.BytesIO(read('optional/kerosene.zip'))) as k:
            name = 'mods/Kerosene.asi'
            check_digest(k.read(name), MOD_DIGESTS[name], name)
        return {name: json.loads(read(name)) for name in (PROFILE, NATIVES)}


def profile_regions(profiles):
    profile = profiles[PROFILE]
    require(profile['sha256'] == TITLE and profile['build'] == '1.0.2.1', 'Wrong title profile')
    regions, unresolved = [], 0
    for name, hook in profile['hooks'].items():
        if 'rva' in hook:
            regions.append(Region(f'VISE {name}', int(hook['rva'], 0),
                                  max(hook['patch_len'], len(bytes.fromhex(hook['prologue']))), True))
        else:
            unresolved += len(hook['locate'])
    # The native registry describes callable entries, not detours.
    for fn in profiles[NATIVES]['natives']:
        regions.append(Region('VISE ' + fn['name'], int(fn['rva'], 0), 1, False))
    return regions, unresolved


def sources(path, digest, name):
    data = path.read_bytes()
    check_digest(data, digest, name)
    # Read production C++ and profile files directly from the pinned ZIP. No
    # scripts, examples, test programs, generated documentation or tools.
    with ZipFile(io.BytesIO(data)) as z:
        result = {}
        for entry in z.namelist():
            relative = entry.partition('/')[2]
            if (relative in (PROFILE, NATIVES) or
                    (relative.startswith(('core/', 'plugins/', 'compat/', 'adapters/', 'src/'))
                     and '/tests/' not in relative
                     and PurePosixPath(relative).suffix.lower() in ('.c', '.cpp', '.h', '.hpp', '.inc', '.inl'))):
                result[relative] = z.read(entry).decode('utf-8-sig')
        return result


def constant(text, key):
    match = re.search(rf'\b{key}\s*=\s*(0x[\da-fA-F]+)', text)
    require(match, f'Missing source constant {key}')
    return int(match[1], 16)


def vise_regions(src):
    # Validation signatures can fail even if the two writes do not intersect.
    guards = re.findall(r'\{"([^"]+)",\s*(0x[\da-f]+)u,\s*"([a-f\d ]+)"',
                        src['core/src/game_ui.cpp'], re.I)
    require(len(guards) == 168, 'Review VISE UI signatures')
    for name, addr, signature in guards:
        yield Region('VISE ' + name, int(addr, 16), len(bytes.fromhex(signature)), False)
    core = src['core/src/core_dll.cpp']
    ui = re.findall(r'\binstall_ui\((\w+),\s*(0x[\da-f]+)u', core, re.I)
    direct = re.findall(r'([\w\[\]]+)\.install\(\s*[^,\n]*?(0x[\da-fA-F]+)', core)
    require((len(ui), len(direct)) == (30, 16), 'Review VISE direct hooks')
    for name, addr in ui + direct:
        # Guard the first 32 bytes conservatively where the installer derives
        # the instruction count at runtime.
        yield Region('VISE ' + name, int(addr, 16), 32, True)
    items = src['core/src/native_items.cpp']
    yield Region('VISE text lookup', constant(items, 'text_lookup_rva'), 12, True)
    vfs = src['plugins/vise-vfs/src/native_probe_1021.cpp']
    for addr in re.findall(r'!code\((0x[\da-fA-F]+),', vfs):
        yield Region('VISE VFS entry check', int(addr, 16), 8, False)


def kerosene_regions(src):
    checks = re.findall(r'\bdef\((d\w+),\s*(0x[\da-fA-F]+),\s*(\d+),\s*\{([^}]+)\}',
                        src['src/restricted.cpp'])
    body = src['src/bodyshape.cpp']
    poses = re.findall(r'const Sig (k\w+Routine) = \{(k\w+),\s*(\d+),', body)
    require((len(checks), len(poses)) == (35, 3), 'Review Kerosene detours')
    for name, addr, size, signature in checks:
        yield Region('Kerosene ' + name, int(addr, 16), max(int(size), signature.count('0x')), True)
    for name, key, size in poses:
        yield Region('Kerosene ' + name, constant(body, key), int(size), True)
    # Include validation bytes around both small writes.
    yield Region('Kerosene first person', constant(src['src/firstperson.cpp'], 'kCallSite') - 3, 11, True)
    yield Region('Kerosene timed weather', constant(src['src/weatherfix.cpp'], 'kPatchRva') - 2, 5, True)


def literal_hits(src, native):
    """Additional direct RVA/VA references, including tables that are not hooks."""
    written = {pos: site.name for site in native if site.writes
               for pos in range(site.start, site.start + site.size)}
    for path, text in src.items():
        if path in (PROFILE, NATIVES):
            continue
        code = re.sub(r'//[^\n]*|/\*.*?\*/', '', text, flags=re.S)
        for token in re.findall(r"(?i)\b0x([\da-f']+)(?:[ul]+|ui64)?\b", code):
            addr = int(token.replace("'", ''), 16)
            if addr >= 0x140000000:
                addr -= 0x140000000
            if addr in written:
                yield path, written[addr]


def conflicts(native, mods):
    """Use half-open ranges. A guard on either side counts against a write."""
    ordered = sorted(mods, key=lambda x: x.start)
    starts = [m.start for m in ordered]
    longest = max((m.size for m in ordered), default=0)
    for site in native:
        left = bisect_left(starts, site.start - longest + 1)
        right = bisect_left(starts, site.start + site.size)
        for mod in ordered[left:right]:
            if site.conflicts(mod):
                yield mod.name, site.name


def audit(vise=None, kerosene=None):
    count, native, digest = sites()
    profiles = bundled_profiles()
    mods, unresolved = profile_regions(profiles)
    require((len(mods), unresolved) == (6830, 85), 'Review VISE profile coverage')
    require(bool(vise) == bool(kerosene), 'Supply both tagged source ZIPs')
    expected = set()
    if vise:
        v = sources(vise, VISE_SOURCE, 'VISE 1.2.2 source')
        k = sources(kerosene, KEROSENE_SOURCE, 'Kerosene 0.15.0-alpha source')
        require(all(json.loads(v[name]) == profile for name, profile in profiles.items()),
                'Tagged and bundled VISE profiles disagree')
        mods.extend(vise_regions(v))
        mods.extend(kerosene_regions(k))
        expected = {TAB_CONFLICT}
        hits = set(literal_hits(v, native)) | set(literal_hits(k, native))
        require(hits == {('core/src/game_ui.cpp', TAB_CONFLICT[1])},
                f'Review direct references to native writes: {sorted(hits)}')
    found = set(conflicts(native, mods))
    require(found == expected, f'Review changed static conflicts: {sorted(found ^ expected)}')
    require(digest == SITE_DIGEST, f'Unreviewed native tables (SHA-256 {digest})')
    return [
        f'{count} tables, {len(native)} native sites, {len(mods)} static mod checks. Site SHA-256 {digest}.',
        ('VISE settings.row_visibility conflicts with title-graphics-tab.row_state. Leave that tab disabled.'
         if vise else 'Profile review only. Supply both tagged sources to check hard-coded hooks.'),
        f'{unresolved} profile locators unresolved. Dynamic targets, computed addresses, additional mods '
        'and behavioral interactions require separate review.',
    ]


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--vise-source', type=Path, help='Tagged VISE v1.2.2 source ZIP')
    parser.add_argument('--kerosene-source', type=Path, help='Tagged Kerosene v0.15.0-alpha source ZIP')
    args = parser.parse_args()
    try:
        for line in audit(args.vise_source, args.kerosene_source):
            print(line)
    except (OSError, ValueError, KeyError, BadZipFile) as error:
        parser.exit(1, f'Native mod audit failed: {error}\n')
