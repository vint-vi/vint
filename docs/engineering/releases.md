---
id: "releases"
title: "Windows releases"
kind: "runbook"
revision: "dfc7657b6a4744187a3961c3034f2dbaa1824cb9fcab7044887a9db9cf117ab6"
tags: ["GitHub Actions","Windows","releases","packaging","SHA-256","CI"]
symbols: ["VINT_BUILD_VERSION","release_date","release_assets","version_resource","RUNTIME","VENDORED"]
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

The [workflow](../../.github/workflows/windows.yml) fetches the public event commit in the matching Git object format. Its read-only Windows job runs the [engineering check](../../tools/kb.py), Python, launcher and Rust tests, then builds, stamps and packages. Main, pull requests and manual runs exercise packaging without publishing. The isolated tests run serially in scratch directories. The hosted checks do not need game files or exercise a GPU workload.

To publish, check that main passed, then push a new lightweight tag of the form `vYYYY.MM.DD.N` on that tested commit. Verify that its version is newer than the latest stable release. Only a matching tag push on the canonical repository transfers the three outputs to the write-enabled publish job. That job runs no project code. It checks both hashes and the tag target, creates a draft with all assets and publishes it. Examine the public [release list](https://github.com/vint-vi/vint/releases), verify the runner digest and check an isolated extraction before distributing it. For a faulty public build, publish a higher revision with the correction. Do not move an existing release tag.
