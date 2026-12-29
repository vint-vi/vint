---
id: "releases"
title: "Windows releases"
kind: "runbook"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["GitHub Actions","Windows","releases","packaging","SHA-256","CI","automatic updates","launcher","rollback"]
symbols: ["VINT_BUILD_VERSION","release_date","release_assets","version_resource","RUNTIME","VENDORED","RunnerAsset","RunnerUpdate","GitHubReleases","AutoUpdate","CheckRunnerAsync"]
---

# Windows releases

## Reproduce a package

Use the [Windows build environment](runtime.md) with Python 3.10+, MSVC, the Windows SDK containing both `dxc.exe` and `rc.exe` and the [desktop build tools](launcher.md). Run these commands from a clean checkout. Set `$stage` to a new folder outside the repository. Use a real date, zero-padded month and day and a revision from 1 through 65535 without leading zeros. For a local build that should stay outside the release channel, omit `VINT_BUILD_VERSION`.

```powershell
$env:VINT_BUILD_VERSION = '2026.12.15.1'
$env:CARGO_PROFILE_RELEASE_DEBUG = '0'
cargo build --locked --release -p vint
./tools/build-launcher.ps1
python tools/fetch_runtime.py --output "$stage/bin"
python tools/package_vint.py --runtime "$stage/bin" --output "$stage/dist" --version $env:VINT_BUILD_VERSION --release-assets
```

[Runtime staging](../../tools/fetch_runtime.py) downloads three signed AMD SDK binaries at a fixed revision, SDL 3.4.20 and the Direct3D 12 SDK 1.621.0. The archive bytes and named DLLs must match their SHA-256 pins. For an offline check, pass `--downloads` with a directory containing the same five files under their original names. The denoiser, notices and VISE bundle ship in source. The [packager](../../tools/package_vint.py) checks its allowlist, shader sidecars and all ZIP entries before writing. Never package from a player's live installation.

[Runner metadata](../../apps/vint/build.rs) carries the build version and compatibility ID `vint.windows-x64.1`. The three outputs are `vint-vYYYY.MM.DD.N.zip`, `vint-vYYYY.MM.DD.N-windows-x64.exe` copied from the checked archive and `SHA256SUMS.txt` covering both. The checksum file inside the ZIP describes its original contents. Keep the release ZIP, runner and symbols for the same revision together when investigating a regression.

## Check and publish

The [workflow](../../.github/workflows/windows.yml) fetches the public event commit in the matching Git object format. Its read-only Windows job runs the [engineering check](../../tools/kb.py), Python, launcher and Rust tests, then builds, stamps and packages. Main, pull requests and manual runs exercise packaging without publishing. The workspace run includes integration and documentation tests. CI copies the independent bench plugin into a fresh temporary directory and runs its offline release tests. The isolated profile and menu tests run serially in scratch directories. See [release QA](quality.md) for local commands and coverage. The hosted checks do not need game files or exercise a GPU workload.

To publish, check that main passed, then push a new lightweight tag of the form `vYYYY.MM.DD.N` on that tested commit. Verify that its version is newer than the latest stable release. Only a matching tag push on the canonical repository transfers the three outputs to the write-enabled publish job. That job runs no project code. It checks both hashes and the tag target, creates a draft with all assets and publishes it. Examine the public [release list](https://github.com/vint-vi/vint/releases), verify the runner digest and check an isolated extraction before distributing it. For a faulty public build, publish a higher revision with the correction. Do not move an existing release tag.

## Runner updates

[Desktop startup](../../launcher/Shell.xaml.cs) loads settings first. [Tools](../../launcher/Updates.cs) offers an automatic toggle, status and **Check and update**. Set `AutoUpdate=Off` in `vint.ini` to opt out before opening the launcher. Profile imports cannot change that local preference. The direct runner does not initiate this check. Play cancels an ongoing download. Only the short local install blocks new sessions. A network outage, a quota error or a missing release leaves the installed runner playable.

The [anonymous client](../../launcher/GitHubReleases.cs) reads [the latest stable release](https://docs.github.com/en/rest/releases/releases#get-the-latest-release) and compares calendar versions numerically. It requires one uploaded Windows x64 asset with the expected GitHub URL and a [SHA-256 asset digest](https://docs.github.com/en/rest/releases/assets#get-a-release-asset). Bounded HTTPS requests accept only GitHub release asset hosts for redirects. No credentials, game information or local paths are sent. The feed and asset digest depend on GitHub and the repository publisher. There is no independent code-signing key.

The [installer](../../launcher/RunnerUpdate.cs) checks the original runner against its package checksum. For subsequent upgrades it checks the installed release tag's digest. After download it verifies length and SHA-256, stages a new file beside the runner, verifies the x64 PE header, compatibility ID and version, then checks again for concurrent changes and running processes. It uses `File.Replace` with a temporary backup, verifies the replacement and restores on a failed verification. Only `bin\vint.exe` changes persistently. No archive extraction, elevation or external installer is involved. Source trees, linked paths, modified runners, unstamped builds and the CI test stamp are excluded. A different compatibility ID requires a full package and a coordinated launcher change. Keep the ID when a new runner still works with the files of the older package. The [scene tone mappers](../../crates/vint-gpu/src/hdr/tone.rs) do this: without their shader files they fall back to the title's own tone map and log a warning.

The [store](../../launcher/Preferences.cs) uses the installed PE version for `VINT_RELEASE`. The package manifest and `version.txt` still describe the original extraction. Neither saves nor pipeline caches are updated. Real translation changes can still invalidate affected keys. See the [cache map](runtime.md). The [offline suite](../../launcher/tests/Updates.cs) uses fake HTTP and temporary folders to exercise opt-out, invalid metadata, redirect restrictions, digest errors, cancellation, concurrent file changes, rollback and successive upgrades.
