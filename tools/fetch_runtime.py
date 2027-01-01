"""Stage the launcher's pinned controller library in a new folder. No installed game required."""
import argparse
import hashlib
import io
from pathlib import Path
from urllib.request import Request, urlopen
from zipfile import ZipFile

from package_vint import RUNTIME

ARCHIVES = (
    ('https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip',
     '368bed8b24e44ad9ea372990814f2343fcfb9e468abb7f8f4a3bc146c7304752',
     {'SDL3.dll': 'SDL3.dll'}),
)
LIMIT = 80 * 1024 * 1024


def verified(data, name, expected):
    if not 0 < len(data) <= LIMIT or hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f'Unexpected size or SHA-256 mismatch: {name}')
    return data


def download(url, digest, offline):
    name = url.rsplit('/', 1)[1]
    if offline is None:
        stream = urlopen(Request(url, headers={'User-Agent': 'VINT-release-builder'}), timeout=120)
    else:
        stream = (offline / name).open('rb')
    with stream:
        if offline is None and not stream.geturl().startswith('https://'):
            raise ValueError(f'Insecure redirect for {name}')
        return verified(stream.read(LIMIT + 1), name, digest)


def stage(output, offline=None):
    if output.exists() or output.is_symlink():
        raise FileExistsError(output)
    payloads = {}
    for url, digest, members in ARCHIVES:
        with ZipFile(io.BytesIO(download(url, digest, offline))) as archive:
            for path, name in members.items():
                if archive.namelist().count(name) != 1 or archive.getinfo(name).file_size > LIMIT:
                    raise ValueError(f'Unexpected archive member: {name}')
                payloads[path] = verified(archive.read(name), name, RUNTIME[path])
    if payloads.keys() != RUNTIME.keys():
        raise ValueError('Release dependency list has changed')

    # All inputs verified before writing. Archive paths never select the destination.
    output.mkdir(parents=True)
    for relative, data in payloads.items():
        path = output / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open('xb') as stream:
            stream.write(data)
    return len(payloads)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='New runtime bin folder')
    parser.add_argument('--downloads', type=Path, help='Use these files offline instead of downloading')
    args = parser.parse_args()
    print(f'Staged {stage(args.output, args.downloads)} verified DLLs')
