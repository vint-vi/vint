---
id: "releases"
title: "Windows releases"
kind: "runbook"
revision: "94336e0b53c008c557e5193433bdac0c33db6b3fc22f3d89d4f02a4bb534252e"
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

[Runner metadata](../../apps/vint/build.rs) carries the build version and compatibility ID `vint.windows-x64.1`. Every Windows build of `vint.exe` also embeds [vint.ico](../../assets/vint.ico), drawn from [icon.png](../../assets/icon.png) at nine sizes from 16 to 256 pixels. The [game window](../../crates/vint-hle/src/modules/lifecycle.rs) and the [launcher](../../launcher/VintLauncher.csproj) use the same icon. A local build without `rc.exe` warns and leaves it out, and a release build stops.

The [GitHub release](https://github.com/vint-vi/vint/releases/latest) contains five payloads and SHA256SUMS.txt. Use `vint-v<version>-full.zip` for one extraction with both runtimes and the CPU training sources. Smaller installs can combine the standard ZIP with the matching optional native and CPU training ZIPs. The Windows x64 runner matches the regular ZIP's runner byte for byte. The [assembly step](../../tools/package_full.py) checks paths, contents, versions, pins, both embedded manifests and the combined ZIP. Packaging requires 7-Zip. For `VINT_D3D12_DEBUG`, copy the debug layer from the staged runtime to `bin/D3D12`.

## Check and publish

GitHub is the primary host. The GTA HUB repository mirrors the same SHA-256 commits. Configure `origin` to fetch from `https://github.com/vint-vi/vint`, with that address first and `ssh://git@ssh.gtahub.st/vint/vint.git` second in its push URLs. Keep `gtahub` as a separate remote to verify or retry a mirror push. A push to multiple servers can succeed on only one. Check both main refs before releasing.

Run the [Windows release workflow](../../.github/workflows/windows.yml) on request from `main`. Add public notes to `release/notes/<version>.md` before dispatching with **publish** enabled. Leave that switch off for a build-only run. Read-only Windows jobs build the same Git commit with the two pinned toolchains. The regular job runs the [local release checks](../../tools/release.py) with a generated offline CPU profile. The native job fetches locked dependencies, verifies SDK files through the native build script, runs the application tests and packages a separate offline release. A fresh Windows job assembles and verifies the combined ZIP. See [build details](runtime.md) and [release QA](quality.md).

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
python -B tools/release.py build --version 2026.12.30.3 --output C:/releases/2026.12.30.3 --generated-profile
```

Choose the PGO training explicitly. `--generated-profile` trains on the offline workload in its own build cache, so a gameplay profile learned earlier is never reused. `--profile <file>` uses one recorded, merged LLVM profile named `<sha256>.profdata`, which stays private and outside the repository. A missing file, a wrong digest or too many stale counts stops the build. The file does not record its LLVM version, so nothing can detect a mismatch. Record the profile again after a compiler update.

[release.py](../../tools/release.py) refuses uncommitted changes. It runs the [engineering check](../../tools/kb.py), Python, launcher, Rust workspace, bench plugin, one-sample CPU workload and isolated profile and menu tests. The Python and launcher checks run beside each other, and the Rust tests follow alone. It then builds the [PGO runner](../../tools/build_vint.py) with local paths removed, checks its version stamp, stages the pinned runtime and packages the three outputs with a `source.txt` that names the commit and a `profile.txt` that holds the profile digest or `generated`. Neither is uploaded. A release that contains the path of the checkout, home or profile folder is refused. Inherited `VINT_*` settings are dropped. It does not need game files or exercise a GPU workload. See [release QA](quality.md) for the individual commands. Use `--checks-only` to run the tests without a build.

## Runner updates

[Desktop startup](../../launcher/Shell.xaml.cs) loads settings first. [Tools](../../launcher/Updates.cs) offers an automatic toggle, status and **Check and update**. Set `AutoUpdate=Off` in `vint.ini` to opt out before opening the launcher. Profile imports cannot change that local preference. The direct runner does not initiate this check. Play cancels an ongoing download. Only the short local install blocks new sessions. A network outage, a quota error or a missing release leaves the installed runner playable.

The [anonymous client](../../launcher/ReleaseFeed.cs) checks the latest stable [GitHub release](https://github.com/vint-vi/vint/releases/latest). The one uploaded Windows runner must have the expected name and canonical HTTPS URL. Its GitHub SHA-256 must match the single checksum line for that runner in the release notes. An exact historical installed-tag lookup can use just the GitHub digest when older notes omit the line. The client permits one redirect to the production release path on the two approved GitHub asset hosts. No local credentials or game details are sent. This trusts the GitHub repository publisher. There is no independent code-signing key. Launchers using the former GTA HUB feed need a one-time package refresh.

The [installer](../../launcher/RunnerUpdate.cs) checks the original runner against its package checksum. For subsequent upgrades it checks the installed release tag's digest. After download it verifies length and SHA-256, stages a new file beside the runner, verifies the x64 PE header, compatibility ID and version, then checks again for concurrent changes and running processes. It uses `File.Replace` with a temporary backup, verifies the replacement and restores on a failed verification. Only `bin\vint.exe` changes persistently. No archive extraction, elevation or external installer is involved. Source trees, linked paths, modified runners, unstamped builds and the test stamp `2000.01.01.1` are excluded. A different compatibility ID requires a full package and a coordinated launcher change. Keep the ID when a new runner still works with the files of the older package. The [scene tone mappers](../../crates/vint-gpu/src/hdr/tone.rs) do this: without their shader files they fall back to the title's own tone map and log a warning.

The [store](../../launcher/Preferences.cs) uses the installed PE version for `VINT_RELEASE`. The package manifest and `version.txt` still describe the original extraction. Neither saves nor pipeline caches are updated. Real translation changes can still invalidate affected keys. See the [cache map](runtime.md). The [offline suite](../../launcher/tests/Updates.cs) uses fake HTTP and temporary folders to exercise opt-out, invalid metadata, redirect restrictions, digest errors, cancellation, concurrent file changes, rollback and successive upgrades.
