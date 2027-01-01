---
id: "full-renderer"
title: "Renderer in the VINT launcher"
kind: "source"
revision: "934ba8cb5bc31e7a2d4b9983052a6f68a5b951d8df0df28e16ddd34d4aec4e69"
tags: ["EngineHook","Direct","BCPack","DirectStorage","Windows","WPF","Full renderer","PS5 Pro","AVX2","preparation","saves","F9","F10","FSR 4","temporal masks","sharpening","frame generation","HDR10","tone mapping","pacing","Ray Regeneration","Beer","VISE","Kerosene","texture filtering","texture sharpness","weather","rain","overlay blur"]
symbols: ["FullRenderer","FullRendererStatus","FullRendererFolder","FullRendererPage","RunFullRenderer","PrepareSharedSaves","RecoverLegacySaves","inspect_preparation","ENGINEHOOK_HOME","ENGINEHOOK_CONFIG","fsr_masks","fsr_sharpness","frame_inputs_supported","Snapshots","texture_filter","texture_bias","dynamic_weather","weather_variance","fix_dry_rain","weather_sites","overlay_blur"]
---

# Renderer in the VINT launcher

VINT plays through the [EngineHook 3.2.0 runtime](../../native/UPSTREAM.md) in **Direct** mode by default. [Local preferences](../../launcher/Preferences.cs) keep the storage mode and cache path across upgrades, resets, profile loads and portable imports. An existing choice from before the mode selector keeps Full. Internal names such as `FullRenderer` remain for compatibility.

## Local build and layout

