---
id: "releases"
title: "Windows releases"
kind: "runbook"
revision: "93fa6b6ea3c3fbb7c706c16df662df5eabbca7f241b73c4cffb01794ea5110e1"
tags: ["Windows","releases","packaging","SHA-256","automatic updates","launcher","rollback"]
symbols: ["VINT_BUILD_VERSION","release_date","release_assets","version_resource","RUNTIME","VENDORED","RunnerAsset","RunnerUpdate","ReleaseFeed","AutoUpdate","CheckRunnerAsync"]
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

[Runner metadata](../../apps/vint/build.rs) carries the build version and compatibility ID `vint.windows-x64.1`. Every Windows build of `vint.exe` also embeds [vint.ico](../../assets/vint.ico), drawn from [icon.png](../../assets/icon.png) at nine sizes from 16 to 256 pixels. The [game window](../../crates/vint-hle/src/modules/lifecycle.rs) and the [launcher](../../launcher/VintLauncher.csproj) use the same icon. A local build without `rc.exe` warns and leaves it out, and a release build stops. The four outputs are `vint-vYYYY.MM.DD.N.zip`, `vint-vYYYY.MM.DD.N-windows-x64.exe` copied from the checked archive, `vint-vYYYY.MM.DD.N-cpu-training.zip` with the sources for **Train VINT** and `SHA256SUMS.txt` covering all three. On 29 December 2026 the proxy in front of the server refused a 114 MB upload, so [publishing](../../tools/release.py) stops at 100,000,000 bytes per file. Packaging has no limit. Since VISE 1.2.2 and Kerosene joined the ZIP it is larger than that and needs another host. Packaging needs 7-Zip, which compresses the ordinary ZIP a little further. The Direct3D debug layer is left out. For `VINT_D3D12_DEBUG`, copy it from the staged runtime into `bin/D3D12`. The checksum file inside the ZIP describes its original contents. Keep the release ZIP, runner and symbols for the same revision together when investigating a regression.

## Check and publish

Everything runs on a Windows PC. There are no hosted checks. Commit the change, then run this from a clean checkout with a new folder outside the repository:

```powershell
python -B tools/release.py build --version 2026.12.30.1 --output C:/releases/2026.12.30.1 --generated-profile
```

Choose the PGO training explicitly. `--generated-profile` trains on the offline workload in its own build cache, so a gameplay profile learned earlier is never reused. `--profile <file>` uses one recorded, merged LLVM profile named `<sha256>.profdata`, which stays private and outside the repository. A missing file, a wrong digest or too many stale counts stops the build. The file does not record its LLVM version, so nothing can detect a mismatch. Record the profile again after a compiler update.

[release.py](../../tools/release.py) refuses uncommitted changes. It runs the [engineering check](../../tools/kb.py), Python, launcher, Rust workspace, bench plugin, one-sample CPU workload and isolated profile and menu tests. The Python and launcher checks run beside each other, and the Rust tests follow alone. It then builds the [PGO runner](../../tools/build_vint.py) with local paths removed, checks its version stamp, stages the pinned runtime and packages the three outputs with a `source.txt` that names the commit and a `profile.txt` that holds the profile digest or `generated`. Neither is uploaded. A release that contains the path of the checkout, home or profile folder is refused. Inherited `VINT_*` settings are dropped. It does not need game files or exercise a GPU workload. See [release QA](quality.md) for the individual commands. Use `--checks-only` to run the tests without a build.

To publish, push main and a new lightweight tag `vYYYY.MM.DD.N` on the commit in `source.txt`, then run this with `VINT_RELEASE_TOKEN_FILE` set to a file that holds only an access token:

```powershell
python -B tools/release.py publish --version 2026.12.30.1 --output C:/releases/2026.12.30.1
```

The token needs write access to repositories on [GTA HUB](https://git.gtahub.st/user/settings/applications). Keep its file outside the repository. The script never prints it or its path and refuses redirects while using it. It checks all hashes and sizes, that the version is newer than the latest release and that the server's tag names the built commit on main. Pass `--notes <file>` to add changes and known issues from a Markdown file. It then creates a draft whose notes list the hashes, uploads the files, publishes the draft and downloads each file without the token to compare its hash. A failure before publication removes the draft that the script created. For a faulty public build, publish a higher revision with the correction. Do not move an existing release tag or edit the hashes in its notes.

The repository uses SHA-256 objects, so the server's copy must have been created with that object format.

## Runner updates

[Desktop startup](../../launcher/Shell.xaml.cs) loads settings first. [Tools](../../launcher/Updates.cs) offers an automatic toggle, status and **Check and update**. Set `AutoUpdate=Off` in `vint.ini` to opt out before opening the launcher. Profile imports cannot change that local preference. The direct runner does not initiate this check. Play cancels an ongoing download. Only the short local install blocks new sessions. A network outage, a quota error or a missing release leaves the installed runner playable.

The [anonymous client](../../launcher/ReleaseFeed.cs) reads the latest stable release from the [release list](https://git.gtahub.st/vint/vint/releases) and compares calendar versions numerically. It requires one Windows x64 runner at the expected address and takes its SHA-256 from the release notes, because the server lists no digests. On 29 December 2026 the server redirected release downloads to `lucia.st`. The client accepts one HTTPS redirect to `https://lucia.st/git/vint/vint/` and no other host. The digest comes from `git.gtahub.st`, so a changed file on the download host is rejected. No credentials, game information or local paths are sent. The feed and digest depend on that server and the repository publisher. There is no independent code-signing key. Launchers from before the move still ask GitHub and need one new full ZIP.

The [installer](../../launcher/RunnerUpdate.cs) checks the original runner against its package checksum. For subsequent upgrades it checks the installed release tag's digest. After download it verifies length and SHA-256, stages a new file beside the runner, verifies the x64 PE header, compatibility ID and version, then checks again for concurrent changes and running processes. It uses `File.Replace` with a temporary backup, verifies the replacement and restores on a failed verification. Only `bin\vint.exe` changes persistently. No archive extraction, elevation or external installer is involved. Source trees, linked paths, modified runners, unstamped builds and the test stamp `2000.01.01.1` are excluded. A different compatibility ID requires a full package and a coordinated launcher change. Keep the ID when a new runner still works with the files of the older package. The [scene tone mappers](../../crates/vint-gpu/src/hdr/tone.rs) do this: without their shader files they fall back to the title's own tone map and log a warning.

The [store](../../launcher/Preferences.cs) uses the installed PE version for `VINT_RELEASE`. The package manifest and `version.txt` still describe the original extraction. Neither saves nor pipeline caches are updated. Real translation changes can still invalidate affected keys. See the [cache map](runtime.md). The [offline suite](../../launcher/tests/Updates.cs) uses fake HTTP and temporary folders to exercise opt-out, invalid metadata, redirect restrictions, digest errors, cancellation, concurrent file changes, rollback and successive upgrades.
