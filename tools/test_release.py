import io
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from zipfile import ZipFile

import release

VERSION, COMMIT, TOKEN = "2026.12.30.1", "a" * 64, "fixture-token"


class FakeOpener:
    def __init__(self, **changes):
        self.calls, self.files = [], {}
        self.tag, self.latest, self.releases = COMMIT, "v2026.12.29.2", []
        self.fail = self.corrupt = self.notes = None
        self.mirror = release.MIRROR
        self.__dict__.update(changes)

    def open(self, request, timeout):
        url, method = request.full_url, request.get_method()
        self.calls.append((method, url, request.get_header("Authorization")))
        if self.fail and self.fail in url and method != "DELETE":
            raise HTTPError(url, 500, "error", {}, io.BytesIO(b"no"))
        if "/assets?name=" in url:
            head, _, rest = request.data.partition(b"\r\n\r\n")
            mark = head.split(b"\r\n")[0]
            self.files[url.rsplit("=", 1)[1]] = rest.removesuffix(b"\r\n" + mark + b"--\r\n")
            return io.BytesIO(b"{}")
        if url.startswith(release.FILES):
            raise HTTPError(url, 302, "found", {"Location": self.mirror + url.removeprefix(release.FILES)}, io.BytesIO())
        if url.startswith(self.mirror):
            name = url.rsplit("/", 1)[1]
            return io.BytesIO(b"changed" if name == self.corrupt else self.files[name])
        path = url.removeprefix(release.API)
        if (method, path) == ("POST", "releases"):
            self.notes = json.loads(request.data)["body"]
        if path == "releases/latest" and not self.latest:
            raise HTTPError(url, 404, "none", {}, io.BytesIO())
        reply = {"tags/v" + VERSION: {"commit": {"sha": self.tag}}, "branches/main": {"commit": {"id": COMMIT}},
                 "releases?limit=50": self.releases, "releases/latest": {"tag_name": self.latest}}
        return io.BytesIO(json.dumps({"id": 7} if method != "GET" else reply[path]).encode())