Use the [full ZIP](releases.md) for installation. For a development build, build the [launcher](runtime.md#build-the-launcher-and-shared-crates) and the [renderer](runtime.md#build-the-renderer), keep the package layout outside the source tree and place the following files from the native release directory under `bin/native/`.

- `vint-native.exe`, `dstorage.dll` and `dstoragecore.dll`
- `amd_fidelityfx_loader_dx12.dll` and `amd_fidelityfx_upscaler_dx12.dll`
- `amd_fidelityfx_framegeneration_dx12.dll` and `amd_fidelityfx_denoiser_dx12.dll`
- The complete native `D3D12/` and `licenses/` folders, including the FidelityFX licence and third-party notices, plus [the RenoDX licence](../../shaders/renodx/LICENSE.txt) in `licenses/RenoDX.txt`

The [package updater](releases.md#package-updates) also updates an installed native runtime. The [native build](../../tools/build_native.py) requires a separate Cargo target and a populated offline vendor directory. The [SDK manifest](../../native/crates/enginehook-d3d12/build_vendor.rs) pins Agility SDK 1.621.0, DirectStorage 1.4.0, DXC 1.10.2611.19 and FidelityFX SDK 2.4.0. The build stages all four signed FidelityFX DLLs from the same SDK with `license.md` and `3rdpartynotice.md`. DXC compiles [the embedded shaders](../../native/crates/enginehook-d3d12/build.rs) at build time. Native cache tests also need the DirectStorage headers. The standard build omits the optional AGS dependency. Keep SDK files out of Git. See the [source and distribution notices](../../native/UPSTREAM.md) before packaging.

## Archive decoder and flight measurements

The [Direct readiness check](../../native/crates/enginehook-adapter/src/dstorage/piece_store/direct.rs) verifies the cache identity, stamp and archive count and [decodes the packed BVH records](../../native/crates/enginehook-adapter/src/dstorage/piece_store/facts.rs) without writing. Play rechecks the stamp and count under the store lock before loading each archive entry once. A damaged table requires preparation even if the entry checksum matches.

A [decode job](../../native/crates/enginehook-adapter/src/dstorage/title/decode_pool.rs) publishes its result before signaling the queue. The [queue](../../native/crates/enginehook-adapter/src/dstorage/title/wave.rs) may see completion on another wake and exit. Each job retains its own reference to the event through the signal. Read retirement and status markers stay in command order.

The [City benchmark](../../native/apps/enginehook/src/benchmark/folder.rs) checks the run folder against the game, cache, executable directory and config before cleanup. It keeps the benchmark, run, logs and results folders open to prevent replacement and refuses links there. The [Windows directory check](../../native/crates/enginehook-host/src/data_folder.rs) uses the [CreateFileW reparse point flag](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew) on each component. The handles allow write sharing so the [state writer](../../native/crates/enginehook-contract/src/durable.rs) can rename files inside the folders. Early folder refusals leave the previous run intact. [Reports](../../native/apps/enginehook/src/benchmark/mod.rs) require a new filename, so an existing file or link cannot redirect a write.

The [BCPack scheduler](../../native/crates/enginehook-formats/src/bcpack/avx2.rs) advances independent lanes with AVX2 and POPCNT. The original [scalar loop](../../native/crates/enginehook-formats/src/bcpack/lanes.rs) finishes short tails and remains selectable for comparisons with `ENGINEHOOK_BCPACK_SCALAR=1` at process start. An offline four-worker comparison against the reviewed revision decoded all 108,605 BCPack chunks from 57 stores twice and compared 16,795,893,760 bytes with zero differences. Accumulated worker time fell from 377.471 s to 81.144 s while other builds ran. That 4.65× ratio covers only the paired BCPack calls. The sample had no BC2 chunks. Format tests cover BC2 separately.

The native [benchmark command](../../native/apps/enginehook/src/benchmark/mod.rs) accepts an optional `ENGINEHOOK_BENCHMARK_LABEL` of up to 48 printable ASCII characters. The [HUD](../../native/crates/enginehook-adapter/src/title_settings/overlay.rs) keeps the label visible alongside F9 and stacks transient notices below it. Play ignores the variable. Keep the same overlay level, output size, profile and upscaler across all timed flights.

For storage measurements only, build the native binary with `--features telemetry`. The [reload trace](../../native/crates/enginehook-telemetry/src/reload.rs) in the benchmark run's logs records original source demand (event 15) before substitution, including requests satisfied by retained VRAM. Count those hits separately. Event 16 brackets warm-up and measured flight. Reject a trace with lost records or missing boundaries. CPU completion records include queue and decode ticks. GPU completion measures time until proof, which includes transfers and scheduling. Use ordinary release builds for speed comparisons. Treat traces as private data.

Events 17 and 18 associate observed status polls with submitted reads. Event 19 samples queued jobs, busy workers and stable sleep marks at a main-thread join. Event 20 measures the enclosing read call, including time outside the lock. A pending poll does not establish that the caller held the lock. The [join-wake trial](../../native/crates/enginehook-hle/src/joinwake.rs) and [early command list submission](../../native/crates/enginehook-adapter/src/early_submit/mod.rs) are off by default.

### Archive and CPU checks on 31 December 2026

A private Full route trace at 2560 × 1440 with PS5 Pro, FSR Quality and generation off recorded 264.96 MB/s of eligible raw demand on average. One-second p95 and peak were 362.38 and 467.84 MB/s. The estimated rolling one-second peak was 0.63 logical processors during scoring and 1.57 during startup. These estimates exclude I/O and detiling. A later diagnostic observed queued work alongside a marked sleeping worker at 4,127 of 22,056 main-thread joins. The 0.179 ms/frame sampling overhead and the absence of an intervention prevent a speed claim.

Four placement flights on the Ryzen 9 5950X ran Default, Free, Free, Default at 45.2, 41.3, 41.9 and 45.7 FPS. Their respective 1% lows were 30.5, 28.1, 28.9 and 30.7 FPS. The [existing affinity policy](../../native/crates/enginehook-hle/src/modules/kernel/affinity.rs) stays in place. Keep retention at 1 GiB for comparisons. 54.07% of eligible measured texture and geometry bytes had been requested within 60 seconds, including the previous pass over the same route. A 2 GiB simulation with a byte-based LRU policy predicted 14.76% eligible hits excluding already held requests. Treat this as replay evidence. Actual allocations, headroom and eviction order differ.

The [archive comparison](../../native/crates/enginehook-adapter/src/dstorage/piece_store/tests_direct_oracle.rs) matched 10,000 distinct CPU ranges and 10,000 geometry ranges against Full. The [texture comparison](../../native/crates/enginehook-adapter/src/dstorage/textures/tests_direct_oracle.rs) matched 10,014 units including every observed codec, all cube faces and grouped mip tails. Run these ignored tests serially with the original title and the idle, read-only Full store. Supply a separate empty output directory for the [facts comparison](../../native/crates/enginehook-adapter/src/dstorage/piece_store/tests_direct.rs). The results concern upload bytes. The tests do not exercise in-game scheduling.

### Direct setup and city flights on 31 December 2026

The empty setup folder reached Ready in 347.2 s. The facts pass took 72.1 s, shader translation 219.4 s and pipeline creation 48.4 s. Other build work ran concurrently. All 25,904 distinct shaders translated. A private starter list of 52,148 recipes and 67,932 derived variants led to 92,439 creations and 27,641 existing pipelines, with zero unmade or skipped. A fresh installation without that list may see different counts and timings. A separate preparation stopped inside each of the three stages. Each stop left a non-ready status. Resuming completed the walk and a new status check returned Ready. The optional file check read 3,290,535 ranges from 79 archives in 708 s without creating any files.

The whole Direct cache used 899,711,547 bytes (0.84 GiB) at Ready and 1,026,012,295 bytes (0.96 GiB) after two flights, including cached executable images. The installed conversion used 167.57 GiB. The difference after play was about 166.61 GiB. System-wide graphics driver caches already existed and occupied another 16.28 GiB after play. They are shared with other applications. Changing mode leaves the old stores intact.

Route 1 ran two release builds on a Ryzen 9 5950X and RX 9070 XT. Each run used a 60 s warm-up and a measured 60 s, PS5 Pro with motion blur off, 100% texture detail, FSR 4 Quality at 1712 × 960 → 2560 × 1440, expanded F9 and a numbered notice. Frame generation, mods, V-sync and frame limiting were off. All four runs passed the settings and measurement checks.

| Run | FPS | 1% low | 0.1% low | p99 ms | Worst ms | CPU cores used | GPU 3D |
|---|---:|---:|---:|---:|---:|---:|---:|
| Full 1 | 49.7 | 37.2 | 31.2 | 25.19 | 33.9 | 12.79 | 70.64% |
| Direct 2 | 47.9 | 35.4 | 31.6 | 26.88 | 32.1 | 13.36 | 67.71% |
| Direct 3 | 46.5 | 33.4 | 29.6 | 28.33 | 34.3 | 13.31 | 66.11% |
| Full 4 | 49.4 | 38.4 | 35.3 | 24.88 | 28.5 | 12.66 | 70.00% |

Direct averaged 47.20 FPS versus 49.55 (−4.74%). The 1% low fell from 37.8 to 34.4 (−8.99%). Mean frame time increased by 1.01 ms and p99 by 2.57 ms. This missed the 2% average and 5% low goals. The storage saving was accepted as the reason to use Direct by default. The original Full build and the candidate had different pipeline histories. Neither reported measured driver compiles, file-wait updates, GPU-limit frames or VRAM budget overruns. Short waits can escape those counters. The route gives no count of long frames. The extra 0.61 logical processors of sampled CPU use warrants investigation. A causal estimate needs matched builds and cache state.

Five warm-up views per run showed no obvious missing textures or geometry. Traffic, exposure and focus varied. This check cannot establish texture arrival times in motion. The benchmark uses isolated data and no save. Copied-save loading, driving, smaller processors, sustained play and the feature combinations remain unverified.

## Compatibility and preparation

[Play and precompile](../../launcher/Actions.cs) start only the checked renderer. [The launcher](../../launcher/FullRenderer.cs) checks for running instances, AVX2, an AMD adapter and the installed native binary. It strips inherited VINT and EngineHook environment overrides. It writes its own `enginehook.toml`, INI and settings snapshot in `native-data/`. The child receives that folder as `ENGINEHOOK_HOME` and the TOML path as `ENGINEHOOK_CONFIG`. The game and conversion locations are separate. Keep the original game installed.

**System → Setup → Check** runs the native [supervisor](../../native/apps/enginehook/src/supervision.rs) with `status <exe> --progress-json`. It verifies the executable identity, game package and archive checks before launching work. The [adapter check](../../native/crates/enginehook-adapter/src/device/mod.rs) tests AMD and GPU upload heap support, including the Resizable BAR requirement. The launcher checks AVX2 before starting the native runner. Status checks GPU upload heaps before building the stores. On failure, the [setup page](../../launcher/FullRendererPage.cs) explains Above 4G Decoding, Resizable BAR, the driver and Developer Mode on older Windows builds. It links to the [release list](https://github.com/vint-vi/vint/releases). The launcher warns below 32 GB of RAM. An unknown image stops setup. Existing converted data stays in place.

The [automatic check](../../launcher/RendererProbe.cs) runs separately from foreground setup. It uses a read-only [status command](../../native/apps/enginehook/src/supervision/status.rs). If the merged settings differ from the file on disk, status accepts `--storage-mode` and `--effects` for this invocation alone. The four effect bits represent depth of field, vignette, dark edges and heat haze in that order. A value of 1 keeps the effect. No other operation accepts these preview overrides. The [launcher](launcher.md#setup-and-play) can remember readiness while a check runs. Play always checks the actual files.

Select an ordinary local folder outside the game, VINT data, binaries and other caches. The default is `native-cache/`. Allow 190 GiB for a new **Full** conversion, 150 GiB for **Selective** or 6 GiB for **Direct**. Direct is the default for new setups. Direct always reserves the full estimate until ready. [Status](../../native/apps/enginehook/src/supervision/status.rs) estimates remaining conversion space from the current generation of both payloads. Old versions and unrelated files cannot reduce the estimate. Space used on the page counts recognized files in all converted generations. Shader and pipeline work can remain after both payloads are complete.

### Direct storage mode

**Direct** reads the original game archives during play and may use more CPU. The [settings reader](../../native/crates/enginehook-settings/src/file.rs) accepts `storage_mode = full|selective|direct` and still reads `compact_cache` when the new key is absent. The [launcher](../../launcher/FullRendererSettings.cs) replaces both old and current storage lines with one explicit choice, including after an F10 save.

[Preparation](../../native/apps/enginehook/src/prewarm.rs) checks the title, builds the [archive catalog and acceleration structure facts](../../native/crates/enginehook-adapter/src/dstorage/piece_store/direct.rs) under `enginehook/direct`, translates shaders and walks compatible pipeline recipes. There is no texture conversion step. A change to the title, an archive identity, the facts version or a facts checksum requires preparation again. Play holds the source files open against changes. The optional [Check game files](../../native/crates/enginehook-adapter/src/dstorage/piece_store/verify.rs) command walks streamed ranges, checks compressed data and checks readability and sizes for raw ranges. It writes no converted data. It does not authenticate unrelated or encrypted content.

The [decode pool](../../native/crates/enginehook-d3d12/src/workers_direct.rs) reserves a slot for pending CPU reads. It prefers spare physical cores, caps texture concurrency at one, two or four according to the available cores and bounds texture bytes in flight. [Geometry](../../native/crates/enginehook-d3d12/src/storage/direct.rs) uses a DirectStorage file queue. [Textures](../../native/crates/enginehook-adapter/src/dstorage/textures/direct.rs) skip reads for held levels, validate source offsets and detile into the upload layout. [Memory requests](../../native/crates/enginehook-d3d12/src/storage/memory.rs) retain recipes through retries. The [completion proof](../../native/crates/enginehook-contract/src/proof.rs) keeps separate geometry, zlib and BCPack values.

### Full and Selective

[Conversion mode](../../launcher/ConversionMode.cs) is local to this installation. Full stores CPU archive pieces for playback. Selective keeps the original zlib streams in the game archives and [indexes them](../../native/crates/enginehook-adapter/src/dstorage/piece_store/convert.rs) for on-demand CPU decompression. GPU pieces, textures and packed acceleration structures still need preparation. [Playback](../../native/crates/enginehook-adapter/src/dstorage/piece_store/pieces.rs) accepts only exact source markers for eligible CPU reads. A missing GPU record or a changed archive still blocks use. A mode change requires a new check. Switching to Full replaces source markers. Switching to Selective preserves completed pieces and saves space only for new work. Selective can add CPU time during streaming and needs a larger in-memory key table.

New GPU pieces and texture units use [Fastest GDeflate](../../native/crates/enginehook-cache/src/store.rs). Already prepared streams remain valid. Isolated CPU compression samples ran 3.18–9.90 times as fast and used up to 3.86% more bytes. One earlier Full store held 46.06 GiB of CPU payloads. These are sample measurements. See [the later Full conversion](full-renderer.md#texture-read-concurrency) for observed stage times. The net size difference on a fresh Selective conversion and its gameplay costs remain unmeasured.

### Shared preparation and play

**Prepare** calls `prewarm <exe> --progress-json`. Progress, completion and errors arrive as individual JSON lines. Stop writes `stop` to standard input. Closing during preparation requests a stop. Lost input also requests a stop. [The store](../../native/crates/enginehook-cache/src/store.rs) checkpoints work as it goes. After an interruption, use **Resume** when setup finds the saved work. Readiness requires the Direct stamp or both converted store stamps, plus the [shader and pipeline checks](../../native/crates/enginehook-d3d12/src/pipeline/prepare/preparation.rs). A clean exit alone cannot mark the renderer ready.

**Play** checks again. If files need preparing, the launcher opens setup and waits for confirmation. A missing optional library can prompt to continue without that feature. It calls `play <exe> --progress-json` with either `--no-mods` or a [reviewed menu selection](full-renderer.md#vise-and-kerosene). The title starts separately after preparation. Error details and an Open log action remain in VINT.

### Warming pipelines before play

**System → Shaders → Shader warmup** runs [prewarm](../../native/apps/enginehook/src/prewarm.rs) with `--pipelines-only --progress-json`. It works even when setup already reports Ready. The [worker](../../native/apps/enginehook/src/supervision/status.rs) verifies the required stamps against the selected title and mode under its lock. It skips both conversions and their compaction passes. It merges compatible recipe lists, checks the shaders, walks the eligible pipelines, flushes the stores and ends. The [supervisor](../../native/apps/enginehook/src/supervision.rs) reports two stages and checks readiness again. A missing list writer, lost device or unfinished walk cannot establish readiness. Stop preserves saved work.

**First installation.** On 30 December 2026 build 2026.12.30.4 translated all 25,904 distinct shaders in 154.8 s. It shipped no starter list. The local list contained no recipes. The 2 ms walk created zero pipelines and reported zero skips, refusals or derived entries. The old check required a link between a recipe and a driver key, so the empty walk could never pass. Resuming that same build repeats the error.

[Completion](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate.rs) records a [sealed empty mark](../../native/crates/enginehook-d3d12/src/pipeline/prepare/marks.rs) only for a completed, unlimited walk containing no pipelines. [Setup and Play](../../native/crates/enginehook-d3d12/src/pipeline/prepare/preparation.rs) accept newly learned recipes after that mark when the imported recipe log and current driver history remain intact. They also accept a change confined to the recognized screen effects when the base stages and other preparation keys match. The shader stage prepares the current effects on launch and Play can compile new pipelines as needed. Explicit warmup still checks the exact variants. A populated mark still needs a matching walk link. See the [restart tests](../../native/crates/enginehook-d3d12/src/pipeline/prepare/tests/preparation.rs) and [pipeline counts](pipeline-counts.md).

**Recovery from .4.** With the corrected executable installed, keep the same conversion folder and mode. Choose Check and Resume once, or use Shader warmup when the archive and texture checks pass. No clear or rebuild is required. A first run without recipes can play and record them. A later warmup replays the learned list. Actual first-use compilation may still interrupt play.

The [starter list format](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped.rs) supports a matching `pipelines.list` beside the native executable. The [offline exporter](../../native/crates/enginehook-d3d12/examples/pipeline_list.rs) requires compatible device notes and at least one matching prepared walk link for each input. A ready but empty store alone supplies no recipes. Follow the [asset policy](../../native/docs/asset-policy.md). [Packaging](../../tools/package_vint.py) adds `native/pipelines.list` when the checkout has one for the supported game. No release up to 2026.12.31.3 included one. The repository now carries a [merged list of 52,513 pipelines](../../native/pipelines.list) for the next release. Since 1 January 2027 [a list that was never joined](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped/take.rs) counts as missing preparation in both setup and Play, so an already prepared player gets a new one. The walk compiles only what it adds. A damaged list or one for another game build is ignored and never asks for preparation. Never substitute a raw shader cache.

### The main menu waits for the remaining pipelines

Most pipelines are made before the game process starts. [The running game](../../native/crates/enginehook-d3d12/src/pipeline/prepare/used_first.rs) still keeps what earlier sessions drew with and makes listed records that the last finished walk did not. Since 1 January 2027 the [main menu takes no keyboard, mouse or gamepad input](../../native/crates/enginehook-contract/src/menu_hold.rs) until that work and the title's own long compiles have been quiet for 500 ms. Up to 64 records are queued at once meanwhile and nothing gives way to late frames. The [pipeline progress panel](../../native/crates/enginehook-settings/src/hud.rs) gains one dim line saying that input resumes afterwards, with the skip key drawn as the F10 menu draws its own. It names Backspace, B or Circle for the device used last.

- Holding Backspace or gamepad B / Circle for one second releases the menu. Work continues in the background as before.
- It also releases after 60 seconds without progress, or when the menu is gone. It never holds twice in one session.
- A prepared start with nothing left never holds. Neither does a benchmark flight, scripted keys or an input tape.
- Pressing Skip during preparation leaves the walk unfinished. Nothing is then listed for the running game, so the menu does not impose the skipped work again. The next launch resumes it.
- F9, F10, F11, Alt+Enter and closing the window keep working.

The hold applies to the title's start screen, the one that offers the account picker and the player. It is the only menu before the last save loads, with or without the intro. The title's front end flag stays off there, so the [input thread](../../native/crates/enginehook-hle/src/mousehook/menu_state.rs) takes the absence of a player as the sign. [Tests](../../native/crates/enginehook-contract/src/menu_hold_tests.rs) cover the release rules, input muting and the queue without the game. Private runs on 1 January 2027 on a Radeon RX 9070 XT confirmed that the hold starts, the panel shows, the hold ends by itself and Backspace ends it early. With a warm driver cache the hold lasted about one second, so the longer runs limited the game to a few processors. It always ended before the start screen's prompts appeared. Blocked input on a visible prompt and the gamepad skip have not been seen in the running game.

### Texture read concurrency

On 30 December 2026 a Full conversion in local build 2026.12.30.4 completed the archive step in 696.0 s, with 47,165 MiB of CPU data and 59,672 MiB of GPU pieces. A separate earlier run took 1,484.2 s and stored 57,092 MiB of GPU pieces with the same input counts. The new GPU payload was 4.52% larger, above the earlier sample estimate. These runs were not controlled for other activity or drive state. The .4 texture walk covered 57 stores and 357,115 pages in 669.8 s. All 1,048,079 units converted with zero refusals. The stored textures occupied 63,543 MiB.

A one-minute sample during the .4 texture walk showed 94.9% physical disk busy time, 87.3 MiB/s read and 90.3 MiB/s written on the same NVMe. VINT used about 3.43 logical processors across 32 workers. The process averaged 2,017 read operations/s at 43.9 KiB per read. The time-weighted average physical read queue, estimated from the per-second read rate and mean service time, was 0.95 outstanding reads. Other processes also used the drive. The observations are consistent with a single synchronous file handle limiting overlap. [Windows serializes synchronous operations on one such file object](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/nf-wdm-zwcreatefile).

A separate read-only test on the same Gen3 NVMe used 32 workers and 1,280 randomized, aligned 40 or 44 KiB reads per trial against a 52 MiB file. Every variant read the same data and passed a digest comparison. Median rates across four balanced seeds were as follows.

| Independent readers | Unbuffered MiB/s | Warm buffered MiB/s |
|---|---:|---:|
| 1 | 227 | 3,071 |
| 2 | 450 | 4,720 |
| 4 | 848 | 6,282 |
| 8 | 1,412 | 5,850 |

The test omitted writes, decoding, detiling and compression. Four readers are the first candidate for a matched full conversion. The isolated rates cannot predict overall preparation time.

The [texture prewarm](../../native/crates/enginehook-adapter/src/dstorage/texture_store/prewarm.rs) distributes workers across independently opened file handles per store. One reader is the default. The [local setting](../../launcher/ConversionMode.cs) caps the count at eight. Split requests reuse validation for the same consecutive path and identity inside a record. The next record checks again. The [final check](../../native/apps/enginehook/src/convert.rs) rejects changed stores before publishing a completion stamp. A reader change leaves keys, bytes, existing checkpoints, gameplay and shader preparation alone. [CPU tests](../../native/crates/enginehook-adapter/src/dstorage/texture_store/tests_prewarm.rs) verify file position isolation, concurrent offsets, truncation and identity changes.

The [cache writer](../../native/crates/enginehook-cache/src/store.rs) publishes after 16 MiB, 32,768 pending entries or an idle interval. Buffered data counts toward the two-minute checkpoint deadline. The entry limit protects runs of one-byte Selective markers. It does not change the payloads or the existing flush requirements. [Writer tests](../../native/crates/enginehook-cache/src/store/tests.rs) cover a busy queue and checkpoint before idle.

Measure an independent Full cache for each reader count before promoting a default. Match title, hardware, free space, codec, worker count and drive temperature. Compare actual wall time, source requests and MiB/s, stored unit counts, bytes and refusals. Verify decoded content, interrupt and resume away from the primary cache. Keep storage-only read tests separate from complete conversion measurements.

## Settings and saves

[Settings mapping](../../launcher/FullRendererSettings.cs) applies the console table before explicit graphics overrides. The [native reader](../../native/crates/enginehook-settings/src/file.rs) expands `vint_profile` and saves resolved controls through F10. The launcher compares the last settings it sent with the next selection to preserve unrelated F10 edits. The [F9 panels](osd-design-system.md#f9-performance) use a common cycle and gauge painter. Launcher preferences apply on launch.

The [launcher preview](../../launcher/FullRendererSync.cs) reads F10 after play and at startup. Local edits carry a per-field revision in the launcher preferences and the last-write snapshot. This lets someone explicitly restore the previous launcher choice after an F10 change. The native INI never receives revision tokens. During an upgrade, an old snapshot can omit the two fog rows. The launcher preserves existing F10 values until an explicit edit to the relevant row. [Migration fixtures](../../launcher/tests/FullRendererChecks.cs) cover a split pair and changing one row. A native choice outside the launcher's list, such as 2880p, stays visible and passes through untouched until the player edits that row. [Profiles and exports](../../launcher/SetupSettings.cs) capture the effective choices, including validated native-only values. Older imports preserve missing Direct fields.

The [layout](../../launcher/SettingLayout.cs) places display, graphics, picture and input settings on their own pages. The generated catalog includes timing from `Field::applies`. A title reset appears as **After a short pause**, a restart as **Next launch**. Immediate rows need no badge. [Row help](../../launcher/SettingRows.cs) includes timing and the prerequisites for disabled options. Five shared controls retain all their choices and [native warnings](../../launcher/NativeGraphics.cs) in the launcher. These cover world detail, ray-traced sun and moving shadows, hair memory and motion blur. Other advanced controls stay in F10.

### Controls and display

The [launcher checks](../../launcher/tests/FullRendererApplicability.cs) require every option to reach the settings file or another launch path. The renderer uses FSR 4 when FSR is selected. Six ultrawide sizes map directly to the native display settings. Auto requires an exact monitor match. At 5120 pixels wide, the launcher warns before changing 100% FSR rendering to 77% or using a 16∶9 fallback without scaling.

[Play](../../launcher/FullRenderer.cs) supplies the controls, mouse and keyboard gate and prompt choice after clearing inherited settings. [Input routing](../../native/crates/enginehook-hle/src/modules/gameinput/hub.rs) keeps keyboard, mouse and emulated pad actions out of the game in Controller only mode. Host shortcuts such as F9 and F10 remain usable. Mods may handle their own shortcuts. [Auto prompts](../../native/crates/enginehook-game/src/prompts/live.rs) track the accepted active device. XInput retains priority over duplicate raw HID devices. Select PlayStation explicitly when a remapper reports a Sony pad as Xbox. Fixed prompts change the artwork independently of input filtering. The [native executable](../../native/apps/enginehook/build.rs) and its game window use the same icon as the launcher.

[Controls](../../launcher/NativeControls.cs) exposes first-person field of view, the F9 counter corner and size, F10 text size, frame recording key, game language and subtitles. The launcher maps `game_language` to native `language` and preserves `Language` for `interface_language`. F6 is the default recording key. The play guide follows the configured binding.

The [controller router](../../native/crates/enginehook-hle/src/modules/gameinput/menu_pad.rs) recognizes View + Y for F9 and View + Menu or LB + RB + View for F10 before merging devices. Shortcuts latch per controller through release. F10 consumes navigation until the closing input passes. [Menu hints](../../native/apps/enginehook/src/run/prompts.rs) use the same fixed or automatic controller layout as the title.

[Run startup](../../native/apps/enginehook/src/run/mod.rs) supplies [one picture snapshot](../../native/crates/enginehook-d3d12/src/picture.rs) before starting the render workers. Device recreation retains exposure, the overlay colours and any frame generation provider pin. The [source audit](../../native/tools/test_check_legacy.py) confines those four inputs to the runner and the three DualSense inputs to the pad settings and player.

### DualSense over USB and Bluetooth

[The HID reader](../../native/crates/enginehook-pads/src/playstation.rs) recognises DualSense and Edge, requests full reports, reads battery and supports one-finger map input. [Trigger output](../../native/crates/enginehook-pads/src/playstation/out.rs) scales the final game or fallback order once for either transport. Off releases both triggers, Weak and Medium keep at least one unit in each active zone and Strong preserves the original. Ordinary grip rumble is independent.

On Direct, **Auto** and **Off** preserve ordinary rumble. The launcher displays a saved Auto as Off until the player edits the switch. Only **On** or an explicit `VINT_DS_HAPTICS=1` opts into audio. The optional [mixer tap](../../native/crates/enginehook-adapter/src/pad_haptics.rs) verifies the image and complete entry before installation. A mismatch leaves both transports inactive. The mixer copies 256 stereo frames per callback to a [bounded ring](../../native/crates/enginehook-pads/src/haptics/ring.rs). `VINT_HAPTICS_GAIN_DB` accepts −24 to +24 dB and defaults to +8 dB.

The [WASAPI player](../../native/crates/enginehook-pads/src/haptics/player.rs) checks four channels at 48 kHz both during discovery and before activation. It uses USB channels 3 and 4. An incompatible endpoint leaves ordinary wired rumble available. A working USB endpoint takes priority. Light and trigger reports preserve audio mode while the stream is active. Test road texture, gunfire, grip-only effects, unplug, replug and exit before changing Auto.

[Sony’s supported PC path](https://www.playstation.com/en-us/support/hardware/pair-dualsense-controller-bluetooth/) requires USB for audio haptics. Direct also has an experimental Bluetooth transport based on the [Windows community protocol](https://github.com/yyusvf/ds5-bt-haptics/blob/3b07d4e0978dcf6924ea3d6c9b89f78dd03b3dac/DS5BtHaptics/Protocol.cs). VINT feeds its own mixer output directly to the pad. There is no virtual USB driver, speaker, headset or microphone stream. The first assigned Sony HID slot can own the wireless stream if it is a DualSense and reports a large enough output buffer. An XInput remapper can hide the native controller.

The [encoder](../../native/crates/enginehook-pads/src/wireless.rs) filters and decimates 48 kHz stereo to 3 kHz. Four mixer blocks produce 64 signed eight-bit stereo samples in a 142-byte `0x32` report every 21.33 ms. The [writer](../../native/crates/enginehook-pads/src/playstation/stream.rs) serialises these reports with `0x31` effects, numbers both on one sequence and appends descriptor padding after the checksum. Silence returns grip control to the game. A failed write disables wireless streaming until reconnect. A new owner starts at the newest samples.

The [independent checksum fixtures](../../native/tools/test_dualsense_bt.py) cover the Windows layout and 1,500 double-frame packets over 32 seconds of sample time. The earlier single-frame prototype used a different header. The Rust tests also cover filtering, counter wrap, trigger changes, silence and failed writes. Actual device latency, delivery, rumble coverage and USB handoff remain unverified.

### Console profiles and overrides

**Graphics → Starting point** offers Series S, Series X, PS5 and PS5 Pro. **Auto** shows the active console profile’s value when known. **Game default** leaves a row to the game. **Use profile for all** reapplies the console profile and clears title overrides. The [launcher quality level](../../launcher/FullRendererSync.cs) follows F10. A mixed set shows Custom.

F10’s [quality preset](../../native/crates/enginehook-settings/src/knobs.rs) covers 24 ordinary level controls. Low requests Medium sun cascades because those maps are smaller. Ultra stops at High for grass shadows. Game default leaves these values to the title. Custom identifies a mixed set. The preset leaves advanced, on/off and numeric controls alone. From the native workspace, regenerate the [catalog](../../launcher/NativeGraphics.g.cs) with `cargo run --locked -p enginehook-settings --example launcher_graphics` and run `cargo test --locked -p enginehook-settings --example launcher_graphics` after changing [the source definitions](../../native/crates/enginehook-settings/examples/launcher_graphics.rs).

PS5 Pro uses [one shared table](../../crates/vint-game/src/ps5_pro.rs) based on LMB v0.8.1. The renderer uses the Series X device model and selects Balanced for the automatic FSR preset. It [applies](../../native/crates/enginehook-settings/src/profiles.rs) the 42 entries with adjustable native controls over [the original console table](../../native/crates/enginehook-settings/src/profiles_table.rs). Native-only rows and other console profiles retain their original values.

The 17 changes to EngineHook's PS5 Pro preset are listed below. Keys omit the `title.` prefix.

| Native controls | Previous PS5 Pro preset | Shared choice |
| --- | --- | --- |
| `lighting`, `particles`, `skin_scattering`, `texture_streaming`, `grass_sun_occlusion`, `weapon_textures` | Medium | High |
| `sun_cascades`, `reflections` | Low | High |
| `local_light_maps` | Low | Medium |
| `fog_full_size` | Off | On |
| `screen_space_sun` | 0 | 1 |
| `damage_models`, `rt_moving_things` | Unspecified | On |
| `decals`, `fur` | Unspecified | High |
| `texture_upgrades` | Unspecified | 20 per frame |
| `people_prop_textures` | Unspecified | Ultra |

The game clamps screen-space sun occlusion to 0–1, so the table's value of 2 becomes 1 in the native file. Decoration resolution shift 0 corresponds to Full. Moving shadows already defaulted to On. Eight table entries lack adjustable native equivalents for the same fields. These cover overall texture, volumetric and water quality, asynchronous compute, character textures, parallax occlusion, long shadows and map MSAA. The launcher handles the ninth entry, the FSR preset.

**Validation risks.** The [native controls](../../native/crates/enginehook-settings/src/knobs.rs) carry [F10 warnings](../../native/crates/enginehook-text/lang/en.ftl) that experimental texture limits may crash the game. People's item textures at Ultra and weapon textures at High are new to this preset. Vehicle textures remain at Ultra. Full-size fog can cost more GPU time at 4K, as can ray-traced sun and local shadows. Matching settings alone does not establish image parity, console accuracy, performance or stability. Compare captures and repeat matched flights with the effective settings recorded.

**Existing PS5 Pro files.** The [launcher](../../launcher/FullRendererSettings.cs) applies `vint_profile = ps5-pro` and writes pinned launcher choices before `vint_inherit = ps5-pro` during migration. The [reader](../../native/crates/enginehook-settings/src/file.rs) compares subsequent F10 rows with the previous preset. Old defaults give way to the shared values, including `title` on previously unspecified rows. Custom F10 choices survive. An F10 value identical to its old default cannot be distinguished from that default. A pinned launcher value remains explicit even if it matches the old default. F10 saves the resolved rows and the `console_profile` name without migration directives. The name alone never reapplies a preset. [Profile tests](../../native/crates/enginehook-settings/src/profiles_tests.rs) cover migration, overrides and saves.

Explicit launcher overrides use these native title controls.

| Launcher control | Native key |
| --- | --- |
| World detail | `title.draw_distance` |
| Small objects | `title.small_cull` |
| Shadows | `title.sun_cascades` |
| Motion blur | `title.motion_blur` |
| Particles | `title.particles` |
| Reflections | `title.reflections` |
| Ray-traced sun shadows | `title.rt_sun` |
| Ray-traced moving shadows | `title.rt_moving_things` |
| Global illumination | `title.global_illumination` |
| Texture streaming | `title.texture_streaming` |
| Hair | `title.hair_memory` |

The native reader accepts the named numeric choices exactly, including `1` for world detail. The launcher disables dependent settings in place and keeps the saved values. There is no texture resolution limit or grass detail control. The game ignores the grass distance row. Texture detail distance controls where detail changes.

**Graphics → Water, fog and effects** offers two independent controls. **Lighting inside fog** writes `title.volumetrics_lighting`. **Fog and light shafts** writes `title.volumetrics_raymarch`. The [legacy combined choice](../../launcher/FullRendererSync.cs) supplies both rows for older setups. A later F10 edit to either row survives a change to the other.

[Exposure](../../native/crates/enginehook-d3d12/src/present/compose.rs) selects the original composition stages when neutral. For separate scene and interface planes, [the shader](../../native/crates/enginehook-d3d12/shaders/compose.hlsl) scales linear scene colour by 2^EV before display mapping, from −1 to +1 stop. The advanced `VINT_EXPOSURE` override also accepts values out to ±2 stops. A generated pair uses one exposure decision. Menus, loaders and single-plane frames skip this adjustment to protect baked-in UI.

### Texture filtering and sharpness

The renderer reads **Graphics → Textures** at startup. The [launcher](../../launcher/FullRendererSettings.cs) writes `texture_filter` and `texture_bias` directly to the native file. [Native sampler creation](../../native/crates/enginehook-d3d12/src/descriptor/sampler.rs) applies them to dynamically created samplers.

- **Texture filtering** defaults to 16x. Game keeps the title's request. 2x, 4x, 8x and 16x set a minimum for plain anisotropic filtering above 1x. Point, ordinary linear, comparison, minimum, maximum and fixed shader samplers keep their original filters.
- **Texture sharpness** keeps the primary level bias. Off drops the upscaler's secondary bias. Match output removes one extra level of negative bias, down to zero. Full keeps that bias within the console field's range. This is separate from FSR sharpening.

Standalone native files with no entries keep the original Game filtering and quantized console bias. The [launcher defaults](../../launcher/Preferences.cs) select 16x and Off.

### Texture detail at driving speed

In a land vehicle at 28 m/s (about 100 km/h) or more, the title lowers every texture level that would rise. Large surfaces ahead stop one level short of the finest. `fix_road_detail` replaces [that rule](../../native/crates/enginehook-adapter/src/title_fixes/road_detail.rs) so they keep the level their distance asks for. Small or unsized requests and turned-away views follow the title's rule. Distances, the memory budget and the upgrade limit still apply. It is on by default. Set `fix_road_detail = off` in the native settings file to restore the title's rule at the next launch. The log reports the first time it keeps a level.

On 30 December 2026 the same rule in the removed standard renderer ran on one drive each way. The player saw less road blur. Frame rate (33.6 with it, 33.9 without) and video memory were about the same. The Direct version has not run in the game.

### Dynamic weather and rain

**Picture → Weather** selects a single schedule for the next launch. The [native installer](../../native/crates/enginehook-adapter/src/title_fixes/install.rs) checks the supported image before enabling a VINT schedule. The launcher keeps EngineHook's separate save-writing `fix_weather` off. A native file enabling it alongside either VINT schedule stops startup.

| Choice | Behaviour |
| --- | --- |
| Seasonal | The launcher default uses the [shared cycle fixes](../../crates/vint-weather/src/seasonal.rs). All eleven sites must match before installation. A partial placement rolls back. |
| Varied | The [Beer weather scheduler](../../crates/vint-weather/src/lib.rs) alternates title weather and unsettled spells outside missions. `weather_variance` accepts low, medium, high (default) or extreme. |
| Off | The title keeps its own story schedule. This is the standalone default for `dynamic_weather`. |

**Rain fix** is independent and starts off. With `fix_dry_rain = on`, the [rain handler](../../native/crates/enginehook-adapter/src/title_fixes/rain.rs) restores drops during wet free-roam weather, follows the blend and leaves scripted rain alone. Seasonal runs this handler after its own weather update so the two features share one hook. Varied runs on a separate script tick. [Boot](../../native/crates/enginehook-adapter/src/boot.rs) reports the installed weather ranges for mod compatibility checks.

### Background blur

**Background blur** starts off. When selected, `overlay_blur = on` applies a [5×5 filter](osd-typography.md#background-and-composition) behind translucent pixels in the performance panel, notices and menu. Set panel opacity below 100% to see it. The renderer takes each background from the current picture immediately before drawing that layer.

### FSR 4 inputs and presentation

The [size query](../../native/crates/enginehook-adapter/src/fsr4/hooks.rs) computes FSR render dimensions from each output axis and the selected ratio before render targets are allocated. [F10 and preflight](../../native/crates/enginehook-settings/src/model.rs) use the same nearest 16-pixel tile, capped by the largest complete tile in the output. At 2560 × 1440 Balanced the result is 1504 × 848. At 3840 × 2160 Performance it is 1920 × 1088. Native AA at 1920 × 1080 renders 1920 × 1072. The displayed output is unchanged. Native rendering without FSR and the game’s own scaling retain their previous dimensions.

[The dispatch hook](../../native/crates/enginehook-adapter/src/fsr4/hooks.rs) operates on a private copy of the title's FSR request with a verified native direct list and booked resources. The shipped provider supports these controls. A custom upscaler bypasses the overrides.

- **Display → Upscaling → Sharpening** controls FSR's RCAS pass. With PS5 Pro selected, Auto [requests 0.4](../../launcher/FullRendererSettings.cs) at launch. Other console profiles keep their previous defaults. An explicit strength or Off overrides Auto. The [native file](../../native/crates/enginehook-settings/src/file.rs) accepts `fsr_sharpness = default` to preserve the title's choice, `0` to disable sharpening or an integer percentage from 1 to 100. The [dispatch conversion](../../native/crates/enginehook-adapter/src/fsr4/decode.rs) converts `40` to 0.4. The separate `title.sharpening` switch stays unchanged.
- **FSR temporal masks** default to Off. Reactive, Composition and Both select which missing inputs to estimate. [The mask shader](../../native/crates/enginehook-d3d12/shaders/fsr_masks.hlsl) compares HDR colour with reprojected history using depth, motion, jitter and exposure. Diverging motion contributes to the composition mask. [The pass](../../native/crates/enginehook-d3d12/src/upscale/masks.rs) retains title-supplied masks. A reset, frame gap, resize or incompatible exposure starts fresh history. The two R8 masks and two RGBA16F history images cost about 142 MiB at 3840 × 2160 before alignment. Unsupported inputs disable generation for that FSR context and leave the title's request intact.
- **FSR 2× frame generation** defaults to Off. The launcher maps its single FSR 2× choice to `frame_generation = fsr-2x`. This selects FSR 4 upscaling implicitly so each title frame supplies depth, motion and projection data. Upscaler Off requests Native AA in this case. Game uses the selected FSR preset. [The snapshot pass](../../native/crates/enginehook-d3d12/src/upscale/frame_inputs.rs) requires render-resolution, unjittered motion and finite reversed depth. It saves private R32F depth and RG16F motion on the same direct list and publishes them to [frame generation](../../native/crates/enginehook-d3d12/src/framegen.rs) after a successful FSR dispatch. A pair costs about 63 MiB at 3840 × 2160. The pool allocates up to six pairs on demand. Reuse requires both producer completion and release by the consumer. No available pair means the frame proceeds without interpolation.

[The generator](../../native/crates/enginehook-d3d12/src/framegen/generator.rs) primes history on startup and resets it across discontinuities. A missing camera, incompatible surface, unavailable input or inactive gameplay skips interpolation. On a refused dispatch the [presentation lane](../../native/crates/enginehook-d3d12/src/present/lane/generated.rs) discards the unsubmitted list and keeps the original. A successful pair uses two ordered flips on the same direct queue. The separate game UI plane and VINT overlays are added after interpolation. A HUD already drawn into the scene cannot be separated this way. [Provider selection](../../native/crates/enginehook-d3d12/src/framegen/provider.rs) tries FSR 4.x then 3.1.x from the signed generation DLL. [Context creation](../../native/crates/enginehook-d3d12/src/framegen/ffx.rs) reports the active version in F9 and the log. A strict diagnostic pin such as `VINT_FSR_FG_VERSION=3.1` disables cross-family fallback. This does not add an FSR 3.1 upscaler. RX 6000 and 7000 hardware verification remains open. XeSS generation is unavailable in Direct.

F9 shows the real frame rate and [a separate generated rate](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs) as `+N FG`. Only successful extra presentations count. Check the log for `FSR generation: first generated picture presented`. Use generation off for performance comparisons.

The [GPU load reader](../../native/crates/enginehook-d3d12/src/measure/gpu_load.rs) sums the Windows engine counters for this process. Windows can stop counting 3D and compute time for every program until the PC restarts. The log then warns that `Windows is not counting GPU time on this card`. F9 falls back to [the AMD driver's graphics activity](../../native/crates/enginehook-d3d12/src/machine/card/card_clocks.rs), which covers the whole card and all programs. Other vendors show no figure in this case. Benchmark and telemetry columns stay on the Windows counters, so discard their GPU load when the warning appears.

### HDR and tone mapping

Choose HDR and the tone mapper in Display before launch. [Boot](../../native/crates/enginehook-adapter/src/boot.rs) checks whether Windows HDR is active on the primary display. Auto follows Windows. On falls back to SDR when the display cannot enable HDR. A launch in SDR requires a restart to enter HDR. On an HDR launch the [monitor poll](../../native/crates/enginehook-d3d12/src/present/monitor.rs) checks for changes every 500 ms. If PQ output is unavailable the [swap chain](../../native/crates/enginehook-d3d12/src/present/swapchain.rs) can use SDR on its existing ten-bit images. Display primaries and automatic peak calibration stay fixed until restart.

- [HDR controls](../../native/crates/enginehook-d3d12/src/hdr.rs) use the detected or manually selected peak and independent scene and UI white levels, both 203 nits by default. Game retains title rendering at reference white. Neutral softens highlights during composition.
- PhotopicDRT, Vanilla+ and PsychoV operate on the [scene](../../native/crates/enginehook-d3d12/shaders/hdr_scene.hlsli) before PQ encoding. The [pipeline](../../native/crates/enginehook-d3d12/src/pipeline/make/build.rs) replaces only four recognized shader hashes for LUT generation, output and calibration. Unrecognized shaders and quad-mask variants keep their original code.
- [Generation](../../native/crates/enginehook-d3d12/src/framegen/ffx.rs) uses R10G10B10A2 for HDR10 with PQ and an absolute range of 0–10,000 nits. A custom display peak affects mapping, never this transfer range. If the device lacks the required typed writes, the original still presents. Both pictures use the same [composer](../../native/crates/enginehook-d3d12/src/present/compose.rs) for Rec.2020/PQ output, SDR fallback and separate UI brightness. Scene mapping is applied once.

### Frame pacing

**Display → Frame rate** offers Immediate, Smooth, Smooth+ or EngineHook. Smooth remains the launcher default. Legacy standalone native settings default to EngineHook. The renderer reads the selection at startup. The cap includes generated frames. The launcher maps a finite cap to 20–1000 FPS. Uncapped play is allowed. The launcher labels its fixed default **60 (recommended)**. F10 Auto uses the display refresh rate.

[EngineHook timing](../../crates/vint-pacing/src/enginehook.rs) advances absolute deadlines and resets after a long stall. The [pacer](../../native/crates/enginehook-d3d12/src/present/pacer.rs) applies this cap before input and falls back after presentation during menus and loading. Immediate adds no presentation smoothing. Smooth uses the [Smooth clock](../../crates/vint-pacing/src/smooth.rs) and Smooth+ adds [simulation timing](../../crates/vint-pacing/src/motion.rs). [Native playback](../../native/crates/enginehook-d3d12/src/present/pacer/playback.rs) keeps its ordered queue and checks the copy fence. Smooth+ falls back to Smooth without a matching simulation timestamp. The earlier flights did not isolate the pacers.

### Ray Regeneration and Beer

[Ray Regeneration](../../native/crates/enginehook-d3d12/src/ray_regeneration.rs) requires FSR 4. Its controls are under **Graphics → Reflections → More**. Auto targets opaque reflections and glass. Water is opt-in through Water or All. Beer requests raw opaque reflections and supports half or full resolution and rough surfaces. The launcher disables Beer for glass-only or water-only operation. All these controls start off. Unsupported layouts keep the original lighting. The native path holds private descriptors and resources through submission. Look for `Ray Regeneration lighting bound` by surface and check actual imagery separately.

Following descriptor tables costs recording time on every thread. The [view registry](../../native/crates/enginehook-d3d12/src/ray_regeneration/views.rs) now starts only at the first directly dispatched reflection pass. At `63c4833` four 1440p city flights on a Ryzen 9 5950X and RX 9070 XT averaged 47.9 and 46.7 FPS with Ray Regeneration off against 37.5 and 36.9 with it on, while no lighting was replaced. The game dispatches these passes indirectly, so the option still replaces nothing here.

### Ray hits

The [shader writers](../../native/crates/enginehook-decompiler/src/write/dxil/emit/rays.rs) read a committed hit's data only after checking that there is a hit. Reading it after a miss is undefined. This is a likely cause of start-up hangs, but no capture identified the failing instruction. Run the [audit](../../native/tools/audit_ray_hits.py) on prepared shaders to find unguarded reads.

The .6 sessions at 2560 × 1440 Balanced reported 1505 × 847, outside the 16-pixel requirement, with no logged denoiser dispatch or lighting replacement. The fixed bright right edge is consistent with incomplete tile coverage. The dark streaks on moving surfaces remain unexplained. Check the [eligibility diagnostics](../../native/crates/enginehook-d3d12/src/ray_regeneration.rs) and lighting binding on a new run before attributing either symptom to denoising. The CPU tests verify dimensions and decisions only.

### VISE and Kerosene

Use the existing **Mods → VISE loader** switch. Enable the VISE menu for **Insert** or **RB / R1 + D-pad Left**. [Fresh Kerosene settings](../../launcher/Mods.cs) use **F7** and **LB / L1 + D-pad Down**. Press the two buttons within 150 ms. Existing settings take priority. Play skips the plugin host when the loader is off or nothing is selected. Loose-file mods, texture and VFS add-ons are not supported. A custom Kerosene build must be disabled or replaced with the bundled version.

[The launcher](../../launcher/ViseNative.cs) reads the pinned VISE 1.2.2 archive, including its Kerosene 0.15.0-alpha payload. It stages the selected set under `native-data/vise/menu`, `kerosene` or `both`. Each selection keeps separate menu settings. Some upstream bookmarks and favourites use shared per-user storage. VISE’s XInput proxy stays out of the native folder. Setup checks, preparation and benchmarks leave VISE off.

**Custom VISE plugins and scripts** starts off and stays out of portable presets. With VISE enabled, it stages enabled ASI files and Luau scripts from Mods, including their Luau libraries and the pinned interpreter. The selection lives in a folder named after its SHA-256 manifest under `native-data/vise/`. The [native selection reader](../../native/apps/enginehook/src/vise/custom.rs) verifies the command digest, exact list and file contents and holds the verified code files through shutdown. The checks bind the selected files to the launch. They cannot guarantee compatibility or safety. Only select trusted code. Changing a selection leaves the old data in place.

VISE 1.2.2 uses the Luau watcher for initial script discovery. A loaded interpreter alone can leave every script idle. When scripts are selected the launcher builds a fresh `selected/scripts` tree with its libraries. It grants read, execute and delete rights on the new code directories only. The [native host](../../native/apps/enginehook/src/vise/luau.rs) checks those permissions and locks the tree during play. Scripts can save JSON in `.data`. The watcher sees up to 64 entry scripts of up to 256 KiB each. Plugin watching stays off. Edit the originals and relaunch to change scripts.

The [supervisor](../../native/apps/enginehook/src/supervision.rs) accepts `--vint-vise` only for Play. The [host](../../native/apps/enginehook/src/vise.rs) verifies the staged core, ViceHook, selected plugins, profiles and configuration again in the game process. It gives VISE the mapped image after EngineHook has installed its own hooks. Only the VISE plugin manager loads the ASIs. Before title entry the host requires a matching image, the exact plugin count, the expected Luau watcher state in the 40-byte status record, zero failures and unchanged bytes at all recorded EngineHook sites, including the active VINT weather hooks. A failed check stops startup. See the selection's `vise.log` and the VINT launch log. The worker shuts down before the title mapping is released.

The [tagged source review](runtime.md#review-experimental-menu-compatibility) found a shared function. VISE checks the original settings row visibility entry and EngineHook's extra Graphics tab rewrites it. [Boot](../../native/crates/enginehook-adapter/src/boot.rs) leaves that tab disabled when a menu is active. Use F10 for graphics. [The native input handler](../../native/crates/enginehook-hle/src/modules/lifecycle.rs) leaves F7 to Kerosene during those sessions. EngineHook’s save-writing `fix_weather` stays off. VINT controls the weather schedule and rain independently.

On 30 December 2026 the audit covered 75 tables and 7,092 static checks. A different table digest blocks plugin activation until reviewed. [Launcher tests](../../tools/test-vise.ps1) covered isolated installation and refusal of altered or linked files. [The ABI check](../../native/apps/enginehook/src/vise/tests.rs) validated three staged selections, resolved the pinned DLL exports and read its stopped status without bootstrapping the game. The [offline Luau test](../../native/apps/enginehook/src/vise/tests/watcher.rs) ran the pinned interpreter on synthetic ticks and verified both test scripts and a library import. Menu shortcuts and No Filter’s effect in play still need live checks. The 85 dynamic profile locators and hooks installed after startup require separate validation. Check inputs, menu rendering under HDR and generation, plugin exit and title restarts on a private save copy.

### Direct data mods

When a [manifest](../../native/crates/enginehook-mods/src/lib.rs) is present, it must be readable UTF-8 and at most 1 MiB. A linked or unreadable manifest leaves the mod disabled. The [ZIP cache](../../native/crates/enginehook-mods/src/zip.rs) clears its completion marker before rebuilding and only publishes it after all files have been written.

[The launcher](../../launcher/DirectMods.cs) keeps consent local and off by default. Only Direct Play with the VISE loader off can opt in. Mods shows when the loader pauses Direct data mods and offers to disable the loader. Put trusted data folders or ZIPs in `native-data/mods`. Loose DLL and ASI files stay untouched. Whole-file and streamed replacements are unsupported. Use the checked custom VISE path for compatible plugins.

[The native command](../../native/apps/enginehook/src/mods/desktop.rs) produces the order, dependencies, conflicts, reasons for skips and crash hold. The preview is separate from the last start report. Disabled ZIPs stay packed. [Startup](../../native/apps/enginehook/src/mods.rs) skips empty data indexes and fails closed on a broken order or unwritable crash marker. After an interrupted run, review the list before choosing Resume.

For live validation use an independent test folder with one benign requested XML file. Require [a served lookup](../../native/crates/enginehook-adapter/src/mod_files/mod.rs) matching the owner and virtual path plus a nonzero run total. A mount alone is insufficient. Static checks leave dynamic VISE locators unresolved. Keep the two loaders exclusive pending a served-file check and a combined hook audit.

### Shared saves and removal

**System → Content** selects Ultimate Edition and the Vintage Vice City Pack independently. The [offline host](../../native/crates/enginehook-hle/src/modules/xstore.rs) reads [two durable IDs](../../crates/vint-game/src/addons.rs). Direct, Selective and Full all use this path. The [launcher](../../launcher/FullRenderer.cs) clears inherited overrides before applying the selection for Play. Changing packs needs a new launch and does not require preparation. [Setup and benchmarks](../../launcher/tests/NativeBenchmarkChecks.cs) receive neither the pack choices nor an explicit `VINT_OWNED_ADDONS` override. Product enumeration stays empty. The offline tests exercise the individual queries and the launcher environment. Verify item availability in game with an independent save copy.

Play uses the connected storage tree under `data/<title>/saves`, including `Player`, `SettingsProfileSettings` and story containers. A recognized `VINT_DATA_DIR` changes the base. [Play](../../launcher/FullRendererFiles.cs) backs up the shared profile before passing `--vint-saves` via the [supervisor](../../native/apps/enginehook/src/supervision.rs). [Native title initialization](../../native/apps/enginehook/src/run/mod.rs) redirects only [connected storage](../../native/crates/enginehook-hle/src/runtime.rs). Local storage, screenshots, conversion data, benchmark copies and standalone native profiles stay separate. [Play](../../native/apps/enginehook/src/saves.rs) and [launcher backup and recovery](../../launcher/Runtime.cs) take an exclusive `vint-saves.lock` beside the save directory. Native `fix_weather` remains off.

A .5 launch showed first-run setup after transfer. All 11 story containers matched the originals, but both profile containers were absent from the old import. That omission could explain the setup flow. On an independent copy of the standard profile, the [native reader](../../native/crates/enginehook-saves/src/store.rs) opened all 13 containers and read 26 blobs. [Save validation](../../native/crates/enginehook-saves/src/title_rules.rs) accepted all 13 without a version fallback. Confirm the title’s reaction in a play session. The [launcher fixture](../../launcher/tests/FullRendererChecks.cs) checks that all three kinds of data reach the child and that a write from the child appears in the original profile.

**Recover earlier saves** is for divergent slots in `native-data/saves/` from earlier builds. A former copy with identical story manifests and blobs needs no action. Ignore version numbers, write dates and the optional integrity sidecar when comparing content. On first full Play with different story progress, choose whether to use VINT saves or recover earlier slots. Recovery [validates](../../native/crates/enginehook-saves/src/import.rs) into a temporary profile, backs up VINT and adds committed versions. It preserves existing player and setup data and leaves the old tree intact. A disk failure between slot commits may leave a partial recovery. Check the backup before retrying.

For [native save copies](../../native/crates/enginehook-saves/src/copies.rs), restore walks the copy's `saves` and `storage` trees and compares the file names and lengths with `copy.txt`. Only the walked paths enter staging. The native importer treats an unreadable or nonempty slot in either layout as occupied. It refuses linked destination folders before replacing any slot. If a version number cannot advance, the [store](../../native/crates/enginehook-saves/src/store.rs) preserves the readable data and refuses the write.

**Clear & rebuild** shows the folder, conversion mode and size before confirmation. It checks the title, recognized stores and available space again before deletion, checks the resulting empty cache and starts normal supervised preparation. Clearing is irreversible. A stop during conversion preserves the new checkpoints. A VINT package update never clears a cache automatically.

**Remove files** previews the folder and size. It validates the selected storage family, versioned directories, producer markers and individual paths. A Direct rebuild keeps Full and Selective data. After successful Direct play with one unambiguous unversioned store and the current stamp, a separate confirmation offers to remove recognized old conversions. Switching mode never deletes them. It refuses junctions. It leaves the game, shader caches, settings, saves and other files in place. Recheck setup after changing the game or runtime.

## Evidence and checks

On 1 January 2027 four city flights at 220 km/h compared the feature ports with the version before them. They averaged about 45.0 and 44.8 FPS, a difference well inside the variation between runs. A PS5 Pro FSR 4 Quality comparison on 30 December 2026 with motion blur off averaged 49.70 FPS for the imported executable and 47.80 for stock EngineHook in three accepted flights each, with a hitch in one stock flight. Image parity and sustained play remain open.

Run `pwsh -NoProfile -File tools/test-launcher.ps1` for [process and save fixtures](../../launcher/tests/FullRendererChecks.cs) and [layout tests](../../launcher/tests/FullRendererUi.cs). In the native workspace run `cargo test --locked --offline -p enginehook`, `-p enginehook-settings --lib`, `-p enginehook-d3d12 --lib overlay::` and `-p enginehook-adapter --lib title_settings` with the same Cargo options. The fixtures cover stop, resume, invalid game rejection, save import, path isolation and overlay layout.

The 30 December 2026 checks covered [sampler selection](../../native/crates/enginehook-d3d12/src/descriptor/tests_sampler.rs), the [shared weather library](../../crates/vint-weather/src/lib.rs), conflicting schedules and the shared rain update. The [panel readback](../../native/crates/enginehook-d3d12/src/overlay/panel/tests.rs) checked original and blurred SDR pixels across a colour boundary on D3D12 WARP. These checks leave gameplay, HDR blur, frame generation and timing unverified. Run `cargo test --locked -p vint-weather --lib` from the repository root. For the native checks run the following in `native/` with the same offline SDK setup.

```powershell
$env:CARGO_NET_OFFLINE = "true"
cargo test --locked --offline -p enginehook-adapter --lib -- title_fixes::install::vint_weather_tests title_fixes::tests::a_dry_rain title_fixes::tests::the_rain title_fixes::tests::a_rain_level
cargo test --locked --offline -p enginehook-d3d12 --lib -- descriptor::tests_sampler overlay::blur::tests overlay::panel::tests::the_picture_lands_pixel_for_pixel
cargo test --locked --offline -p enginehook-adapter --lib fsr4::tests
cargo test --locked --offline -p enginehook-d3d12 --lib upscale::masks
```

The [adapter tests](../../native/crates/enginehook-adapter/src/fsr4/tests.rs) check FSR field offsets, sharpening and accepted frame input conventions. The [shader tests](../../native/crates/enginehook-d3d12/src/upscale/masks_tests.rs) use D3D12 WARP to read back the generated masks and two depth and motion snapshots taken before and after reuse of the same source textures. They also check that a consumer can hold a pair past the producer fence and that releasing it permits reuse. Confirm actual AMD dispatches separately. The `upscale: fsr4 inputs` log records supplied inputs, generated masks and effective sharpening. A snapshot alone cannot confirm that a generated frame reached the display.

The 30 December 2026 offscreen check `framegen::ffx::tests::signed_fsr_effects` created the 4.1.2 upscaler, 4.0.2 frame generator and 1.2.1 denoiser contexts together on an RX 9070 XT at 1920 × 1080 in SDR. This checked provider loading only. [WARP readbacks](../../native/crates/enginehook-d3d12/src/present/compose/tests.rs) check single-plane and separate UI composition and SDR fallback. [Layout tests](../../native/crates/enginehook-d3d12/src/pipeline/make/tests/root_layout.rs) check the scene replacements. End-to-end interpolation, HUD stability, lighting, display calibration and frame spacing remain unverified in play.

A separate release check reported 190 GiB remaining for a new folder and Ready for the existing converted stores. Two isolated story slots matched byte for byte after a round trip, and a destination backup existed. A physical interruption during conversion and gameplay on separate save copies require separate validation.
