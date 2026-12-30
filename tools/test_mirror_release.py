"""Offline release mirror checks. No credentials or live requests."""
import hashlib
import io
import json
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

import mirror_release as m

TAG = "v2026.12.30.2"
COMMIT = "ab" * 32
TOKEN = "only-a-sentinel"
NAMES = [f"vint-{TAG}{end}" for end in (".zip", "-windows-x64.exe", "-cpu-training.zip", "-native.zip", "-full.zip")]


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Forge:
    def __init__(self):
        files = {name: name.encode() for name in NAMES}
        sums = "".join(f"{digest(data)}  {name}\n" for name, data in files.items())
        files["SHA256SUMS.txt"] = sums.encode()
        self.github = {
            "name": "VINT " + TAG, "tag_name": TAG, "draft": False, "prerelease": False,
            "body": "Changes and limitations.\n\nSHA-256:\n\n~~~\n" + sums + "~~~\n",
            "assets": [{"name": name, "size": len(data), "state": "uploaded",
                        "digest": "sha256:" + digest(data),
                        "browser_download_url": f"https://github.com/vint-vi/vint/releases/download/{TAG}/{name}"}
                       for name, data in files.items()]}
        self.ref = {"ref": "refs/tags/" + TAG, "object": {"type": "commit", "sha": COMMIT}}
        self.tag = {"name": TAG, "commit": {"sha": COMMIT}}
        self.latest = {"tag_name": "v2026.12.30.1"}
        self.hub = None
        self.calls = []
        self.fail = self.change = None

    def open(self, request, timeout):
        url, method = request.full_url, request.get_method()
        self.calls.append((method, url, request.get_header("Authorization")))
        if self.fail and self.fail in url:
            raise HTTPError(url, 307, "redirect", {"Location": "https://example.invalid/"}, io.BytesIO(TOKEN.encode()))

        def response(obj):
            return io.BytesIO(json.dumps(obj).encode())

        if method == "GET":
            if url == m.GITHUB + "git/ref/tags/" + TAG:
                return response(self.ref)
            if url == m.GITHUB + "releases/tags/" + TAG:
                return response(self.github)
            if url == m.HUB + "tags/" + TAG:
                return response(self.tag)
            if url == m.HUB + "releases/latest" and self.latest:
                return response(self.latest)
            if url in (m.HUB + "releases/tags/" + TAG, m.HUB + "releases/latest"):
                if self.hub:
                    return response(self.hub)
                raise HTTPError(url, 404, "no release", {}, io.BytesIO())
            if url == m.HUB + "releases/7":
                return response(self.hub)
        if method == "POST" and url == m.HUB + "releases" and self.hub is None:
            self.hub = dict(json.loads(request.data), id=7, assets=[])
            assert self.hub["draft"] is True and self.hub["target_commitish"] == COMMIT
            return response(self.hub)
        if method == "POST" and url.startswith(m.HUB + "releases/7/assets?name="):
            name = url.split("=", 1)[1]
            content_type = request.get_header("Content-type")
            assert content_type.startswith("multipart/form-data; boundary=")
            boundary = content_type.split("=", 1)[1]
            link = f"https://github.com/vint-vi/vint/releases/download/{TAG}/{name}"
            assert request.data == (f'--{boundary}\r\nContent-Disposition: form-data; name="external_url"\r\n\r\n'
                                    f'{link}\r\n--{boundary}--\r\n').encode()
            self.hub["assets"].append({"name": name, "type": "attachment" if self.change == "draft" else "external",
                                       "browser_download_url": link})
            return response(self.hub["assets"][-1])
        if method == "PATCH" and url == m.HUB + "releases/7":
            assert json.loads(request.data) == {"draft": False} and len(self.hub["assets"]) == 6
            self.hub["draft"] = False
            if self.change == "published":
                self.hub["assets"][0]["browser_download_url"] += "?changed"
            return response(self.hub)
        raise AssertionError(f"Unexpected {method} {url}")


