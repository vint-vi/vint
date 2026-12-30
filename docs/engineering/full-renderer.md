---
id: "full-renderer"
title: "Full renderer in the VINT launcher"
kind: "source"
revision: "778fa5939b60170ab7092f888a0b7ae8ec77a8dabf70430c4d0ebf46b42caeff"
tags: ["EngineHook","Windows","WPF","Full renderer","PS5 Pro","AVX2","preparation","saves","F9","F10"]
symbols: ["FullRenderer","FullRendererStatus","FullRendererFolder","FullRendererPage","RunFullRenderer","CopySaves","inspect_preparation","ENGINEHOOK_HOME","ENGINEHOOK_CONFIG"]
---

# Full renderer in the VINT launcher

**Experiments → Use the full renderer** selects the optional [EngineHook 3.2.0 runtime](../../native/UPSTREAM.md). New installs, old preferences, Reset and presets use the normal renderer. [Portable profiles](../../launcher/Preferences.cs) omit the opt-in and cache path. Selecting the switch opens [the setup page](../../launcher/FullRendererPage.cs) without starting a conversion. **Use normal renderer** switches back without removing data. The [retired hybrid experiments](hybrid.md) have no gameplay path.

## Local build and layout

Build the [regular runner and launcher](runtime.md) and the [separate native workspace](runtime.md#separate-enginehook-build). For a local preview outside the source tree keep the regular package layout and place the following files from the native release directory under `bin/native/`.

- `vint-native.exe`, `dstorage.dll` and `dstoragecore.dll`
- `amd_fidelityfx_loader_dx12.dll` and `amd_fidelityfx_upscaler_dx12.dll`
- The complete native `D3D12/` and `licenses/` folders

Keep the normal runner and its libraries in `bin/`. The VINT updater updates only that runner. The [native build](../../tools/build_native.py) requires a separate Cargo target and a populated offline vendor directory. Native cache tests also use the DirectStorage 1.4.0 SDK headers from the package pinned in [the SDK manifest](../../native/crates/enginehook-d3d12/build_vendor.rs). Keep SDK files out of Git. See the [source and distribution notices](../../native/UPSTREAM.md) before packaging.

## Compatibility and preparation

[Play and precompile](../../launcher/Actions.cs) branch before regular cache, settings or mod installation. [The launcher](../../launcher/FullRenderer.cs) checks for running instances, AVX2, an AMD adapter and the optional binary. It strips inherited VINT and EngineHook environment overrides. It writes its own `enginehook.toml`, INI and settings snapshot in `native-data/`. The child receives that folder as `ENGINEHOOK_HOME` and the TOML path as `ENGINEHOOK_CONFIG`. The game and conversion locations are separate. Keep the original game installed.

**Check setup** runs the native [supervisor](../../native/apps/enginehook/src/supervision.rs) with `status <exe> --progress-json`. It verifies the executable identity, game package and archive checks before launching work. The [adapter check](../../native/crates/enginehook-adapter/src/device/mod.rs) tests AMD and GPU upload heap support, including the Resizable BAR requirement. The launcher warns below 32 GB of RAM. An unknown image stops setup. Existing converted data stays in place.

Select an ordinary local folder outside the game, VINT data, binaries and other caches. The default is `native-cache/`. A first preparation requires 190 GiB free. [Status](../../native/apps/enginehook/src/supervision/status.rs) estimates remaining conversion space from the current generation of both payloads. Old versions and unrelated files cannot reduce the estimate. Space used on the page counts recognized files in all converted generations. Shader and pipeline work can remain after both payloads are complete.

**Prepare files** calls `prewarm <exe> --progress-json`. Progress, completion and errors arrive as individual JSON lines. Stop writes `stop` to standard input. Closing during preparation requests a stop. Lost input also requests a stop. [The store](../../native/crates/enginehook-cache/src/store.rs) checkpoints work as it goes. Use **Check setup → Resume** after interruption. Readiness requires the archive and texture completion stamps plus the [shader and pipeline checks](../../native/crates/enginehook-d3d12/src/pipeline/prepare/preparation.rs). A clean exit alone cannot mark the renderer ready.

**Play** checks again, presents unsupported choices and calls `play <exe> --progress-json --no-mods`. The title starts separately after preparation. Error details and an Open log action remain in VINT. Changing renderer requires a user choice.

## Settings and saves

[Settings mapping](../../launcher/FullRendererSettings.cs) applies the console table before explicit graphics overrides. The [native reader](../../native/crates/enginehook-settings/src/file.rs) expands `vint_profile` and saves resolved controls through F10. The launcher compares the last settings it sent with the next selection to preserve unrelated F10 edits. The [F9 panels](osd-design-system.md#f9-performance) share the same cycle and gauge painter. Native measurements, persistence and F10 options differ. Frame generation, HDR, VISE, Kerosene and Ray Regeneration remain outstanding on the full renderer. The normal renderer keeps its existing settings.

The console [profile](../../native/crates/enginehook-settings/src/profiles.rs) is the starting point. The confirmation lists skipped VINT overrides individually. Those controls follow the native profile, retained F10 settings or the game's own values. The [EngineHook cap](../../native/crates/enginehook-d3d12/src/present/pacer.rs) runs before input during play, with an after-present fallback in menus and loading screens. It is distinct from [VINT presentation scheduling](../../crates/vint-gpu/src/pacing.rs). The flight results do not isolate either pacer.

[Save transfer and removal](../../launcher/FullRendererFiles.cs) run only while both renderers are idle. The first play offers a copy if there are standard story saves and no full renderer slots. The two stores live in `data/` and `native-data/saves/`. The launcher stages only story slot versions in a temporary profile and runs [native import validation](../../native/crates/enginehook-saves/src/import.rs). It then [backs up the destination](../../launcher/Runtime.cs) and adds each validated slot as a new version. A failed validation leaves the destination unchanged. Each slot commits independently. A disk failure during a multi-slot transfer can leave some slots copied. Compare dates before copying back. The weather fix defaults off in this path.

**Remove files** previews the folder and size. It validates both store families, their versioned directories, producer markers and individual paths before deleting recognized converted files. It refuses junctions. It leaves the game, shader caches, settings, saves and other files in place. Recheck setup after changing the game or runtime.

## Evidence and checks

On 30 December 2026 preliminary matched camera flights at 2560 × 1440 on an RX 9070 XT with a Ryzen 9 5950X used Series X settings, FSR 4 Native AA and frame generation off. Stock EngineHook ran at 46.3–49.7 FPS in three flights and regular VINT at 35.9–36.1 FPS in two. Sharpening and some effects differed. A separate PS5 Pro FSR 4 Quality comparison with motion blur off averaged 49.70 FPS for the imported executable and 47.80 for stock EngineHook in three accepted flights each. That comparison included a stock hitch. These measurements predate the integrated launcher and panels. The regular VINT Quality comparison, image parity and sustained play remain open.

Run `pwsh -NoProfile -File tools/test-launcher.ps1` for [process and save fixtures](../../launcher/tests/FullRendererChecks.cs) and [layout tests](../../launcher/tests/FullRendererUi.cs). In the native workspace run `cargo test --locked --offline -p enginehook`, `-p enginehook-settings --lib`, `-p enginehook-d3d12 --lib overlay::` and `-p enginehook-adapter --lib title_settings` with the same Cargo options. The fixtures cover stop, resume, invalid game rejection, save import, path isolation and overlay layout. A separate release check reported 190 GiB remaining for a new folder and Ready for the existing converted stores. Two isolated story slots matched byte for byte after a round trip, and a destination backup existed. A physical interruption during conversion and gameplay on separate save copies require separate validation.
