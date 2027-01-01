---
id: "releases"
title: "Windows releases"
kind: "runbook"
revision: "934ba8cb5bc31e7a2d4b9983052a6f68a5b951d8df0df28e16ddd34d4aec4e69"
tags: ["Windows","releases","packaging","SHA-256","automatic updates","launcher","rollback"]
symbols: ["VINT_BUILD_VERSION","release_date","release_assets","version_resource","training_source","RUNTIME","VENDORED","RunnerAsset","RunnerUpdate","ReleaseFeed","AutoUpdate","CheckRunnerAsync"]
---

# Windows releases

## Check edition support

The native [Windows job](../../.github/workflows/windows.yml) runs the [edition check](../../tools/check_editions.py) before uploading its package. Run `python -B tools/check_editions.py native` from the repository root after fetching the locked dependencies. It runs the offline store test in a fresh process for both packs by default, each pack alone, neither and the legacy explicit setting for both. A missing or skipped test fails the job.

The [launcher tests](../../launcher/tests/FullRendererChecks.cs) cover independent switches, older profiles and the environment sent to the renderer. The [host test](../../native/crates/enginehook-hle/src/modules/xstore.rs) checks the individual requests and rejects unrelated or incomplete IDs. In-game item visibility still needs a separate play check.

## Reproduce a package

Use the [Windows build environment](runtime.md) with Python 3.10+, MSVC, the Windows SDK containing `rc.exe` and the [desktop build tools](launcher.md). Run these commands from a clean checkout. Set `$stage` to a new folder outside the repository. Use a real date, zero-padded month and day and a revision from 1 through 65535 without leading zeros. For a local build that should stay outside the release channel, omit `VINT_BUILD_VERSION`.

```powershell
$env:VINT_BUILD_VERSION = '2026.12.15.1'
$env:CARGO_PROFILE_RELEASE_DEBUG = '0'
cargo build --locked --release -p vint
./tools/build-launcher.ps1
python tools/fetch_runtime.py --output "$stage/bin"
python tools/package_vint.py --runtime "$stage/bin" --output "$stage/dist" --version $env:VINT_BUILD_VERSION --release-assets
```

