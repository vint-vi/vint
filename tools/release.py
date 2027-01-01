"""Check, build and publish a Windows release from this PC.

build tests a clean checkout, builds the launcher and writes its release files.
The renderer is packaged separately. See docs/engineering/releases.md.
publish uploads those files to the release server for a tag that is already there.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import HTTPRedirectHandler, Request, build_opener
import uuid
from zipfile import ZipFile

import package_vint
from package_vint import local_paths

ROOT = Path(__file__).resolve().parents[1]
SERVER = "https://git.gtahub.st/"
API = SERVER + "api/v1/repos/vint/vint/"
FILES = SERVER + "vint/vint/releases/download/"
# The server hands release files to this host.
MIRROR = "https://lucia.st/git/vint/vint/"
NOTES = ("For a new installation, extract the full ZIP into a writable folder. The separate Windows x64 "
         "executable lets earlier launchers find this update. Keep your data directory. "
         "No game files are included.")
IDENTITY = {"ProductName": "VINT", "InternalName": "vint.windows-x64.2",
            "OriginalFilename": "vint.exe", "FileDescription": "VINT Runner"}
POWERSHELL = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, check=True, stdout=subprocess.PIPE,
                          text=True, encoding="utf-8").stdout.strip()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def clean_env():
    # A player's or a benchmark's switches must not reach the tests or the runner.
    # Windows PowerShell cannot load the modules that PowerShell 7 lists for itself.
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("VINT_")
           and k.upper() not in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "PSMODULEPATH")}
    return dict(env, PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1", CARGO_PROFILE_RELEASE_DEBUG="0")


def step(name, *command, env, cwd=ROOT, capture=False):
    print(f"== {name}", flush=True)
    result = subprocess.run([str(c) for c in command], cwd=cwd, env=env, text=True, encoding="utf-8",
                            errors="replace", stdout=subprocess.PIPE if capture else None)
    if result.returncode:
        if capture:
            print(result.stdout)
        raise ValueError(f"{name} failed with exit code {result.returncode}")
    return result.stdout


def launcher_checks():
    tools = ROOT/"tools"
    return [[*POWERSHELL, tools/"test-launcher.ps1"],
            [*POWERSHELL, tools/"build-launcher.ps1", "-LauncherOnly"],
            [*POWERSHELL, tools/"test-vint-launcher.ps1"],
            [*POWERSHELL, tools/"test-vise.ps1"]]


def python_checks():
    return [[sys.executable, "-B", "tools/kb.py", "--check"],
            [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools"]]


def side_by_side(groups, env):
    """Run independent groups together, the commands of each group in order."""
    with tempfile.TemporaryDirectory(prefix="vint-checks-") as tmp:
        waiting = {name: list(commands) for name, commands in groups.items()}
        running, failed = {}, []

        def start(name):
            log = (Path(tmp)/f"{name}-{len(waiting[name])}.log").open("w+", encoding="utf-8", errors="replace")
            command = [str(c) for c in waiting[name].pop(0)]
            script = next((Path(c).name for c in command if c.endswith((".ps1", ".py"))), "unit tests")
            print(f"== {name}: {script}", flush=True)
            running[name] = subprocess.Popen(command, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT), log

        for name in waiting:
            start(name)
        while running:
            for name, (process, log) in list(running.items()):
                try:
                    code = process.wait(timeout=0.2)
                except subprocess.TimeoutExpired:
                    continue
                log.seek(0)
                text = log.read()
                log.close()
                del running[name]
                print("\n".join(text.splitlines()[-200 if code else -4:]), flush=True)
                if code:
                    failed.append(f"{name} checks failed with exit code {code}")
                elif waiting[name]:
                    start(name)
    if failed:
        raise ValueError(". ".join(failed))


def check_stamp(info, version):
    if info != dict(IDENTITY, ProductVersion=version, FileVersion=version):
        raise ValueError(f"unexpected runner identity: {info}")


def stamp(exe, env):
    fields = [*IDENTITY, "ProductVersion", "FileVersion"]
    script = f"(Get-Item -LiteralPath $env:VINT_STAMP).VersionInfo | Select-Object {','.join(fields)} | ConvertTo-Json"
    return json.loads(step("Runner identity", "powershell", "-NoProfile", "-Command", script,
                           env=dict(env, VINT_STAMP=str(exe)), capture=True))


def check_private(archive, folders):
    """Stop before a release that names a folder on this PC. The runner asset is the ZIP's own copy."""
    found = []
    with ZipFile(archive) as z:
        for name in z.namelist():
            found += [f"{name} contains the {label}" for label in local_paths(z.read(name), folders)]
    if found:
        raise ValueError("local paths in the release: " + ", ".join(found))


