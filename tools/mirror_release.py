"""Mirror a published GitHub release as external asset links on GTA HUB.

Use --tag vYYYY.MM.DD.N --commit <SHA256> after both Git tags are public.
The default dry run reads public APIs only. --apply requires GTAHUB_TOKEN.
No binary uploads, Git writes, edits to existing releases or deletions.
"""
import argparse
import hashlib
import json
import os
import re
from urllib.error import HTTPError, URLError
from urllib.request import HTTPRedirectHandler, Request, build_opener
from uuid import uuid4

from package_vint import release_date

GITHUB = "https://api.github.com/repos/vint-vi/vint/"
DOWNLOAD = "https://github.com/vint-vi/vint/releases/download/"
HUB = "https://git.gtahub.st/api/v1/repos/vint/vint/"
SUFFIXES = (".zip", "-windows-x64.exe", "-cpu-training.zip", "-native.zip", "-full.zip")
SUMS = "SHA256SUMS.txt"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def version(tag):
    require(isinstance(tag, str) and tag.startswith("v"), "expected vYYYY.MM.DD.N")
    release_date(tag[1:])
    return tuple(map(int, tag[1:].split(".")))


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Api:
    def __init__(self, apply, opener):
        self.token = os.environ.get("GTAHUB_TOKEN") if apply else None
        if apply:
            require(re.fullmatch(r"[!-~]+", self.token or ""), "--apply requires GTAHUB_TOKEN")
        self.open = (opener or build_opener(NoRedirect)).open

    def request(self, url, *, method="GET", data=None, content_type=None, missing=False, public=False):
        headers = {"User-Agent": "VINT-release-mirror", "Accept": "application/json"}
        if not public and self.token and url.startswith(HUB):
            headers["Authorization"] = "token " + self.token
        if method != "GET":
            require("Authorization" in headers, "refusing unauthenticated mirror write")
            if content_type is None:
                content_type = "application/json"
                data = json.dumps(data).encode()
            headers["Content-Type"] = content_type
        request = Request(url, data=data, headers=headers, method=method)
        try:
            with self.open(request, timeout=45) as response:
                return json.load(response)
        except HTTPError as error:
            error.close()
            if missing and error.code == 404:
                return None
            # Never print the server response or a redirect target.
            raise ValueError(f"{method} {url} returned HTTP {error.code}") from None
        except (URLError, OSError, ValueError):
            raise ValueError(f"{method} {url} failed or returned invalid JSON") from None

    def attach(self, url, name, link):
        boundary = uuid4().hex
        body = (f'--{boundary}\r\nContent-Disposition: form-data; name="external_url"\r\n\r\n'
                f'{link}\r\n--{boundary}--\r\n').encode("ascii")
        self.request(f"{url}/assets?name={name}", method="POST", data=body,
                     content_type=f"multipart/form-data; boundary={boundary}")


def links(tag):
    return {name: f"{DOWNLOAD}{tag}/{name}" for name in
            [*(f"vint-{tag}{suffix}" for suffix in SUFFIXES), SUMS]}


def check_release(release, tag, *, draft=False):
    require(isinstance(release, dict) and release.get("tag_name") == tag and
            release.get("draft") is draft and release.get("prerelease") is False,
            "wrong release, draft or prerelease")
    assets = release.get("assets")
    expected = links(tag)
    require(isinstance(assets, list) and len(assets) == len(expected), "wrong release asset count")
    result = {}
    for asset in assets:
        name = asset.get("name") if isinstance(asset, dict) else None
        require(isinstance(name, str) and name in expected and name not in result and
                asset.get("browser_download_url") == expected[name], "unexpected asset name or URL")
        result[name] = asset
    return result