These commands package the launcher. The renderer is [built and packaged separately](runtime.md#package-the-renderer).

[Runtime staging](../../tools/fetch_runtime.py) downloads SDL 3.4.20 for controllers in the launcher. The archive bytes and the DLL must match their SHA-256 pins. For an offline check, pass `--downloads` with a directory containing the same archive under its original name. The VISE bundle and notices ship in source. The [packager](../../tools/package_vint.py) checks its allowlist and all ZIP entries before writing. Never package from a player's live installation.

The [GitHub release](https://github.com/vint-vi/vint/releases/latest) contains five payloads and SHA256SUMS.txt. Players use `vint-v<version>-full.zip`. The [assembly step](../../tools/package_full.py) checks paths, contents, versions, pins, both embedded manifests and the combined ZIP. Packaging requires 7-Zip.

## Why vint.exe still ships

`bin/vint.exe` was the first renderer. It is now a [small program](../../apps/vint/src/main.rs) that never starts the game. The launcher still checks its identity before it installs a release, so every release needs this shape.

- `vint-v<version>-windows-x64.exe` is a release asset, identical to `bin/vint.exe` in the ZIP and listed in the notes' checksums.
- The Windows file description is **VINT Runner** for both the compatibility executable and the [native executable](../../native/apps/enginehook/build.rs). The product name is VINT. The WPF launcher keeps its own display name.
- [The compatibility executable’s metadata](../../apps/vint/build.rs) carries the product name VINT, the exact version and the compatibility ID `vint.windows-x64.2`. A release build without `rc.exe` stops.
- The full ZIP holds `tools/pgo-source.zip`. It now contains a note instead of compiler training sources.
- The ZIP has no paths outside the [package list](../../launcher/PackageFiles.cs) those launchers know.

**Launchers from before the renderer was removed refuse these releases.** They expect the compatibility ID `vint.windows-x64.1`, report **Incompatible runner. Use the full VINT release.** and leave their files alone. This is deliberate. Launchers up to 2026.12.29 replace `bin/vint.exe` alone and would end up without a renderer. Everyone extracts the full ZIP once, then updates work again. Launchers from 2026.12.30 onwards download the package before refusing it. They repeat that at each start while automatic updates are on. Change the ID again only when a release must not install over earlier ones.

## Check and publish

GitHub is the primary host. The GTA HUB repository mirrors the same SHA-256 commits. Configure `origin` to fetch from `https://github.com/vint-vi/vint`, with that address first and `ssh://git@ssh.gtahub.st/vint/vint.git` second in its push URLs. Keep `gtahub` as a separate remote to verify or retry a mirror push. A push to multiple servers can succeed on only one. Check both main refs before releasing.

Run the [Windows release workflow](../../.github/workflows/windows.yml) on request from `main`. Add public notes to `release/notes/<version>.md` before dispatching with **publish** enabled. Leave that switch off for a build-only run. Read-only Windows jobs build the same Git commit with the two pinned toolchains. The regular job runs the [local release checks](../../tools/release.py) and packages the launcher. The native job fetches locked dependencies, verifies SDK files through the native build script, runs the application tests and packages a separate offline release. A fresh Windows job assembles and verifies the combined ZIP. See [build details](runtime.md).

Only the final job can create a tag or release. It checks the current main commit, version ordering, filenames and hashes, creates a new lightweight tag and uploads all six assets to a draft. The server's SHA-256 digests must match before publication. Inspect any draft after an interrupted release. Never move a published tag. Correct a public build with a higher version.

After publication fetch the exact tag, verify it against the build revision and push that tag to GTA HUB. [The mirror helper](../../tools/mirror_release.py) checks both tags, the public source release and its checksums, then creates external links in a new GTA HUB draft. Verify the dry run before using `--apply` with `GTAHUB_TOKEN` set for that process. Keep this credential outside Git and CI. A failure leaves an incomplete draft available for review. The old file-upload command is for historical packages and has a 100 MB per-file limit.

```powershell
$tag = 'v2026.12.30.3'
git fetch origin "refs/tags/${tag}:refs/tags/$tag"
$commit = git rev-parse "refs/tags/$tag"
git push gtahub "refs/tags/${tag}:refs/tags/$tag"
python -B tools/mirror_release.py --tag $tag --commit $commit
python -B tools/mirror_release.py --tag $tag --commit $commit --apply
```

## Local release checks

Run from a clean Windows checkout with an empty output directory outside the source tree.

```powershell
python -B tools/release.py build --version 2026.12.30.3 --output C:/releases/2026.12.30.3
```

[release.py](../../tools/release.py) refuses uncommitted changes. It runs the [engineering check](../../tools/kb.py), Python, launcher and root workspace tests, builds the launcher and the updater program, checks the version stamp, stages the pinned runtime and packages the outputs with a `source.txt` that names the commit. That file is not uploaded. A release that contains the path of the checkout or home folder is refused. Inherited `VINT_*` settings are dropped. It does not need game files or exercise a GPU. Use `--checks-only` to run the tests without a build.

The [local publisher](../../tools/release.py) closes failed HTTP responses before following a public download redirect. Its errors report the request method, URL without the query and HTTP status. Server responses can echo credentials, so the [release tests](../../tools/test_release.py) check that error bodies stay out of the log.

## Package updates

[Desktop startup](../../launcher/Shell.xaml.cs) loads settings first. [Tools](../../launcher/Updates.cs) offers an automatic toggle, status and **Check and update**. Set `AutoUpdate=Off` in `vint.ini` to opt out before opening the launcher. Profile imports cannot change that local preference. Play cancels an ongoing download. Only the short local install blocks new sessions. A network outage, a quota error or a missing release leaves the installed version playable.

The [anonymous client](../../launcher/ReleaseFeed.cs) checks the latest stable [GitHub release](https://github.com/vint-vi/vint/releases/latest). Both the selected ZIP and the Windows runner require unique uploaded assets with their expected names, canonical HTTPS URLs and matching SHA-256 digests in the API and release notes. An exact historical installed-tag lookup can use just the GitHub digest when older notes omit the line. The client permits one redirect to the production release path on the two approved GitHub asset hosts. No local credentials or game details are sent. This trusts the GitHub repository publisher. There is no independent code-signing key. Launchers using the former GTA HUB feed need a one-time package refresh.

[Overview and the update controls](../../launcher/Updates.cs) look for `bin/native/vint-native.exe`. When it is missing, **Download renderer** can install the full package even at the installed version. A copy of `bin/vint.exe` alone cannot enable automatic updates.

The [installer](../../launcher/RunnerUpdate.cs) checks a present `bin/vint.exe` against its package manifest or the exact published tag after a legacy runner-only upgrade. A failed check stops the update. It can complete a partial upgrade at the same version. If this compatibility program is absent, the installer checks both version files and `vint-native.exe` against the installed manifests before accepting the package version. If both executables are absent, extract the full ZIP.

The [package reader](../../launcher/PackageFiles.cs) limits streamed and expanded bytes, rejects links, duplicate paths and unknown locations, checks the embedded manifests and verifies the matching versions. The runner must also pass the x64 PE, compatibility ID and independent digest checks. Changed originals and conflicting additions stop installation. Keep custom files separate from packaged files. Source checkouts and unstamped builds cannot update themselves.

The installer takes a mutex, then checks again for a running game and changed files. It moves previous versions of changed or retired files into a unique `backups/update-*` folder. It installs staged files on the same volume and updates the manifests last. A failed swap or verification reverses the moves. Power loss can interrupt this sequence. An unfinished install leaves a `.vint-update-pending.txt` file at the package root with the backup location and list of changes. Restore the old files or extract a clean package before removing the note. Reopen the launcher to load the updated executable. The [store](../../launcher/Preferences.cs) refreshes the package and runner versions. Settings, saves, user mods and converted files stay in place.

The [offline suite](../../launcher/tests/Updates.cs) exercises opt-out, metadata and redirect restrictions, digest errors, hostile ZIP entries, cancellation, concurrent edits, rollback, an installation without the renderer and upgrades from older launchers.