class Publish(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="release tests ")
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.folder = root/"files"
        self.folder.mkdir()
        names = [f"vint-v{VERSION}.zip", f"vint-v{VERSION}-windows-x64.exe", f"vint-v{VERSION}-cpu-training.zip"]
        self.runner = names[1]
        for name in names:
            (self.folder/name).write_bytes(name.encode() + b"\r\n--\r\n")
        (self.folder/"SHA256SUMS.txt").write_text("".join(
            f"{release.digest((self.folder/n).read_bytes())}  {n}\n" for n in names), newline="\n")
        (self.folder/"source.txt").write_text(COMMIT + "\n")
        (self.folder/"profile.txt").write_text("generated\n")
        (root/"token").write_text(TOKEN + "\n")
        self.args = SimpleNamespace(version=VERSION, output=self.folder, notes=None)
        env = patch.dict("os.environ", VINT_RELEASE_TOKEN_FILE=str(root/"token"))
        env.start()
        self.addCleanup(env.stop)
        ancestor = patch.object(release.subprocess, "run", return_value=SimpleNamespace(returncode=0))
        self.ancestor = ancestor.start()
        self.addCleanup(ancestor.stop)

    def refuse(self, message, **changes):
        fake = FakeOpener(**changes)
        with patch("builtins.print"), self.assertRaisesRegex(ValueError, message) as error:
            release.publish(self.args, fake)
        self.assertNotIn(TOKEN, str(error.exception))
        return fake

    def test_uploads_a_draft_then_checks_public_downloads_without_the_token(self):
        for latest in ("v2026.12.29.2", None):
            fake = FakeOpener(latest=latest)
            with patch("builtins.print") as shown:
                release.publish(self.args, fake)
            self.assertNotIn(TOKEN, str(shown.call_args_list))
            self.assertEqual(fake.files, {p.name: p.read_bytes() for p in self.folder.iterdir()
                                          if p.name not in ("source.txt", "profile.txt")})
            self.assertEqual([m for m, _, _ in fake.calls],
                             ["GET"] * 4 + ["POST"] * 5 + ["PATCH"] + ["GET"] * 8)
            self.assertIn(f"\n{release.digest(fake.files[self.runner])}  {self.runner}\n", fake.notes)
            for _, url, token in fake.calls:
                self.assertEqual(token, None if url.startswith((release.FILES, release.MIRROR)) else "token " + TOKEN)

    def test_refuses_unsafe_targets_before_writing(self):
        for message, changes in (("push tag", {"tag": "b" * 64}), ("not older", {"latest": "v" + VERSION}),
                                 ("not older", {"latest": "v2026.12.30.10"}),
                                 ("already exists", {"releases": [{"tag_name": "v" + VERSION}]})):
            fake = self.refuse(message, **changes)
            self.assertEqual({m for m, _, _ in fake.calls}, {"GET"})
        self.ancestor.return_value = SimpleNamespace(returncode=1)
        self.assertEqual({m for m, _, _ in self.refuse("not on the server's main").calls}, {"GET"})
        (self.folder/f"vint-v{VERSION}.zip").write_bytes(b"other")
        self.assertEqual(self.refuse("do not match").calls, [])

    def test_oversized_file_stops_before_any_request(self):
        with patch.object(release.package_vint, "MAX_UPLOAD", 10):
            self.assertEqual(self.refuse("too large for the release server").calls, [])

    def test_removes_its_draft_after_a_failed_upload_only(self):
        self.assertEqual(self.refuse("HTTP 500", fail="/assets?").calls[-1][0], "DELETE")
        fake = self.refuse("public download", corrupt="SHA256SUMS.txt")
        self.assertNotIn("DELETE", [m for m, _, _ in fake.calls])
        self.refuse("HTTP 302", mirror="https://example.invalid/")

    def test_release_notes_come_before_the_checksums(self):
        self.args.notes = self.folder.parent/"notes.md"
        self.args.notes.write_text("## Known issues\n\nOne thing.\n", encoding="utf-8")
        fake = FakeOpener()
        with patch("builtins.print"):
            release.publish(self.args, fake)
        self.assertLess(fake.notes.index("One thing."), fake.notes.index("SHA-256:"))
        self.assertEqual(fake.notes.count(self.runner), 1)
        for text in ("", "x  " + self.runner):
            self.args.notes.write_text(text)
            self.assertEqual({m for m, _, _ in self.refuse("release notes must").calls}, {"GET"})
        self.args.notes = self.folder/"absent.md"
        self.refuse("cannot read the release notes$")

    def test_token_problems_do_not_name_the_file(self):
        for path, message in (("", "set VINT_RELEASE"), (str(self.folder/"private-name"), "cannot read the token file$")):
            with patch.dict("os.environ", VINT_RELEASE_TOKEN_FILE=path):
                self.assertEqual(self.refuse(message).calls, [])

    def test_redirects_are_errors(self):
        self.assertIsNone(release.NoRedirect().redirect_request(None, None, 302, "", {}, "https://example.invalid"))