class MirrorTests(unittest.TestCase):
    def setUp(self):
        environment = patch.object(m.os, "environ", {"GTAHUB_TOKEN": TOKEN})
        environment.start()
        self.addCleanup(environment.stop)
        quiet = patch("builtins.print")
        quiet.start()
        self.addCleanup(quiet.stop)

    def test_default_is_public_dry_run(self):
        api = Forge()
        m.mirror(TAG, COMMIT, opener=api)
        self.assertTrue(api.calls)
        self.assertTrue(all(method == "GET" and token is None for method, _, token in api.calls))

    def test_verified_external_assets_and_public_recheck(self):
        api = Forge()
        api.latest = None
        api.github["body"] = api.github["body"].replace("\n", "\r\n")
        api.github["assets"].reverse()
        m.mirror(TAG, COMMIT, apply=True, opener=api)
        self.assertEqual(api.hub["body"].splitlines(), api.github["body"].splitlines())
        self.assertEqual({a["name"] for a in api.hub["assets"]}, {*NAMES, "SHA256SUMS.txt"})
        self.assertEqual([method for method, _, _ in api.calls if method != "GET"], ["POST"] * 7 + ["PATCH"])
        for _, url, auth in api.calls[:-1]:
            self.assertEqual(auth, "token " + TOKEN if url.startswith(m.HUB) else None)
        self.assertEqual(api.calls[-1], ("GET", m.HUB + "releases/tags/" + TAG, None))

    def test_invalid_arguments_or_missing_token_do_not_contact_servers(self):
        for tag, commit in [("v2026.13.01.1", COMMIT), (TAG + "/other", COMMIT), (TAG, "a" * 40)]:
            api = Forge()
            with self.assertRaises(ValueError):
                m.mirror(tag, commit, apply=True, opener=api)
            self.assertEqual([], api.calls)
        with patch.object(m.os, "environ", {}), self.assertRaisesRegex(ValueError, "GTAHUB_TOKEN"):
            m.mirror(TAG, COMMIT, apply=True, opener=api)

    def refuses_before_writing(self, api):
        with self.assertRaises(ValueError):
            m.mirror(TAG, COMMIT, apply=True, opener=api)
        self.assertTrue(all(method == "GET" for method, _, _ in api.calls))

    def test_only_matching_tags_and_a_new_stable_release(self):
        for change in (lambda a: a.ref["object"].update(sha="a" * 64),
                       lambda a: a.ref["object"].update(type="tag"),
                       lambda a: a.tag["commit"].update(sha="b" * 64),
                       lambda a: a.github.update(tag_name="v2026.12.30.1"),
                       lambda a: a.github.update(draft=True),
                       lambda a: a.github.update(prerelease=True),
                       lambda a: a.latest.update(tag_name="v2026.12.30.10"),
                       lambda a: setattr(a, "hub", {"draft": True})):
            api = Forge()
            change(api)
            self.refuses_before_writing(api)

    def test_strict_names_canonical_links_and_all_six_digests(self):
        for i in range(6):
            api = Forge()
            api.github["assets"][i]["digest"] = "sha256:" + "0" * 64
            self.refuses_before_writing(api)
        for fields in ({"size": 0}, {"state": "new"}, {"name": "../runner.exe"},
                       {"browser_download_url": "https://github.com/other/vint/releases/download/x/y"}):
            api = Forge()
            api.github["assets"][0].update(fields)
            self.refuses_before_writing(api)
        for change in (lambda a: a.pop(), lambda a: a.append(a[0]), lambda a: a.__setitem__(1, a[0])):
            api = Forge()
            change(api.github["assets"])
            self.refuses_before_writing(api)

    def test_missing_duplicate_or_malformed_checksums(self):
        for change in (lambda body: "", lambda body: body + body, lambda body: body.replace("  vint-", " vint-"),
                       lambda body: body.replace(NAMES[1], NAMES[2])):
            api = Forge()
            api.github["body"] = change(api.github["body"])
            self.refuses_before_writing(api)

    def test_stop_on_redirect_or_unverified_draft_and_never_delete(self):
        for stage in ("redirect", "draft", "published"):
            api = Forge()
            api.change = stage
            if stage == "redirect":
                api.fail = "assets?name="
            with self.assertRaises(ValueError) as error:
                m.mirror(TAG, COMMIT, apply=True, opener=api)
            self.assertNotIn(TOKEN, str(error.exception))
            self.assertEqual(api.hub["draft"], stage != "published")
            self.assertNotIn("DELETE", [method for method, _, _ in api.calls])


if __name__ == "__main__":
    unittest.main()
