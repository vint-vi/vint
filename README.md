<h1><img src="assets/vint-wordmark.png" width="300" alt="VINT"></h1>

An Xbox Series compatibility layer for Windows, for AMD Radeon cards only (RX 6000 and newer).
It offers FSR upscaling, FSR Frame Generation and FSR Ray Regeneration. XeSS Frame Generation is optional.

New installations from the [full ZIP](https://github.com/vint-vi/vint/releases/latest) start with the [full renderer](docs/engineering/full-renderer.md) in **Direct** mode. It reads the original game archives as you play. Keep the game installed. The standard ZIP starts with the standard renderer. Both renderers share your saves.

The full renderer offers experimental FSR 4 upscaling with 2× frame generation, temporal masks, Ray Regeneration and Beer. HDR10 uses the same tone mapper and brightness controls for original and generated frames. Enable HDR in Windows before starting. The bundled VISE and Kerosene menus are experimental on this renderer.

The [engineering guide](docs/engineering/README.md) covers the source map, profiling counters and five-step performance investigation.
See [release instructions](docs/engineering/releases.md) for pinned dependencies and release tags.
The full ZIP includes the [separately built EngineHook runtime](docs/engineering/runtime.md#package-the-full-renderer-separately).

## Performance

Standard renderer results over [VIrage](https://github.com/VIrage-bench/VIrage)'s full reference track, about 10 minutes
of measured flight. One complete run for each configuration, on the build named under its table.

### 1440p, FSR Quality

| Section | Average FPS | Frame time variance (ms²) | Average VRAM (GiB) |
|---|---:|---:|---:|
| Abismo Key road | 60.3 | 2.2 | 7.7 |
| Vice City downtown | 44.2 | 3.7 | 9.5 |
| Atlantic coast | 50.6 | 2.8 | 9.7 |
| Port Gellhorn road | 43.6 | 3.1 | 9.6 |
| Jason's house | 45.0 | 6.8 | 9.9 |
| Fast drive, 150 km/h | 35.9 | 20.9 | 10.2 |
| Fast drive, 220 km/h | 34.2 | 28.2 | 10.6 |
| **Whole track** | **41.4** | **32.9** | **9.9** |

Measured on 2026.12.29.3, before the ray tracing fix in 2026.12.29.4, on 29 December 2026.

### 1080p, FSR Native AA

| Section | Average FPS | Frame time variance (ms²) | Average VRAM (GiB) |
|---|---:|---:|---:|
| Abismo Key road | 61.4 | 2.5 | 7.7 |
| Vice City downtown | 44.9 | 4.5 | 9.6 |
| Atlantic coast | 51.0 | 3.1 | 9.9 |
| Port Gellhorn road | 44.1 | 3.3 | 9.8 |
| Jason's house | 45.3 | 7.0 | 10.0 |
| Fast drive, 150 km/h | 37.3 | 14.9 | 10.3 |
| Fast drive, 220 km/h | 36.4 | 23.2 | 10.7 |
| **Whole track** | **42.6** | **26.3** | **10.0** |

Measured on 2026.12.29.3, before the ray tracing fix in 2026.12.29.4, on 29 December 2026.

### 4K, FSR Balanced

| Section | Average FPS | Frame time variance (ms²) | Average VRAM (GiB) |
|---|---:|---:|---:|
| Abismo Key road | 45.5 | 0.7 | 8.5 |
| Vice City downtown | 35.6 | 4.2 | 10.5 |
| Atlantic coast | 38.7 | 2.8 | 10.8 |
| Port Gellhorn road | 39.5 | 1.5 | 10.6 |
| Jason's house | 37.8 | 4.1 | 10.9 |
| Fast drive, 150 km/h | 31.9 | 26.7 | 11.1 |
| Fast drive, 220 km/h | 30.9 | 34.2 | 11.6 |
| **Whole track** | **35.0** | **28.8** | **10.8** |

Measured on 2026.12.29.4, on 29 December 2026.

### How this was measured

- **Whole track:** calculated from every frame and memory sample of the track, not by averaging the rows. Its variance also includes the differences between sections.
- **Variance:** the mean squared difference from the average frame time. VIrage times the game's own frames, not when they reach the screen.
- **VRAM:** the graphics memory used by the game and VINT, sampled every 0.5 seconds.
- **Settings:** PS5 Pro profile, no FPS cap, Smooth+ frame pacing, frame generation off, Smooth pipeline compilation, SDR and the game's own denoisers. New installs start with a 60 FPS cap and Smooth pacing instead.
- **Changes from the profile:** the FSR preset (the profile uses Balanced) and vignette on. The AMD compatibility fix was on. By default it applies only to RDNA 2 cards. VIrage turns depth of field off while it measures.
- **Render size:** 1712 × 960 at 1440p, 1920 × 1072 at 1080p and 2256 × 1264 at 4K, after the game's own rounding.
- **Build:** the release is compiled with a profile recorded on this same track.

| Test PC | |
|---|---|
| CPU | AMD Ryzen 9 5950X, PBO Enhanced Mode 4, Noctua NH-D15 G2 |
| GPU | PowerColor Hellhound Radeon RX 9070 XT 16 GB, stock clocks, voltage and fan curve |
| Memory | 2 × 16 GB DDR4-3600, dual channel |
| Motherboard | B450, so the GPU and SSD run at PCIe Gen3 |
| Storage | SiliconPower 2 TB NVMe SSD |
| Firmware | Resizable BAR and Above 4G Decoding on |
| Software | Windows 11 IoT Enterprise LTSC (26100), AMD driver 26.12.1 (32.0.32031.5009) |

### Recommended starting point

Start with the defaults: **Smooth** pacing and the **60 FPS cap**. The cap counts generated frames, so 2×
frame generation gives 30 real frames per second. At 3× and 4× it leaves 20 and 15, so raise the cap for those.
The launcher's recommended settings use a 40 FPS cap on CPUs with fewer than 12 threads. Starting `vint.exe`
directly does not set the cap. Try Smooth+ if you prefer to play without one.

### Known issues

We have seen occasional graphics card hangs in ordinary play on earlier builds. They may share the cause fixed in
this release, but we have not confirmed that.

The graphics card can also reset while the game is still loading, which closes the game. This happened in one of our
three benchmark starts of 2026.12.29.4, all at 4K with FSR Balanced, and we have seen it on earlier builds too. We do
not know the cause. Starting the game again worked.

## Playing a packaged build

Extract `vint-v<version>-full.zip` from [VINT releases](https://github.com/vint-vi/vint/releases/latest)
into a new writable folder outside the source tree. It includes both renderers and CPU training.

For a smaller install, extract `vint-v<version>.zip` instead. To add the full renderer later,
extract the matching `vint-v<version>-native.zip` into **the same folder** as the launcher.
Leave `vint-native.exe` and its DLLs together in `bin/native/`.

Run `vint-launcher.exe` or `Vint Launcher.cmd` and select the game folder containing
`MicrosoftGame.Config`. Keep the launcher beside `bin`. A fresh extraction has its own
`data` folder. Back up existing saves before migrating any data.

**Tools → VINT updates** controls the automatic startup check. The launcher
updates the package from public GitHub releases, including any installed
EngineHook runtime and training sources. Reopen VINT after an update.
You can play offline. See [how updates are verified](docs/engineering/releases.md#package-updates).

For the full renderer, open **Full renderer** and make sure **Use the full renderer** is on.
Under **Preparation and storage**, choose a cache folder and **Conversion mode**.
Select **Check**, then **Prepare** or **Resume** if needed. Select **Play game** when ready.
Turn off **Use the full renderer** to play with the standard renderer. Updates keep your
renderer and storage choices, even if you stay on the standard renderer.

| Conversion mode | Free space for setup | What it does |
|---|---:|---|
| **Direct** | 6 GiB | Builds a small index and reads the original archives during play. |
| **Full** | 190 GiB | Converts textures, geometry and CPU data before play. |
| **Selective** | 150 GiB | Converts textures and geometry, then reads CPU data from the game archives during play. |

Our Direct setup used about 0.84 GiB, plus a separate graphics driver cache. Direct can use more CPU
time and run at lower frame rates than Full conversion. Switching modes keeps earlier conversions.
In Direct mode, **Clear & rebuild** only rebuilds Direct data. After a successful Direct session,
the launcher may offer **Remove old files**. Removing converted data requires confirmation.

For the experimental full renderer menus, turn on **Mods → VISE loader**. **Insert**
opens VISE 1.2.2. Enable **Kerosene menu** for **F7** to open Kerosene 0.15.0-alpha.
Use the bundled versions of both menus. Enable **Custom VISE plugins and scripts**
to include trusted ASI plugins and Luau scripts from Mods. With either menu enabled, the extra in-game Graphics tab is
hidden. Press **F10** for graphics settings.

For the tested RX 9070 XT picture settings, choose **2560 × 1440**, **FSR 4.1**,
**Quality** and **frame generation off**. F10 opens Picture in game. Overview,
Display and F10 share one **FSR preset**. Native AA renders at full resolution.
Optional [FSR Frame Generation](docs/engineering/frame-generation.md) has its
own version selector. F10 shows the active provider.

Ray Regeneration is optional and off by default. Auto covers eligible opaque and glass reflections.
Water is experimental and can look softer or darker. Shadows keep the game denoiser.
Scene TAA controls half-resolution scene history and leaves FSR temporal processing active.

**Smooth** is the default pipeline mode. Both modes [learn from gameplay](docs/engineering/pipeline-counts.md)
and prepare previously used pipelines at startup. New states can still cause a hitch.
Complete waits for missing pipelines. Smooth can defer some draws until they are ready.

## Building from source

VINT is a development fork of [Jaxe](https://git.gtahub.st/MrEikka/jaxe). Build the CLI with
`cargo build --locked --release -p vint`, build the desktop launcher with
`./tools/build-launcher.ps1` and check `target/release/vint.exe --help`.
See the [launcher](docs/engineering/launcher.md), [Picture controls](docs/engineering/picture-menu.md)
and [Ray Regeneration checks](docs/engineering/ray-regeneration.md).
The first launch builds shaders and pipelines. See [runtime setup](docs/engineering/runtime.md).
On this Radeon test machine, changing the executable name triggered a [cold driver cache](docs/engineering/lighting.md)
even though the previous pipeline files were available. Allow for a warmup before comparing performance.
The [standard benchmark](docs/engineering/capture.md) needs a separate save copy in `bench/save`.
Direct runs its own city route without a player save. Compare results only within the same benchmark.
See the [indoor frame budget](docs/engineering/indoor.md) for the RX 9070 XT results and optional upload and CPU placement settings for the launcher.

Use `vint.ini` for launcher choices, `VINT_*` for switches and `vint-*` for the internal crates.
For an existing installation, set **Cache folder** to the folder that already contains `pipelines`.
Keep game and save folders separate from source. See the [cache and build map](docs/engineering/runtime.md).

## Record a performance problem

Use **F10 → HUD** or **Shift+F9** to start and stop. Press **Ctrl+F9** after a hitch.
**System → Performance captures** opens the folder. See the [play session guide](docs/engineering/gameplay.md)
for markers, partial captures and analysis.

No game files are included. VINT is licensed under the GNU General Public License v3.0 or later
(see [LICENSE](LICENSE)). The [EngineHook 3.2.0 build](native/UPSTREAM.md) includes GPL v3-only
files and is distributed under GPL v3. Bundled third-party components keep their own licences.
See `bin/fsr`, `bin/licenses` and `bin/native/licenses` for component notices.