class Build(unittest.TestCase):
    def test_identity_and_test_binaries(self):
        good = dict(release.IDENTITY, ProductVersion=VERSION, FileVersion=VERSION)
        release.check_stamp(good, VERSION)
        for key in good:
            with self.assertRaises(ValueError):
                release.check_stamp(dict(good, **{key: "other"}), VERSION)
        lines = [json.dumps({"reason": "compiler-artifact", "executable": n + ".exe", "profile": {"test": True},
                             "target": {"name": n}}) for n in ("vint_gpu", "vint_hle")]
        self.assertEqual(len(release.test_binaries("\n".join(["note", *lines]))), 2)
        with self.assertRaisesRegex(ValueError, "missing"):
            release.test_binaries(lines[0])

    def test_environment_drops_private_switches(self):
        with patch.dict("os.environ", VINT_HDR="1", RUSTFLAGS="-Cx", PSModulePath="x"):
            env = release.clean_env()
        self.assertFalse({"VINT_HDR", "RUSTFLAGS", "PSMODULEPATH"} & {k.upper() for k in env})

    def test_profile_choice_and_digest(self):
        with tempfile.TemporaryDirectory(prefix="profile tests ") as tmp:
            data, folder = b"recording", Path(tmp)
            good = folder/(release.digest(data) + ".profdata")
            good.write_bytes(data)
            self.assertEqual(release.recorded_profile(good), (good, release.digest(data)))
            wrong = folder/("0" * 64 + ".profdata")
            wrong.write_bytes(data)
            for path, message in ((wrong, "does not match"), (folder/"absent.profdata", "cannot read the recorded profile$"),
                                  (folder, "cannot read"), (release.ROOT/"x.profdata", "outside the repository")):
                with self.assertRaisesRegex(ValueError, message):
                    release.recorded_profile(path)
            for profile, generated in ((None, False), (good, True)):
                args = SimpleNamespace(version=VERSION, checks_only=False, profile=profile, generated_profile=generated)
                with patch.object(release, "git") as git, self.assertRaisesRegex(ValueError, "either --profile"):
                    release.build(args)
                git.assert_not_called()

    def build(self, folder, profile=None, content=b"clean", runtime=None):
        output, steps = folder/"release", []

        read = Path.read_text
        builder = lambda path, *a, **k: '"--profile"' if path.name == "build_vint.py" else read(path, *a, **k)

        def step(name, *command, **kwargs):
            steps.append((name, command))
            if name == "Package":
                output.mkdir()
                with ZipFile(output/f"vint-v{VERSION}.zip", "w") as z:
                    z.writestr("bin/vint.exe", content)

        with patch.object(release, "git", side_effect=lambda *a: "" if a[0] == "status" else COMMIT), \
                patch.multiple(release, side_by_side=lambda *a: None, rust_checks=lambda *a: None,
                               stamp=lambda *a: None, check_stamp=lambda *a: None, step=step), patch("builtins.print"), \
                patch.object(Path, "read_text", builder):
            release.build(SimpleNamespace(version=VERSION, checks_only=False, output=output, profile=profile,
                                          generated_profile=not profile, runtime=runtime))
        self.assertEqual("Pinned runtime" in dict(steps), runtime is None)
        if runtime:
            args = dict(steps)["Package"]
            self.assertEqual(args[args.index("--runtime")+1],runtime)
        return output, dict(steps)["PGO runner"]

    def test_local_runtime_goes_to_the_same_packager_without_network(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.build(Path(tmp), runtime=Path(tmp)/"local")


    def test_passes_the_recorded_profile_and_records_only_its_digest(self):
        with tempfile.TemporaryDirectory(prefix="profile tests ") as tmp:
            folder = Path(tmp)
            sha = release.digest(b"recording")
            profile = folder/(sha + ".profdata")
            profile.write_bytes(b"recording")
            output, runner = self.build(folder, profile)
            self.assertEqual(runner[-2:], ("--profile", profile))
            self.assertEqual((output/"profile.txt").read_text(), sha + "\n")
            (folder/"other").mkdir()
            output, runner = self.build(folder/"other")
            self.assertEqual(runner[-2:], ("--cache", release.generated_cache()))
            self.assertNotIn("--profile", runner)
            self.assertEqual((output/"profile.txt").read_text(), "generated\n")

    def test_recorded_profile_needs_a_builder_that_takes_it(self):
        with tempfile.TemporaryDirectory(prefix="profile tests ") as tmp:
            root = Path(tmp)
            (root/"tools").mkdir()
            (root/"tools/build_vint.py").write_text("no such option")
            args = SimpleNamespace(version=VERSION, checks_only=False, profile=root/"x", generated_profile=False)
            with patch.object(release, "ROOT", root), self.assertRaisesRegex(ValueError, "cannot use a recorded profile yet"):
                release.build(args)

    def test_failed_step_stops(self):
        with patch("builtins.print"), self.assertRaisesRegex(ValueError, "exit code 1"):
            release.step("PGO runner", sys.executable, "-c", "raise SystemExit(1)", env=None)

    def test_local_paths_stop_a_release(self):
        home = str(Path.home())
        for number, text in enumerate((home.upper().encode(), home.replace("\\", "/").encode(),
                                       home.encode("utf-16-le"), str(release.ROOT).encode())):
            with tempfile.TemporaryDirectory() as tmp, self.subTest(number):
                with self.assertRaisesRegex(ValueError, "local paths in the release: bin/vint.exe") as error:
                    self.build(Path(tmp), content=b"\x01" + text + b"\x02")
                self.assertNotIn(home, str(error.exception))
                self.assertFalse((Path(tmp)/"release/source.txt").exists())

    def test_groups_run_in_order_and_report_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp)/"log"
            add = lambda text, code=0: [sys.executable, "-c", f"import sys; open({str(log)!r}, 'a').write({text!r}); sys.exit({code})"]
            with patch("builtins.print"):
                release.side_by_side({"one": [add("a"), add("b")]}, None)
                with self.assertRaisesRegex(ValueError, "two checks failed"):
                    release.side_by_side({"two": [add("c", 3), add("d")]}, None)
            self.assertEqual(log.read_text(), "abc")


if __name__ == "__main__":
    unittest.main()
