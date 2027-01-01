---
id: "runtime"
title: "Build and source map"
kind: "source"
revision: "934ba8cb5bc31e7a2d4b9983052a6f68a5b951d8df0df28e16ddd34d4aec4e69"
tags: ["architecture","build","windows","rust","EngineHook","packaging","VISE"]
symbols: ["build_native","package_vint","vint-native","VINT_NATIVE_TARGET_DIR","check_native_mod_sites"]
---

# Build and source map

VINT has two Cargo workspaces and a C# launcher in one checkout. The game runs on `bin/native/vint-native.exe`.

| Part | Contents |
|---|---|
| [`native/`](../../native/Cargo.toml) | The renderer and game host. Crates keep the upstream `enginehook-*` names. |
| [`launcher/`](../../launcher/VintLauncher.csproj) | The [desktop launcher](launcher.md), a .NET Framework 4.8 WPF program. |
| [`crates/`](../../Cargo.toml) | The renderer uses [OSD](../../crates/vint-osd/src/lib.rs), [pacing](../../crates/vint-pacing/src/lib.rs), [weather](../../crates/vint-weather/src/lib.rs) and [title data](../../crates/vint-game/src/lib.rs) through Cargo path dependencies. The root workspace also tests output policy and locale catalogs. |
| [`apps/vint`](../../apps/vint/src/main.rs) | A small program whose [identity the updater checks](releases.md#why-vintexe-still-ships). It never starts the game. |
| [`shaders/`](../../shaders/renodx/SOURCE.txt) | HDR shader code compiled into the native renderer. |

Use `vint.ini`, `.vint-root`, `vint-*` crates and `VINT_*` switches in VINT's own code. Keep title files, derived caches, saves, captures and logs outside the repository.

## Build the launcher and shared crates

The [toolchain file](../../rust-toolchain.toml) pins Rust for the root workspace on `x86_64-pc-windows-msvc`. Install MSVC, the Windows SDK and the [launcher's build tools](launcher.md#build-and-run), then run these from the checkout root.

```powershell
cargo test --locked --workspace
./tools/build-launcher.ps1
./tools/test-launcher.ps1
```

### Trace the renderer with Graphify

[Image loading](../../native/crates/enginehook-loader/src/lib.rs), [PE parsing](../../native/crates/enginehook-pe/src/lib.rs) and [format decoding](../../native/crates/enginehook-formats/src/lib.rs) belong to the native workspace. The root [patch helpers](../../crates/vint-loader/src/detour.rs) support [weather](full-renderer.md#dynamic-weather-and-rain). Seasonal checks the [build digest and site table](../../crates/vint-game/src/hooks.rs) before installing any patch. The [settings](../../native/crates/enginehook-settings/src/profiles.rs) and [offline store](../../native/crates/enginehook-hle/src/modules/xstore.rs) crates use `vint-game` directly for the PS5 Pro preset and add-on choices.

Run these queries in the [Graphify worktree](../../AGENTS.md). Its graph tracks `origin/main`. Check the commit in `graphify-out/GRAPH_REPORT.md` and confirm callers in the current checkout, particularly for trait calls and functions passed as callbacks.

```powershell
graphify def FullRendererStatus
graphify callers installed_ranges
graphify def install_all_atomic
graphify callers store.rs:read_stored
```

For unpushed changes, run `cargo tree --locked --offline -p enginehook-adapter --depth 2` in `native/` to verify the compiled dependencies. The first renderer's source is linked from the [engineering guide](README.md).

## Build the renderer

The [EngineHook 3.2.0 source](../../native/UPSTREAM.md) is a [separate Cargo workspace](../../native/Cargo.toml) with its own lockfile and pinned compiler. The root workspace excludes it. DXC reads the [RenoDX](../../shaders/renodx/SOURCE.txt) and `shaders/hdr` folders, so keep both workspaces in the same checkout.

On Windows x64 install the Rust version in [the native toolchain file](../../native/rust-toolchain.toml), MSVC and the Windows SDK. Use a populated offline Cargo cache and place the verified SDK files listed in [the vendor manifest](../../native/crates/enginehook-d3d12/build_vendor.rs) under `native/vendor/`. Keep this folder local. From the VINT root run `python -B tools/build_native.py` with Python 3.11 or newer.

The [helper](../../tools/build_native.py) selects the pinned compiler, clears both Rust flag overrides so Cargo reads [the native CPU flags](../../native/.cargo/config.toml), and builds the locked standard release offline. It refuses missing or mismatched SDK files before any download. The default output is `native/target/release/vint-native.exe` with its own runtime DLLs and notices. The helper isolates the DLLs from shared Cargo target and build directories. To use another location, set `VINT_NATIVE_TARGET_DIR` to a dedicated folder. Keep the complete runtime together.

For a shared SDK, set `ENGINEHOOK_WORKSPACE` to the absolute directory containing `vendor/`. The [workspace lookup](../../native/crates/enginehook-cache/build_workspace.rs) also looks for `game/title/` there. The [D3D12 build](../../native/crates/enginehook-d3d12/build.rs) passes the selected compiler and signed FidelityFX folder to its tests. [SDK download tests](../../native/crates/enginehook-d3d12/tests/vendor_download.rs) use a loopback fixture and check that offline mode refuses an incomplete SDK before any request.

Run the three [upstream checks](../../native/tools/README.md) inside `native/`. Use `cargo test --locked --offline` there for the application and `cargo test --locked --offline -p enginehook-host` for [output isolation](../../native/crates/enginehook-host/src/policy.rs). Set `CARGO_NET_OFFLINE=true` when invoking Cargo directly to prevent SDK downloads too. Use a dedicated `ENGINEHOOK_HOME` for test data and an existing prepared `ENGINEHOOK_CACHE_DIR` outside both source trees. Use copied saves for tests. The benchmark uses a separate new game. For comparison keep the game, driver, settings, cache state and camera route fixed, with profiling and pictures disabled during scored flights.

### Package the renderer

Build both packages from the same source revision. Set `$Version` to the same `YYYY.MM.DD.N` release number in both calls. Use the output of [the runtime helper](../../tools/fetch_runtime.py) as `$TrustedBin`, a new output directory outside the checkout in `$LocalStage` and a dedicated Cargo target in `$NativeTarget`. Build the launcher first. The [native build helper](../../tools/build_native.py) accepts `--for-package` to preserve the configured CPU target, remap local paths and omit debug information.

```powershell
$env:VINT_NATIVE_TARGET_DIR = $NativeTarget
python -B tools/build_native.py --for-package
$NativeBin = Join-Path $NativeTarget release
python -B tools/package_vint.py --runtime $TrustedBin --output $LocalStage --version $Version --release-assets
python -B tools/package_vint.py --native-runtime $NativeBin --output $LocalStage --version $Version
python -B tools/package_vint.py --native-runtime $NativeBin --output $LocalStage --version $Version --verify-native
```

The [packager](../../tools/package_vint.py) verifies the native SDK hashes, EngineHook notices and local build paths. It includes the signed FidelityFX providers, DirectStorage, Agility Core, provenance, RenoDX and font notices. It omits the D3D12 debug layer, DXC, AGS and user files. `--verify-native` compares the native ZIP entries with the selected build and checks the adjacent `.zip.sha256` file. The [packaging tests](../../tools/test_package_vint.py) compare SDK pins with the native build manifest and check tampered archives.

Players use the [combined full ZIP](releases.md). For a split install extract `vint-v<version>.zip` first and the matching `vint-v<version>-native.zip` into the same root beside `vint-launcher.exe`. All native entries, including `version.txt` and `SHA256SUMS.txt`, live under `bin/native/`. The [package updater](../../launcher/RunnerUpdate.cs) keeps an installed native runtime in sync. The [release workflow](../../.github/workflows/windows.yml) includes the native ZIP and the combined package. Supply complete matching source with any binary release and retain [EngineHook's notices](../../native/UPSTREAM.md). The native build includes GPL version 3-only files.

### Review experimental menu compatibility

Enable **Mods → VISE loader**. **Insert** opens VISE 1.2.2 and **F7** opens the optional Kerosene 0.15.0-alpha menu. The [launcher](../../launcher/ViseNative.cs) prepares the selected bundled menus with separate settings. The [native host](../../native/apps/enginehook/src/vise.rs) checks the pinned files, title and site tables for supervised play. For trusted ASI plugins and Luau scripts, opt into [custom VISE selections](full-renderer.md#vise-and-kerosene).

With either menu active the [adapter](../../native/crates/enginehook-adapter/src/boot.rs) skips the extra Graphics tab. VISE checks the original bytes for `settings.row_visibility` where the tab would install `row_state`. Use **F10** for graphics settings.

Run the [offline audit](../../tools/check_native_mod_sites.py) from the repository root. The first command checks the bundled profiles and native tables. For the second, provide local copies of both tagged source ZIPs. It compares static hook and validation ranges, including the known graphics tab conflict. The audit leaves 85 runtime profile locators unresolved. Computed addresses, hook timing and behavior in play still need separate checks.

```powershell
python -B tools/check_native_mod_sites.py
python -B tools/check_native_mod_sites.py --vise-source $ViseSourceZip --kerosene-source $KeroseneSourceZip
```

## Manage private run storage

Put `vint-private/` beside the primary checkout, including when working from a nested Git worktree. The [output policy](../../crates/vint-core/src/policy.rs) checks both the requested and resolved paths. A link inside a checkout does not make it a valid output location.

1. Check free space and budget for the seed, the largest simultaneous attempts, build outputs and staging. Create one `<task>-<date>-<id>/` directory. Record the owner, revision, purpose, retention decisions and exact scratch paths in a manifest there. Keep `results/` and `scratch/` separate.
2. For ordinary development, reuse `target/` and `native/target/` separately. The [launcher script](../../tools/build-launcher.ps1) reads `target/release/vint.exe` directly. Avoid global Cargo target overrides. For an isolated package, scope `VINT_NATIVE_TARGET_DIR` to the [native build](../../tools/build_native.py) in a dedicated shell and put its target and unpacked staging under `scratch/`.
3. For repeated flights, keep one unchanged private seed per configuration. Give each attempt its own `ENGINEHOOK_HOME` and `ENGINEHOOK_CACHE_DIR` under `scratch/`. Use independent save copies. After the process exits, collect settings, build hashes, manifests, raw timings, logs, reports and relevant captures or dumps under `results/`. Check cache subdirectories for journals and logs. Verify archived files by reading them back and comparing hashes.
4. Before the next attempt, check active processes and `git worktree list`. Resolve each recorded scratch path and inspect it for links, nested checkouts and files that need to survive. Delete only verified disposable outputs. Repeat after failures and on resumption. Keep the seed until comparisons finish. Retain release ZIPs, checksums, verified SDKs and any requested baseline. Measure free space again on the same volume. Hard links and compression can make the sum of file lengths misleading.