def build(args):
    package_vint.release_date(args.version)
    output = args.output.absolute()
    if output == ROOT or ROOT in output.parents:
        raise ValueError("choose an output folder outside the repository")
    if output.exists() and any(output.iterdir()):
        raise ValueError("choose a new or empty output folder")
    if git("status", "--porcelain"):
        raise ValueError("commit or remove local changes first")
    commit = git("rev-parse", "HEAD")
    env = clean_env()
    with tempfile.TemporaryDirectory(prefix="vint-release-") as tmp:
        tmp = Path(tmp)
        # The launcher tests time their window. Let the CPU-heavy Rust tests follow.
        side_by_side({"Python": python_checks(), "Launcher": launcher_checks()}, env)
        step("Rust workspace tests", "cargo", "test", "--locked", "--workspace", "--", "--test-threads=4", env=env)
        if args.checks_only:
            print(f"All checks passed for {commit}")
            return
        remap = "\x1f".join(f"--remap-path-prefix={old}={new}" for old, new in
                            ((ROOT, "/vint"), (Path.home(), "/builder")))
        step("Updater program", "cargo", "build", "--locked", "--release", "-p", "vint",
             env=dict(env, VINT_BUILD_VERSION=args.version, CARGO_ENCODED_RUSTFLAGS=remap))
        exe = ROOT/"target/release/vint.exe"
        check_stamp(stamp(exe, env), args.version)
        # package_vint checks the pinned hash for both sources.
        runtime = args.runtime
        if runtime is None:
            runtime = tmp/"bin"
            step("Pinned runtime", sys.executable, "-B", "tools/fetch_runtime.py", "--output", runtime, env=env)
        step("Package", sys.executable, "-B", "tools/package_vint.py", "--runtime", runtime, "--output",
             output, "--version", args.version, "--release-assets", env=env)
    if git("status", "--porcelain") or git("rev-parse", "HEAD") != commit:
        raise ValueError("the checkout changed during the build. Do not publish these files")
    folders = {"checkout path": ROOT, "home folder": Path.home()}
    check_private(output/f"vint-v{args.version}.zip", folders)
    # A local record. publish never uploads it.
    (output/"source.txt").write_text(commit + "\n", encoding="ascii")
    print(f"Release {args.version} of {commit} is ready in {output}")


def release_files(folder, version):
    names = [f"vint-v{version}{end}" for end in (".zip", "-windows-x64.exe", "-cpu-training.zip")]
    files = {name: (folder/name).read_bytes() for name in names}
    sums = (folder/"SHA256SUMS.txt").read_bytes()
    if sums.decode("ascii") != "".join(f"{digest(files[n])}  {n}\n" for n in names):
        raise ValueError("release files do not match SHA256SUMS.txt")
    for name, data in files.items():
        if len(data) > package_vint.MAX_UPLOAD:
            raise ValueError(f"{name} is too large for the release server")
    return dict(files, **{"SHA256SUMS.txt": sums})


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None  # A redirect must never carry the token or replace a file.


class Server:
    def __init__(self, token, opener=None):
        self.token = token
        self.open = (opener or build_opener(NoRedirect)).open

    def request(self, method, url, data=None, kind=None, signed=True):
        headers = {"User-Agent": "VINT-release-builder"}
        if signed:
            headers["Authorization"] = "token " + self.token
        if kind:
            headers["Content-Type"] = kind
        try:
            with self.open(Request(url, data=data, headers=headers, method=method), timeout=300) as response:
                return response.read()
        except HTTPError as e:
            # Close before following the public mirror. An error body can echo credentials.
            e.close()
            if e.code == 404 and method == "GET":
                return None
            if e.code in (302, 307) and not signed and url.startswith(FILES):
                target = e.headers.get("Location") or ""
                if target.startswith(MIRROR):
                    return self.request(method, target, signed=False)
            raise ValueError(f"{method} {url.partition('?')[0]} returned HTTP {e.code}") from None

    def json(self, method, path, body=None, **kwargs):
        data = None if body is None else json.dumps(body).encode()
        reply = self.request(method, API + path, data, "application/json" if data else None, **kwargs)
        return json.loads(reply) if reply else None

    def upload(self, release, name, data):
        mark = uuid.uuid4().hex
        body = (f'--{mark}\r\nContent-Disposition: form-data; name="attachment"; filename="{name}"\r\n'
                "Content-Type: application/octet-stream\r\n\r\n").encode() + data + f"\r\n--{mark}--\r\n".encode()
        self.request("POST", f"{API}releases/{release}/assets?name={quote(name)}", body,
                     f"multipart/form-data; boundary={mark}")


