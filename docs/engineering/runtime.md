---
id: "runtime"
title: "From title startup to a presented frame"
kind: "source"
revision: "9a873c73453df9d078851f4ccb3692621911f78b1dcd728311b88efcf178f1cd"
tags: ["architecture","build","windows","rust","d3d12x","loader","hle","shader","recording","audio","opus","xma"]
symbols: ["run","identify","HleResolver","with_state","State::bind","submit_cut","Host::submit","relay_land","XApuEnqueueCommand","Xma::round","pacer"]
---

# From title startup to a presented frame

Start with [the executable path through the CLI](../../apps/vint/src/main.rs#L117). The Rust workspace targets Windows x64. VINT loads the title image, resolves imports and translates the console graphics interface onto host D3D12. Treat title simulation, CPU command recording, submission, GPU execution and presentation as separate work.

## Where to investigate

| Question | First source to read | Next boundary |
|---|---|---|
| Which build and options are running? | [run](../../apps/vint/src/run.rs#L29) prepares the image and looks up its original BLAKE3 via [identify](../../crates/vint-game/src/lib.rs#L38). | Check the printed build label, console and binding counts. [Binding](../../apps/vint/src/run.rs#L150) returns before running title code unless `--execute` is supplied. |
| Who handles graphics calls? | [D3D12.X module](../../crates/vint-hle/src/modules/d3d12x.rs#L20) connects the allocator, device and caches. [GPU entry notes](../../crates/vint-gpu/src/lib.rs#L1) explain why calls reach the layer instead of staying in the title's inline packet writer. | Start in [list state](../../crates/vint-gpu/src/list.rs#L165), then [draw binding](../../crates/vint-gpu/src/draw.rs#L4647) and [draw](../../crates/vint-gpu/src/draw.rs#L9257). Record counts per title frame as well as time per call. |
| Why does a draw wait or disappear? | [Shader translation cache](../../crates/vint-gpu/src/shader_cache.rs#L44) and [pipeline readiness](../../crates/vint-gpu/src/pipeline/make.rs#L684) are distinct. | Check the [pipeline wait policy](../../crates/vint-gpu/src/pipeline/make.rs#L800), cache deltas and missing draws. A cache hit alone cannot establish host pipeline readiness. |
| When is work handed off? | [Queue execute](../../crates/vint-gpu/src/queue.rs#L682) calls [submit_cut](../../crates/vint-gpu/src/queue.rs#L255). An immediately runnable prefix can detach into [execute_late](../../crates/vint-gpu/src/host.rs#L11978). | Follow [held lists](../../crates/vint-gpu/src/queue.rs#L361), [submission](../../crates/vint-gpu/src/host.rs#L12207) and [completion](../../crates/vint-gpu/src/host.rs#L11149). See [queue ordering](queues.md). |
| Is pacing intentional? | [Frame interval](../../crates/vint-gpu/src/frame.rs#L87), [event wait](../../crates/vint-gpu/src/frame.rs#L339), [queue present](../../crates/vint-gpu/src/queue.rs#L1014), [host present](../../crates/vint-gpu/src/host.rs#L17367). | Inspect effective cap, even pacing, generated frames, wait time, swap-chain call and intervals between title presents. These measure different events. |
| Does streaming starve a frame? | [Storage workers](../../crates/vint-hle/src/modules/dstorage.rs#L650), [unpacking](../../crates/vint-hle/src/modules/dstorage.rs#L1658), [mip handles](../../crates/vint-gpu/src/mips.rs#L1) and [graphics uploads](../../crates/vint-gpu/src/host.rs#L9105). | Follow an asset from request to first consumer. See [streaming](streaming.md) and [buffer ownership](memory.md). |

## Startup, profile changes and shutdown

- [Shader setup](../../apps/vint/src/main.rs#L261) checks the shader cache directory and opens replacements. Surface startup errors before entering the title. Keep the output root outside the checkout and check resolved descendants, including any junctions.
- [Profile loading](../../crates/vint-hle/src/settings.rs#L651) loads controller preferences from `pad.ini` alongside settings and HUD preferences. Changing profiles resets stale menu state. Missing preferences use the new profile's defaults. [Language selection](../../crates/vint-hle/src/settings.rs#L359) treats `VINT_LANGUAGE=auto` and `system` as explicit requests for the OS choice, even if the profile stores another language.
- [Save recovery](../../crates/vint-hle/src/modules/xgamesave.rs#L355) verifies the newer manifest and its files before retiring a previous version. Migration must succeed before a later update can shadow legacy data. Exercise interruption and recovery on independent copies only.
- [Queue cancellation](../../crates/vint-hle/src/modules/xasync.rs#L115) removes tasks for their owner. A previously cancelled callback cannot run another operation that reused its block. On shutdown, unregistering a callback can suppress a later callback. Closing a child window should leave the title running.
- `vint zip-logs` redacts Windows profile paths. Review the contents before sharing any archive.

### Single-object wait polling

With `VINT_WAIT_SPIN_US` positive, the [wait hooks](../../crates/vint-hle/src/modules/waits.rs) poll non-alertable single-object waits for up to the configured number of microseconds (maximum 200). Zero leaves those imports with the host. The optional `VINT_WAIT_SPIN_STARTUP_ONLY=1` keeps the hooks installed but stops polling from the first [present with at least 500 draws](../../crates/vint-gpu/src/capture.rs#L232) onward. The first such present is recorded even with capture off. Waits already in progress keep their previous window. Alertable and zero-timeout waits retain the original host call. This is an experimental response to the [indoor timing and startup comparison](indoor.md).

## Audio under CPU load

The title mixes audio and sends it to Windows through WASAPI. VINT supplies decoded samples. Leave endpoint selection, speaker layout and the mix format with the title and Windows.

- [XApu](../../crates/vint-hle/src/modules/apu.rs#L299) processes commands in order. A connection reuses one stereo Opus buffer. [Dequeuing](../../crates/vint-hle/src/modules/apu.rs#L798) takes only the results lock, so an earlier packet remains available during the next decode. Queue limits, output layout and pitch state still apply per stream.
- The [XMA worker](../../crates/vint-hle/src/modules/audio.rs#L690) publishes one 256-byte block per ready voice per round. At 48 kHz that covers 1.33 ms in stereo or 2.67 ms in mono. Enables and reads wake the worker directly. A voice that missed its turn joins the next round, even if another ring never fills. The worker periodically checks enabled contexts for shared memory changes and parks when none are enabled. It reuses [compressed frame storage](../../crates/vint-formats/src/xma.rs#L124) across voices and keeps decoded samples per voice.
- [Pacer detection](../../crates/vint-hle/src/modules/waits.rs#L231) counts 1 and 2 ms sleeps. Zero-duration yields from [render polling](../../crates/vint-gpu/src/framewaits.rs#L16) do not qualify. Up to three inferred clocks can join the Windows Pro Audio class. A failed registration or a thread exit releases its slot. The mixer and decoder have their own registrations. `VINT_SOUND_THREADS=0` disables automatic registration and leaves the XMA worker above normal. An explicit `VINT_XMA_PRIORITY` from −2 to 2 overrides automatic scheduling for that worker alone.

Use a diagnostics build with `VINT_LOG=info,vint_hle::modules::audio=debug,vint_hle::modules::apu=debug`. In each report, compare XApu processing time and producer and consumer lock waits with XMA read counts, empty rings and the longest decoder round. `max_refill_us` measures the longest completed interval from a read emptying a live ring to publication of the next block. A refill can cross a report boundary. A voice disabled before refilling contributes no completed interval. These counters locate possible starvation. Confirm audible dropouts separately on the same endpoint and route under load.

Run the [worker and ring tests](../../crates/vint-hle/src/modules/audio/tests.rs) alongside the codec, converter and wait tests with `cargo test --locked --profile iterate -p vint-formats -p vint-hle --lib -- modules::audio:: modules::apu:: modules::waits:: xma::`.

### Audio clock experiment and moving gameplay on 27 December 2026

Set [`VINT_AUDIO_TIMER=1`](../../crates/vint-hle/src/modules/audio.rs#L1022) to use a [thread-local high-resolution timer](../../crates/vint-gpu/src/frame.rs#L460) for 1–5 ms sleeps on recognized audio threads. The worker waits for the full requested interval without spinning. A failed timer falls back to Windows Sleep. The default is off. Zero-time yields, longer sleeps, other threads and `VINT_SOUND_THREADS=0` keep the normal sleep path. A diagnostics build logs `audio clock waits` with the number of successful timer waits, late wakeups (at least 1 ms past the request) and total and maximum excess time in microseconds.

An iterate build with `diagnostics,bench` (SHA-256 `b64a63d16f510f002bd77841840bfd74c48a029f4c9d5fa665bdb1862b517f86`) ran the 4K Native AA Pro preset with frame generation off. The regular [indoor screen](walking.md) timed out at an unsupported start. Two fresh runs from the alternate indoor spawn used the same build, seed, warm cache and controller commands. After pressing X, the controller alternated camera turns and movement for about 28 seconds. The tracked paths differed. Neither generated the normal circuit marker, so the screen scorer rejected both. All three attempts verified the original saves and seed after shutdown.

| Moving gameplay measurement | Windows Sleep | High-resolution timer |
|---|---:|---:|
| Movement duration and distance | 27.91 s, 14.39 m | 27.12 s, 13.60 m |
| Median and p95 frame interval | 67.52 and 91.76 ms | 55.16 and 70.06 ms |
| Late audio waits | 1,075 of 11,591 (9.27%) | 17 of 9,747 (0.17%) |
| Mean excess wait | 0.503 ms | 0.450 ms |
| Longest completed XMA refill | 0.471 ms | 0.515 ms |
| Near-silent runs, longest duration | 3, 9.75 ms | 1, 9.81 ms |

Only complete diagnostic reporting intervals inside the movement window contributed wait and refill counts. A separate Windows process loopback meter checked VINT output throughout movement. It counted runs of at least 96 frames at 48 kHz with both signed 16-bit channel magnitudes at most 2. Neither capture signalled a discontinuity. The meter retained statistics only. Naturally quiet passages can count, and the measurement excludes downstream device glitches. The GPU diagnostics logged 94 and 60 descriptor lifetime errors across the respective launches.

The timer reduced late wakeups in this pair. The different frame loads and small gap counts leave the audible effect uncertain.

### Reversed audio trials on 27 December 2026

Four fresh processes used the same frozen iterate build above, 4K Native AA Pro, warm cache, pipeline history and independent copies of the same seed. The [runner](../../tools/house_run.py#L374) verified the source saves and seed after each launch. Only `VINT_AUDIO_TIMER` differed between arms after normalizing run paths. A private [pad](../../tools/house_walk.py#L194) exercise replaced the standard circuit because the starting positions varied. These were unscored audio trials.

After X and a 3.5 s pause, each run repeated four 24 s blocks. Each block used eight 3 s steps in order, with the stick centered for the rest of each step. Pan left, walk forward, walk back, pan right, step right, step left, walk diagonally forward-right and reverse. Pans lasted 1.15 s and walks lasted 2.25 s. The pad files matched byte for byte. Actual paths varied.

| Launch order | Path | Median and p95 frame interval | Draws per frame | Late waits | Mean excess | Near-silent runs |
|---|---:|---:|---:|---:|---:|---:|
| Off 1 | 54.31 m | 53.32 and 69.95 ms | 5,667 | 10.45% | 0.527 ms | 0 |
| On 1 | 42.44 m | 57.86 and 76.45 ms | 6,126 | 0.49% | 0.451 ms | 8 |
| On 2 | 53.98 m | 55.86 and 70.70 ms | 6,154 | 0.19% | 0.454 ms | 1 |
| Off 2 | 45.77 m | 58.71 and 78.18 ms | 5,712 | 9.80% | 0.518 ms | 21 |

The same loopback test covered 96 s per run except Off 2, where 95.93 s arrived. No packet flagged a discontinuity. The shortfall occurred during seconds 81–82, after the last observed gap at 80.37 s. Exclude that second on both sides when matching. The GPU logged 93, 60, 69 and 71 descriptor lifetime errors respectively, plus one GPU memory overlap error in On 1. No causal link to audio was established.

Pair the same elapsed seconds with median frame intervals at least 33.33 ms and within 10 ms of each other, and tracked distances within 0.45 m. In off/on order the first pair had **0 vs 3** gaps over 59 matched seconds and the reverse pair had **10 vs 0** over 58. A separate check pairing the more similar trajectories (Off 1 with On 2, Off 2 with On 1) also changed direction, with 0 vs 1 over 89 s and 8 vs 6 over 68 s.

Keep the timer opt-in. Late waits fell from 8,142 of 80,348 to 283 of 83,092, but fewer output gaps did not repeat across pairs. The quiet runs were about 10 ms long. A useful next test is to align output-buffer underruns with these events and listen on the same device during repeated passes through the busier section.

### Stationary audio diagnostic on 27 December 2026

The 1440p Quality [indoor runner](walking.md) with audio debug logging used an iterate build with `diagnostics,bench` (SHA-256 `f8b0045e10813593e0dccb657c215d793e650432d88c8f49debabc3687d602a3`). The title spawned outside both accepted starting areas. The runner verified the source saves and seed after shutdown. There was no scored circuit. During 70.9 seconds of stationary tracking, 1,458 frame intervals had a median of 46.34 ms and a p95 of 64.82 ms. The GPU diagnostics also reported 57 descriptor lifetime errors.

Across the launch, periodic reports covered 469,975 XApu process commands. The longest took 0.541 ms and the longest result dequeue lock wait was 0.022 ms. There were 34,745 reads that emptied live XMA rings and 34,641 completed refills. The longest completed refill took 0.748 ms. The longest worker rest was 14.25 ms, including time when no refill was requested. No rejected XApu commands or failed XMA frames were logged. These are single-run observations. A matched listening test during movement and frame stalls is still needed to establish any change in audible dropouts.

## Build and compare like with like

The VINT fork builds the [application package](../../apps/vint/Cargo.toml#L2) as `bin/vint.exe`. The [desktop launcher](launcher.md) sits at the root of an extracted archive. [Vint Launcher.cmd](../../release/Vint Launcher.cmd) starts only the desktop executable. Use `vint.ini`, `.vint-root`, `vint-*` crates and `VINT_*` switches. The direct command and desktop launcher use these names. The [launcher allowlist](../../release/launch-variables.txt) excludes private harness switches. `VINT_QUAD_PREWARM` names a selection file, while `VINT_QUAD_PREWARM_ALL=1` builds every mask variant. The default shared cache is `%LOCALAPPDATA%\vint\cache`. Explicitly select the existing cache folder to reuse another location. The game save layout is unchanged.

The translator's own [sources](../../crates/vint-shader/src/lib.rs#L51) all count towards the key, with the [cache settings](../../crates/vint-gpu/src/shader_cache/identity.rs) and each current switch value. Keys are plain file contents since 28 December 2026. The earlier exceptions for renamed sources are gone. Stable serialized field names, the DXIL compiler ID and the DirectStorage format signature are data identifiers. No old environment variables are read. A test pins the digest: update it only for a reviewed change that should retranslate. Original binary names and digests in measurement tables identify the builds that actually ran.

Use [build-launcher.ps1](../../tools/build-launcher.ps1) and a standard release CLI build for the [offline ZIP packager](../../tools/package_vint.py). Its `--runtime` input is a trusted runtime bin directory with the reviewed DLLs. It takes the launcher, runner and shader replacements from the current build, pins the [AMD bundle](ray-regeneration.md) and includes the [font notices](osd-typography.md). It excludes cache, data, launch preferences and logs. Verify the exported `SHA256SUMS.txt` after extraction.

[Toolchain](../../rust-toolchain.toml) pins Rust 1.100.0 and `x86_64-pc-windows-msvc`. Verify the compiler actually selected by PATH. [Cargo profiles](../../Cargo.toml#L77) set code generation. [Application features](../../apps/vint/Cargo.toml#L29) select instrumentation separately. Commands below run from the checkout root in PowerShell. Use the [release checks](releases.md) when producing a public build.

```powershell
git rev-parse HEAD
rustc -Vv
cargo metadata --locked --offline --no-deps --format-version 1
cargo build --locked --release -p vint
./tools/build-launcher.ps1
python tools/package_vint.py --runtime $TrustedBin --output $LocalStage --version 2026.12.14.1
cargo build --locked --release -p vint --features bench --target-dir target/bench
cargo build --locked --profile diag -p vint --features diagnostics,bench
cargo build --locked --profile tracy -p vint --features tracy,bench
```

The [GPU build](../../crates/vint-gpu/build.rs) also uses DXC to embed the [presentation shaders](hdr.md) into Windows builds, including library tests.

For implementation work, `cargo build --locked --profile iterate -p vint --features bench` builds [the incremental profile](../../Cargo.toml#L87) at `target/iterate/vint.exe`. It keeps release assertions and overflow settings, uses optimization level 2 and 16 code generation units, and turns off link-time optimization. Use it to reproduce an issue and check integration. Rebuild both arms in release before scoring. For a matched compiler experiment use [profile-guided builds](walking.md). On the 32-thread indoor host, one initial bench build took about 93 s. A second build after changes in the loader and GPU crate took 12.96 s and rebuilt five workspace crates. Other builds were active during these observations. Treat them as iteration examples.

Keep each binary and its matching symbols. The bench executable above is `target/bench/release/vint.exe`. [build.rs](../../apps/vint/build.rs#L230) still writes replacements to the repository's `target/shader-replace`. Check [DXC selection](../../crates/vint-gpu/dxc.rs#L4), replacement hashes, runtime DLLs and the working directory when staging a comparison. A Cargo binary alone does not reproduce a launcher profile.

[Config](../../crates/vint-core/src/config.rs#L22) separates `VINT_GAME_DIR`, `VINT_CACHE_DIR` and `VINT_DATA_DIR`. Use dedicated test data and cache folders. Preserve real saves. [run.rs](../../apps/vint/src/run.rs#L41) selects shader and storage cache subfolders. [d3d12x.rs](../../crates/vint-hle/src/modules/d3d12x.rs#L53) also selects the pipeline cache. Freeze all three for warm repeats and label first-use runs separately. The launcher constructs options in [LaunchPlan](../../launcher/LaunchPlan.cs), applies [Extra settings](../../launcher/LaunchPlan.cs) and can still add benchmark settings later. Record resolved settings and startup messages.

For a change, first run the relevant tests, for example `cargo test --locked -p vint-gpu copy_runs_into`, `cargo test --locked -p vint-gpu kept_limit_tests` or `cargo test --locked -p vint-gpu only_one_racing_request`. Then run the [capture protocol](capture.md). These are suggested engineering commands, not recorded build results.

### Local CPU target

The [build helper](../../tools/build_vint.py#L71) accepts `--native` for a local build. Use separate build caches and output directories for the portable and native runs. For an unguided comparison, give both builds `--bench --no-pgo` and add `--native` only to the second. With PGO, use matching training executables for each target. Keep the native executable private to its CPU. The setting applies to compiled Rust code, leaving the title executable and GPU shader code alone.

Check `rustc --print target-cpus` for the native CPU name. Compare `rustc --print cfg` against `rustc --print cfg -C target-cpu=native`. The portable build already detects AVX2 for [changed byte runs](../../crates/vint-gpu/src/shadow.rs#L1526). The [BCPack decoder](../../crates/vint-formats/src/bcpack/avx2.rs#L12) also requires `VINT_BCPACK_AVX2=1` and respects the scalar override. Leave both decoder switches unchanged when testing the compiler target. Compare frame intervals and work with the [indoor route](walking.md).

## Windows release checks

Run `cargo test --workspace --lib --bins --locked` before publishing. The [loader tests](../../crates/vint-loader/src/callhook.rs) exercise callbacks, return slots and register preservation. The [shared callback](../../crates/vint-loader/src/callhook.rs#L71) saves the original stack pointer, aligns its call per the [Windows x64 ABI](https://learn.microsoft.com/en-us/cpp/build/stack-usage?view=msvc-170) and restores that exact pointer. A callback inside a frame can start eight bytes away from the alignment seen on function entry. A fixed adjustment caused an aligned load to fault in the producer logger on the profile-use build. The synthetic two-entry regression test reproduced that mismatch without a title. The loader owns the saved register layout used by mouse input, controller icons, screen effects and CPU worker wakeups. [Keyboard prompts](../../crates/vint-game/src/prompts/font.rs) fall back to built-in Enter and Backspace outlines when the corresponding Windows glyphs are missing.

## Separate EngineHook build

The optional [EngineHook 3.2.0 source](../../native/UPSTREAM.md) is a [separate Cargo workspace](../../native/Cargo.toml). The root workspace excludes it. Building `vint` does not build or launch the second executable. The launcher selects Direct on new installations that include the native executable. The standard-only package starts with the standard renderer. A saved choice takes precedence. [Full renderer setup](full-renderer.md) uses the optional executable in `bin/native/`. The native lockfile includes path dependencies on [VINT's OSD painter](../../crates/vint-osd/src/lib.rs) and [shared pacing clocks](../../crates/vint-pacing/src/lib.rs). The settings crate reads the [PS5 Pro table](../../crates/vint-game/src/ps5_pro.rs) by source path. DXC also needs the VINT replacement and RenoDX shader directories. Keep both workspaces in the same checkout.

On Windows x64 install the Rust version in [the native toolchain file](../../native/rust-toolchain.toml), MSVC and the Windows SDK. Use a populated offline Cargo cache and place the verified SDK files listed in [the vendor manifest](../../native/crates/enginehook-d3d12/build_vendor.rs) under `native/vendor/`. Keep this folder local. From the VINT root run `python -B tools/build_native.py` with Python 3.11 or newer.

The [helper](../../tools/build_native.py) selects the pinned compiler, clears both Rust flag overrides so Cargo reads [the native CPU flags](../../native/.cargo/config.toml), and builds the locked standard release offline. It refuses missing or mismatched SDK files before any download. The default output is `native/target/release/vint-native.exe` with its own runtime DLLs and notices. The helper isolates the DLLs from shared Cargo target and build directories. To use another location, set `VINT_NATIVE_TARGET_DIR` to a dedicated folder. Keep the complete runtime together and separate from the VINT binary directory.

Run the three [upstream checks](../../native/tools/README.md) inside `native/`. Use `cargo test --locked --offline` there for the application and `cargo test --locked --offline -p enginehook-host` for [output isolation](../../native/crates/enginehook-host/src/policy.rs). Set `CARGO_NET_OFFLINE=true` when invoking Cargo directly to prevent SDK downloads too. Use a dedicated `ENGINEHOOK_HOME` for test data and an existing prepared `ENGINEHOOK_CACHE_DIR` outside both source trees. Do not point the native executable at VINT's saves. The benchmark uses a separate new game. For comparison keep the game, driver, settings, cache state and camera route fixed, with profiling and pictures disabled during scored flights.

### Package the full renderer separately

Build both packages from the same source revision. The standard [release builder](../../tools/release.py) can use an existing hash-checked runtime with `build --runtime <folder>`. Without this option it fetches the pinned files. Set `$Version` to the same `YYYY.MM.DD.N` release number in both calls. Use a trusted standard runtime in `$TrustedBin`, a new output directory outside the checkout in `$LocalStage` and a dedicated native Cargo target in `$NativeTarget`. Build the standard runner and launcher first. The [native build helper](../../tools/build_native.py) accepts `--for-package` to preserve the configured CPU target, remap local paths and omit debug information.

```powershell
$env:VINT_NATIVE_TARGET_DIR = $NativeTarget
python -B tools/build_native.py --for-package
$NativeBin = Join-Path $NativeTarget release
python -B tools/package_vint.py --runtime $TrustedBin --output $LocalStage --version $Version --release-assets
python -B tools/package_vint.py --native-runtime $NativeBin --output $LocalStage --version $Version
python -B tools/package_vint.py --native-runtime $NativeBin --output $LocalStage --version $Version --verify-native
```

The [packager](../../tools/package_vint.py) verifies the native SDK hashes, EngineHook notices and local build paths. It includes the signed FidelityFX providers, DirectStorage, Agility Core, provenance, RenoDX and font notices. It omits the D3D12 debug layer, DXC, AGS and user files. `--verify-native` compares the native ZIP entries with the selected build and checks the adjacent `.zip.sha256` file. The [packaging tests](../../tools/test_package_vint.py) compare SDK pins with the native build manifest and check tampered archives.

Use the [combined full ZIP](releases.md) for one extraction. For a split install extract `vint-v<version>.zip` first and the matching `vint-v<version>-native.zip` into the same root beside `vint-launcher.exe`. All native entries, including `version.txt` and `SHA256SUMS.txt`, live under `bin/native/`. The [package updater](../../launcher/RunnerUpdate.cs) keeps an installed native runtime in sync. The [release workflow](../../.github/workflows/windows.yml) includes the native ZIP and the combined package. Supply complete matching source with any binary release and retain [EngineHook's notices](../../native/UPSTREAM.md). The native build includes GPL version 3-only files.

### Review experimental menu compatibility

For the full renderer, enable **Mods → VISE loader**. **Insert** opens VISE 1.2.2 and **F7** opens the optional Kerosene 0.15.0-alpha menu. The [launcher](../../launcher/ViseNative.cs) prepares the selected bundled menus with separate settings. The [native host](../../native/apps/enginehook/src/vise.rs) checks the pinned files, title and site tables for supervised play. For trusted ASI plugins and Luau scripts, opt into [custom VISE selections](full-renderer.md#vise-and-kerosene).

With either menu active the [adapter](../../native/crates/enginehook-adapter/src/boot.rs) skips the extra Graphics tab. VISE checks the original bytes for `settings.row_visibility` where the tab would install `row_state`. Use **F10** for graphics settings.

Run the [offline audit](../../tools/check_native_mod_sites.py) from the repository root. The first command checks the bundled profiles and native tables. For the second, provide local copies of both tagged source ZIPs. It compares static hook and validation ranges, including the known graphics tab conflict. The audit leaves 85 runtime profile locators unresolved. Computed addresses, hook timing and behavior in play still need separate checks.

```powershell
python -B tools/check_native_mod_sites.py
python -B tools/check_native_mod_sites.py --vise-source $ViseSourceZip --kerosene-source $KeroseneSourceZip
```
