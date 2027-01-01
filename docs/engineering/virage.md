---
id: "virage"
title: "VIrage reference benchmark"
kind: "runbook"
revision: "dbe16adc41978a7a3e2d9ad8d4b6f13f8e41bbe418d991e550eaeb349acd7c4f"
tags: ["VIrage","reference track","Steam Hardware Survey","graphics profile","Direct","frame time"]
symbols: ["camera-bench","Bench::hand_over","vint_profile","Settings::set_profile","fsr4_render"]
---

# VIrage reference benchmark

Use one configuration for the [README](../../README.md) so readers can compare the same seven sections across builds.
The full [VIrage](https://github.com/VIrage-bench/VIrage) reference track takes about ten minutes of measured flight.
Keep results from the shorter city route and [indoor walks](https://github.com/vint-vi/vint/blob/7365323908c7825bd25bdf99df538e3d5c5ad1474b15e5801b888e90d20946e5/docs/engineering/walking.md) separate.

## Choosing the graphics profile

Use the latest complete [Steam Hardware Survey for Windows](https://store.steampowered.com/hwsurvey/?platform=pc&l=english)
when selecting a new baseline. Record the month here and hold it fixed across compared builds.
In November 2026, **1920 × 1080** led primary displays at **51.56%**, ahead of 2560 × 1440 at 22.92%.
Use this as the output resolution. Steam reports display and GPU shares separately, so we cannot tell how many people use a particular pairing.

For the graphics preset, take the named desktop Radeon RX 6000 and newer cards in **Video Card Description (Windows)**.
Exclude generic names, mobile GPUs, older cards and the residual “Other” row. Count each model once, even if Steam also
lists it under a DirectX version. Use AMD's compute unit (CU) counts from the [RX 6000 reference guide](https://www.amd.com/content/dam/amd/en/documents/partner-hub/radeon/amd-radeon-rx-6000-series-quick-reference-competitive.pdf),
[RX 6700 XT](https://www.amd.com/en/products/graphics/desktops/radeon/6000-series/amd-radeon-rx-6700-xt.html),
[RX 6750 XT](https://www.amd.com/en/products/graphics/desktops/radeon/6000-series/amd-radeon-rx-6750-xt.html)
and [RX 7000 and 9000 specifications](https://rocm.docs.amd.com/en/latest/reference/gpu-specs.html).

| Desktop GPU | CUs | Share of Windows responses, November 2026 |
|---|---:|---:|
| RX 6500 XT | 16 | 0.18% |
| RX 6600 | 28 | 0.84% |
| RX 9060 XT | 32 | 0.92% |
| RX 7600 | 32 | 0.54% |
| RX 6600 XT | 32 | 0.28% |
| RX 6650 XT | 32 | 0.25% |
| RX 6700 XT | 40 | 0.56% |
| RX 6750 XT | 40 | 0.25% |
| RX 7700 XT | 54 | 0.24% |
| RX 9070 | 56 | 0.24% |
| RX 7800 XT | 60 | 0.63% |
| RX 6800 | 60 | 0.16% |
| RX 9070 XT | 64 | 1.68% |
| RX 6800 XT | 72 | 0.24% |
| RX 6900 XT | 80 | 0.16% |
| RX 7900 XT | 84 | 0.33% |
| RX 7900 XTX | 96 | 0.42% |

Sort by CU count and accumulate the survey shares until reaching half the included weight.
The 17 models total 7.92% of Windows responses. Half is 3.96%. Cards through 40 CUs account for 3.82%.
Adding the RX 7700 XT takes the total to 4.06%, so the weighted median is **54 CUs**.

Choose the console nearest this median. [Series X](https://www.xbox.com/en-US/consoles/xbox-series-x) has 52 CUs,
[Series S](https://www.xbox.com/en-US/consoles/xbox-series-s) has 20,
[PS5 and PS5 Pro](https://www.tomshardware.com/video-games/console-gaming/ps5-pro-confirmed-new-playstation-will-cost-dollar69999-on-november-5-with-larger-gpu-and-pssr-upscaling)
have 36 and 60. [Sony describes the Pro upgrade](https://blog.playstation.com/2024/09/10/welcome-playstation-5-pro-the-most-visually-impressive-way-to-play-games-on-playstation/)
as 67% more CUs. **Xbox Series X** is the closest at a distance of two.

CU counts give a rough way to choose a preset. Clocks, architecture, memory and ray tracing throughput vary across generations.
Restricting the same calculation to the nine RDNA 2 cards gives 32 CUs, nearest to base PS5. Direct's
[title table](../../native/crates/enginehook-settings/src/profiles_table.rs#L29) assigns Series X and PS5 identical values
and [preserves their distinct names](../../native/crates/enginehook-settings/src/profiles_tests.rs#L84).
The benchmark measures the host PC. It cannot predict a particular console's frame rate or the performance of other PCs.

## Direct capture

1. Start from the release revision in a private checkout with the [locked native dependencies](runtime.md).
   Build in `native/` with `cargo build --release --locked --offline -p enginehook --bin vint-native --features camera-bench`.
   The [camera feature](../../native/apps/enginehook/Cargo.toml#L102) is for measurements only. Leave telemetry off.
   Stage the runner with the matching release DLLs, D3D12 folder and `pipelines.list`. Copy the VIrage 1.0.0
   library to [`mods/VIrage.asi`](../../native/apps/enginehook/src/camera_bench.rs#L24) and copy its complete
   `tracks` directory to `mods/virage-track`. Check file hashes against VIrage’s manifest.
2. Point `ENGINEHOOK_HOME`, `ENGINEHOOK_CONFIG` and `ENGINEHOOK_CACHE_DIR` at private data, configuration and cache paths.
   Set `ENGINEHOOK_GAME_DIR` to the game directory and `ENGINEHOOK_FULLSCREEN=1`. Keep the live saves and settings out of the run.
   Use a fresh `enginehook-settings.ini` starting with `defaults = 2` and [`vint_profile = series-x`](../../native/crates/enginehook-settings/src/file.rs#L306).
   Setting only `console_profile` records a name. [Applying the preset](../../native/crates/enginehook-settings/src/profiles.rs#L168)
   sets the graphics rows and leaves the resolution and cap separate. Remove any stale per-row overrides.
3. Use Direct storage, `internal_resolution = 1080p`, 16:9, `upscaler = fsr` and `render_scale = 100`,
   matching [the launcher’s Native AA choice](../../launcher/FullRendererSettings.cs#L69).
   [Tile alignment](../../native/crates/enginehook-settings/src/model.rs#L497) sets the input to 1920 × 1072.
   Select `frame_pacing = enginehook`, `fps_cap = uncapped`, tearing allowed, Anti-Lag on, 16× filtering and SDR.
   Turn off frame generation, Ray Regeneration, temporal masks and the performance overlay. Leave sharpening at its default.
4. Prepare a private copy of the Direct cache with `vint-native.exe prewarm <game-exe>`. For this measurement the
   [preparation worker](../../native/apps/enginehook/src/prewarm.rs) reached 79,601 of 79,601 reported pipeline entries.
   Start each run from a separate copy of this same prepared cache. The driver cache persists across launches.
   Each pass has its own unmeasured warm-up. Each new game process still has to populate its streaming caches.
5. Use the [Play interface](../../native/apps/enginehook/src/main.rs#L192) with
   `vint-native.exe play <game-exe> --no-mods -- -skipToIIS`. Set the following in the private process environment.
   Use separate writable paths for each run.

   | Variable | Value |
   |---|---|
   | `VIRAGE_ROUTE` | `virage-track/virage-reference.toml` |
   | `VIRAGE_AUTO`, `VIRAGE_EXIT`, `VIRAGE_RUNS` | `1` |
   | `VIRAGE_WARMUP_RUNS` | `0` |
   | `VIRAGE_OVERLAY` | `off` |
   | `VIRAGE_SERIES_DIR` | Absolute path to the run’s results folder |
   | `BENCHMARK_RUN_DIR`, `BENCHMARK_METRICS_DIR` | Run folder and its metrics subfolder |
   | `BENCHMARK_GAME_EXE` | Original game executable |

6. Require a successful camera handoff and exit, all seven passes in order, a matching track digest and a valid
   report for every pass. Check the frame generation detector, effective settings, actual FSR dispatch dimensions,
   CSV hashes, frame indices and counts. Retain incomplete attempts separately.

## Calculating results

VIrage times the game's own frames. Display presentation timing can differ. For each pass, read the positive, finite
`dt_ms` values in its CSV and check the count against the pass report. For each section, pool the same pass from both runs. For the whole track, pool all seven passes from both runs
before computing any statistic. Averaging the section lows would give short, smooth sections too much weight.

- **Average FPS** divides the frame count by the sum of measured durations in seconds.
- **1% low FPS** measures throughput over the slowest 1% of frames. Sort intervals longest first, take the first
  `ceil(frame count / 100)` and divide 1,000 by their mean duration in milliseconds. This matches VIrage's
  `low_1pct_avg_fps` and [VINT's 1% low calculation](https://github.com/vint-vi/vint/blob/7365323908c7825bd25bdf99df538e3d5c5ad1474b15e5801b888e90d20946e5/tools/route_report.py#L51). The reciprocal of the 99th
  percentile measures a different quantity.
- **Frames at 60+ FPS** is the share of game frames that take at most `1000 / 60` ms each.
- **Frames at 30+ FPS** in the earlier tables is the percentage of frames that take at most `1000 / 30` ms. This is the complement of
  [VINT's over-budget percentage](https://github.com/vint-vi/vint/blob/7365323908c7825bd25bdf99df538e3d5c5ad1474b15e5801b888e90d20946e5/tools/route_report.py#L56). Count frames, giving each the same weight.
  A 30 FPS target provides a common reference even when the benchmark runs uncapped.

Round the final FPS and percentage figures to one decimal place. Report p95 frame times to two decimal places.

## Direct results

On 1 January 2027 we measured the Direct renderer from **VINT 2027.01.01.2**, source revision
[`dbe16adc`](https://github.com/vint-vi/vint/commit/dbe16adc41978a7a3e2d9ad8d4b6f13f8e41bbe418d991e550eaeb349acd7c4f).
The [release packager](../../tools/package_vint.py) excludes the VIrage camera interface.
The only extra build feature was `camera-bench`. The benchmark used the installed
runtime DLLs and pipeline list. The launcher’s city benchmark and the VIrage reference track follow different routes.

| Reference run | Game frames | Measured seconds | Average FPS | 1% low FPS | p95 frame time | Frames at 60+ FPS |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 40,524 | 623.03 | 65.0 | 38.9 | 21.70 ms | 66.7% |
| 2 | 40,170 | 623.05 | 64.5 | 38.8 | 21.77 ms | 65.1% |
| Pooled | 80,694 | 1,246.08 | 64.8 | 38.8 | 21.75 ms | 65.9% |

The [README](../../README.md) groups frames by section across both runs.
The p95 interval is the value at rank `ceil(0.95 × frame count)` in ascending order.

**Workload.** Each run followed the same seven camera passes at noon and at night, including both fast drives.
VIrage disabled depth of field. The native settings log confirmed Xbox Series X, Direct storage, EngineHook pacing,
uncapped frame rate, Anti-Lag on, SDR, the game’s denoisers, frame generation off and Ray Regeneration off.
The FSR 4.1.2 FP8 dispatch read 1920 × 1072 and wrote 1920 × 1080 at 100% scale. The final borderless presentation
used the 2560 × 1440 desktop. The game UI uses a separate plane.

**Test PC.** Ryzen 9 5950X (16 cores, 32 threads), Radeon RX 9070 XT 16 GB, 32 GB DDR4-3600,
Windows 11 build 26100 and AMD graphics driver 32.0.32031.5009.

**Checks and limits.** VIrage 1.0.0 could not read the Direct renderer’s settings.
We verified both launches through VINT’s effective settings, frame-cap, presentation and FSR dispatch logs.
All 14 pass reports were valid, with matching CSV digests, sequential frame indices and no detected frame generation.
VIrage flagged elevated background VRAM use (2.4 GiB of 15.8 GiB) on the first Abismo Key pass. We kept that pass.
There were no failed attempts or reported streaming pauses. All 80,694 game frames took 33⅓ ms or less and
53,202 took 16⅔ ms or less. Neither run logged a driver compile during play.
The VINT performance overlay and detailed profiling were off. These results include streaming during the route.
The older renderer results below use different graphics and pacing choices, so the difference cannot be attributed to the renderer alone.

**Evidence.** SHA-256 for each timing set covers the unmodified `run_01.csv` files joined in pass order, including
the headers and line endings. The binary hashes distinguish the measuring build from the installed program.

| Item | SHA-256 |
|---|---|
| Installed native runner | `2a02d6d15b1a68ed0bc83954643e10b39642c15d395b661110d0146b4f4c5db1` |
| Private native runner | `2bbdedfd7e58135a37efc71b3b3c1693f17bf2b4633b4b95d574f3fa57b5df6f` |
| VIrage 1.0.0 library | `70644999ea08a82e110d578723323bcf7d325e634f3cecf2442ed403fce771fe` |
| Reference track including zones | `8bb86e64be52d571f7046cf4dd6a2768a941fc51b1c5cd8e7c871d387b84d2e4` |
| Run 1 timing CSVs | `1e63a98d09769610c4f5b6a5cec2f7a361558d24dd15c96ec7e63cda9997155a` |
| Run 2 timing CSVs | `d68ea0eebb24cc5316563f93767e49cc4325a10dc86966e67792d825f1f03188` |

## Standard renderer results

The following runs were recorded on 29 December 2026, once per configuration. All used PS5 Pro settings, Smooth+ pacing,
no FPS cap, frame generation off, Smooth pipeline compilation, SDR and the game's denoisers. Vignette and the AMD compatibility
fix were enabled. VIrage disabled depth of field. The release builds used profile data recorded on this track.
The 1080p and 1440p runs predate the ray tracing fix in 2026.12.29.4.

### 1080p with FSR Native AA

Build 2026.12.29.3 rendered at 1920 × 1072.

| Section | Average FPS | 1% low FPS | Frames at 30+ FPS |
|---|---:|---:|---:|
| Abismo Key road | 61.4 | 38.0 | 100.0% |
| Vice City downtown | 44.9 | 28.8 | 99.3% |
| Atlantic coast | 51.0 | 33.3 | 99.9% |
| Port Gellhorn road | 44.1 | 28.7 | 99.1% |
| Jason's house | 45.3 | 29.1 | 99.4% |
| Fast drive, 150 km/h | 37.3 | 26.2 | 95.6% |
| Fast drive, 220 km/h | 36.4 | 24.5 | 89.1% |
| **Whole track** | **42.6** | **26.2** | **96.4%** |

### 1440p with FSR Quality

Build 2026.12.29.3 rendered at 1712 × 960.

| Section | Average FPS | 1% low FPS | Frames at 30+ FPS |
|---|---:|---:|---:|
| Abismo Key road | 60.3 | 38.0 | 100.0% |
| Vice City downtown | 44.2 | 29.4 | 99.5% |
| Atlantic coast | 50.6 | 33.1 | 99.9% |
| Port Gellhorn road | 43.6 | 29.1 | 99.4% |
| Jason's house | 45.0 | 29.1 | 99.1% |
| Fast drive, 150 km/h | 35.9 | 22.3 | 90.4% |
| Fast drive, 220 km/h | 34.2 | 21.2 | 80.0% |
| **Whole track** | **41.4** | **23.0** | **93.4%** |

### 4K with FSR Balanced

Build 2026.12.29.4 rendered at 2256 × 1264.

| Section | Average FPS | 1% low FPS | Frames at 30+ FPS |
|---|---:|---:|---:|
| Abismo Key road | 45.5 | 39.8 | 100.0% |
| Vice City downtown | 35.6 | 27.7 | 98.7% |
| Atlantic coast | 38.7 | 33.1 | 99.9% |
| Port Gellhorn road | 39.5 | 34.2 | 100.0% |
| Jason's house | 37.8 | 31.7 | 100.0% |
| Fast drive, 150 km/h | 31.9 | 21.9 | 64.6% |
| Fast drive, 220 km/h | 30.9 | 20.6 | 60.3% |
| **Whole track** | **35.0** | **22.0** | **81.3%** |

### Test PC on 29 December 2026

| Component | Configuration |
|---|---|
| CPU | AMD Ryzen 9 5950X, PBO Enhanced Mode 4, Noctua NH-D15 G2 |
| GPU | PowerColor Hellhound Radeon RX 9070 XT 16 GB, stock clocks, voltage and fan curve |
| Memory | 2 × 16 GB DDR4-3600, dual channel |
| Motherboard | B450, so the GPU and SSD run at PCIe Gen3 |
| Storage | SiliconPower 2 TB NVMe SSD |
| Firmware | Resizable BAR and Above 4G Decoding on |
| Software | Windows 11 IoT Enterprise LTSC (26100), AMD driver 26.12.1 (32.0.32031.5009) |