def check_target(server, version, commit):
    tag = server.json("GET", f"tags/v{version}")
    if not tag or tag["commit"]["sha"] != commit:
        raise ValueError(f"push tag v{version} on {commit} first")
    main = server.json("GET", "branches/main")
    if not main:
        raise ValueError("the server has no main branch")
    if subprocess.run(["git", "merge-base", "--is-ancestor", commit, main["commit"]["id"]], cwd=ROOT,
                      stderr=subprocess.DEVNULL).returncode:
        raise ValueError("the release commit is not on the server's main, or main needs fetching here")
    # A draft is listed only for its publisher. Any release of this tag is a stop.
    if any(r["tag_name"] == f"v{version}" for r in server.json("GET", "releases?limit=50") or []):
        raise ValueError(f"a release for v{version} already exists")
    latest = server.json("GET", "releases/latest")
    order = lambda v: tuple(int(n) for n in v.split("."))
    if latest and order(latest["tag_name"].removeprefix("v")) >= order(version):
        raise ValueError(f"{latest['tag_name']} is not older than v{version}")


def release_notes(path, version):
    try:
        text = path.read_text(encoding="utf-8-sig").strip()
    except (OSError, UnicodeDecodeError):
        raise ValueError("cannot read the release notes") from None
    # The launcher needs exactly one checksum line for the runner.
    if not text or f"vint-v{version}" in text:
        raise ValueError("release notes must have text and must not name the release files")
    return text.replace("\r\n", "\n") + "\n\n"


def publish(args, opener=None):
    package_vint.release_date(args.version)
    folder = args.output.absolute()
    files = release_files(folder, args.version)
    commit = (folder/"source.txt").read_text(encoding="ascii").strip()
    if not re.fullmatch("[0-9a-f]{64}", commit):
        raise ValueError("source.txt names no commit")
    # An environment variable keeps the path out of process listings and history.
    if not os.environ.get("VINT_RELEASE_TOKEN_FILE"):
        raise ValueError("set VINT_RELEASE_TOKEN_FILE to the file holding the access token")
    token_file = Path(os.environ["VINT_RELEASE_TOKEN_FILE"]).resolve()
    if ROOT in token_file.parents:
        raise ValueError("keep the token outside the repository")
    try:
        token = token_file.read_text(encoding="utf-8-sig").strip()
    except OSError:
        raise ValueError("cannot read the token file") from None
    if not re.fullmatch(r"[\x21-\x7e]+", token):
        raise ValueError("the token file must hold only the token")
    server = Server(token, opener)
    check_target(server, args.version, commit)
    tag = f"v{args.version}"
    extra = release_notes(args.notes, args.version) if args.notes else ""
    # A launcher that updates from this server takes the runner's digest from these notes,
    # never from the download host.
    notes = f"{NOTES}\n\n{extra}SHA-256:\n\n```\n{files['SHA256SUMS.txt'].decode('ascii')}```\n"
    release = server.json("POST", "releases", {"tag_name": tag, "name": f"VINT {tag}", "body": notes,
                                                "draft": True, "prerelease": False})["id"]
    try:
        for name, data in files.items():
            print(f"Uploading {name}", flush=True)
            server.upload(release, name, data)
        server.json("PATCH", f"releases/{release}", {"draft": False})
    except (ValueError, OSError):
        server.request("DELETE", f"{API}releases/{release}")
        raise
    for name, data in files.items():
        if digest(server.request("GET", f"{FILES}{tag}/{name}", signed=False) or b"") != digest(data):
            raise ValueError(f"{name} is published but its public download does not match")
    print(f"Published {SERVER}vint/vint/releases/tag/{tag}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    b = actions.add_parser("build", help="test this checkout and write the release files")
    b.add_argument("--checks-only", action="store_true", help="stop after the tests")
    b.add_argument("--runtime", type=Path, help="use an existing runtime directory verified by the packager")
    p = actions.add_parser("publish", help="upload release files with the token in VINT_RELEASE_TOKEN_FILE")
    p.add_argument("--notes", type=Path, help="Markdown file with changes and known issues for the release page")
    for sub in (b, p):
        sub.add_argument("--version", required=True, help="release number YYYY.MM.DD.N")
        sub.add_argument("--output", type=Path, required=True, help="release folder outside the repository")
    args = parser.parse_args()
    try:
        (build if args.action == "build" else publish)(args)
    except (ValueError, OSError, subprocess.CalledProcessError) as e:
        print(f"Release failed: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