def github_notes(release, tag):
    assets = check_release(release, tag)
    body = release.get("body")
    require(isinstance(body, str), "missing release notes")
    body = body.replace("\r\n", "\n").strip("\n")
    lines = body.split("\n")
    indexes = [i for i, line in enumerate(lines) if re.match(r"\s*[0-9a-fA-F]{64}(?:\s|$)", line)]
    require(len(indexes) == len(SUFFIXES) and indexes == list(range(indexes[0], indexes[0] + len(SUFFIXES))),
            "expected five consecutive SHA-256 lines")
    digests = {}
    for i in indexes:
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9.-]+)", lines[i])
        require(match and match[2] in assets and match[2] != SUMS and match[2] not in digests,
                "invalid or duplicate SHA-256 line")
        digests[match[2]] = match[1]
    # The body contains the exact five lines from package_full.py. Check the
    # checksum file too, using GitHub's digest of the actual uploaded bytes.
    manifest = "".join(lines[i] + "\n" for i in indexes).encode("ascii")
    digests[SUMS] = hashlib.sha256(manifest).hexdigest()
    for name, asset in assets.items():
        size = asset.get("size")
        require(asset.get("state") == "uploaded" and type(size) is int and size > 0 and
                (name != SUMS or size == len(manifest)) and asset.get("digest") == "sha256:" + digests[name],
                f"GitHub upload or digest mismatch for {name}")
    return body


def verify_mirror(release, tag, number, notes, *, draft):
    assets = check_release(release, tag, draft=draft)
    body = release.get("body")
    require(release.get("id") == number and isinstance(body, str) and
            body.replace("\r\n", "\n").strip("\n") == notes and
            all(asset.get("type") == "external" for asset in assets.values()),
            "GTA HUB release identity, notes or external asset type changed")


def mirror(tag, commit, *, apply=False, opener=None):
    wanted = version(tag)
    require(re.fullmatch(r"[0-9a-f]{64}", commit), "expected a SHA-256 commit")
    api = Api(apply, opener)
    ref = api.request(GITHUB + "git/ref/tags/" + tag)
    require(ref.get("ref") == "refs/tags/" + tag and ref.get("object", {}).get("type") == "commit" and
            ref["object"].get("sha") == commit, "GitHub lightweight tag does not match the release commit")
    source = api.request(GITHUB + "releases/tags/" + tag)
    notes = github_notes(source, tag)
    target = api.request(HUB + "tags/" + tag)
    require(target.get("name") == tag and target.get("commit", {}).get("sha") == commit,
            "GTA HUB tag does not match the release commit")
    public = HUB + "releases/tags/" + tag
    require(api.request(public, missing=True) is None, "a GTA HUB release for this tag already exists")
    latest = api.request(HUB + "releases/latest", missing=True)
    require(latest is None or version(latest.get("tag_name")) < wanted, "GTA HUB already has this or a newer release")
    if not apply:
        print(f"Dry run. Both tags match {commit}. Verified {len(links(tag))} GitHub assets for {tag}.")
        return

    # Do not edit a pre-existing release or delete anything on an ambiguous
    # network failure. A failed draft stays available for manual inspection.
    created = api.request(HUB + "releases", method="POST", data={
        "tag_name": tag, "name": source.get("name") or f"VINT {tag}", "body": notes,
        "target_commitish": commit, "draft": True, "prerelease": False})
    number = created.get("id")
    require(type(number) is int and number > 0 and created.get("tag_name") == tag and
            created.get("draft") is True, "GTA HUB did not return the requested draft")
    draft = HUB + f"releases/{number}"
    print(f"Created GTA HUB draft {number} for {tag}.")
    for name, link in links(tag).items():
        api.attach(draft, name, link)
    verify_mirror(api.request(draft), tag, number, notes, draft=True)
    api.request(draft, method="PATCH", data={"draft": False})
    verify_mirror(api.request(public, public=True), tag, number, notes, draft=False)
    print(f"Verified https://git.gtahub.st/vint/vint/releases/tag/{tag}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--commit", required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="verify public metadata only (default)")
    mode.add_argument("--apply", action="store_true", help="create, verify and publish a new GTA HUB mirror")
    args = parser.parse_args()
    try:
        mirror(args.tag, args.commit, apply=args.apply)
    except ValueError as error:
        parser.exit(1, f"Release mirror stopped. {error}\n")


if __name__ == "__main__":
    main()
