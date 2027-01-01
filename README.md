<h1><img src="assets/vint-wordmark.png" width="300" alt="VINT"></h1>

An Xbox Series compatibility layer for Windows, for AMD Radeon cards only (RX 6000 and newer).
It offers FSR 4 upscaling, FSR Frame Generation and FSR Ray Regeneration.

VINT reads the original game archives as you play, so keep the game installed. You need a processor with AVX2
and Resizable BAR turned on. HDR10 uses the same tone mapper and brightness controls for original and generated
frames. Enable HDR in Windows before starting. Ray Regeneration, temporal masks and the bundled VISE and Kerosene
menus are experimental.

The [engineering guide](docs/engineering/README.md) covers the source map, builds, settings and checks.
See [release instructions](docs/engineering/releases.md) for pinned dependencies and release tags.
The renderer is [VINT's build of EngineHook](docs/engineering/full-renderer.md).
The results below are from VINT's first renderer, which has been removed. The current one has not run that track yet.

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
frame generation gives 30 real frames per second. Try Smooth+ if you prefer to play without one.

## Playing a packaged build

Extract `vint-v<version>-full.zip` from [VINT releases](https://github.com/vint-vi/vint/releases/latest)
into a new writable folder outside the source tree. Run `vint-launcher.exe` or `Vint Launcher.cmd` and select
the game folder containing `MicrosoftGame.Config`. Keep the launcher beside `bin`. A fresh extraction has its own
`data` folder. Back up existing saves before migrating any data.

### First launch

**Overview** checks your setup automatically. Choose **Prepare** the first time or **Resume** to
continue an interrupted job. Keep the original game installed. Once setup is ready, choose **Play**.
On later visits VINT remembers a matching setup and checks it again in the background. Play always
checks the files before starting the game.

Open **System → Storage** to choose a cache folder or change how VINT reads game files. All three
storage modes use the same renderer.

| Storage mode | Free space for setup | What it does |
|---|---:|---|
| **Direct** (default) | 6 GiB | Builds a small index and reads the original archives during play. |
| **Full** | 190 GiB | Converts textures, geometry and CPU data before play. |
| **Selective** | 150 GiB | Converts textures and geometry, then reads CPU data from the game archives during play. |

Our Direct setup used about 0.84 GiB, plus a separate graphics driver cache. Direct can use more CPU
time and run at lower frame rates than Full conversion. Switching modes keeps earlier conversions.
In Direct mode, **Clear & rebuild** only rebuilds Direct data. After a successful Direct session,
the launcher may offer **Remove old files**. Removing converted data requires confirmation.

### Launcher settings

Use **Ctrl+K** to find a setting by name. **More** opens extra controls within a group.
The five quick settings on **Overview** use the same values as their full pages.

- **Display** sets resolution, upscaling, frame pacing, frame generation and HDR.
- **Graphics** sets the console profile and detail levels. **Auto** follows the selected profile.
  **Use profile for all** clears individual detail overrides.
- **Picture** adjusts exposure, camera effects and weather.
- **Controls** sets input, first-person view, in-game panels, language and shortcuts.
- **Profiles** saves setups, loads ready-made choices and imports or exports settings.
- **System → Shaders** offers optional **Shader warmup** for effects the game has seen before.

<details>
<summary>See Overview, Graphics and System</summary>

![Overview with Play and quick settings](assets/launcher/overview.png)
![Graphics with console profile and quality levels](assets/launcher/graphics.png)
![System with setup status and storage choices](assets/launcher/system.png)

</details>

**Tools → VINT updates** controls the automatic startup check. The launcher updates the whole package from
public GitHub releases. Reopen VINT after an update. You can play offline.
See [how updates are verified](docs/engineering/releases.md#package-updates).

To use the experimental menus, turn on **Mods → VISE loader**. **Insert** opens VISE 1.2.2. Enable
**Kerosene menu** for **F7** to open Kerosene 0.15.0-alpha. Use the bundled versions of both. Enable
**Custom VISE plugins and scripts** to include trusted ASI plugins and Luau scripts from Mods.
**Direct data mods** pause while the VISE loader is on.

Press **F10** for settings in game and **F9** for the performance display. Overview, Display and F10 share one
**FSR preset**. Native AA targets the display resolution. A change in F10 carries over to the launcher
unless you edit that setting again.
Change the frame log key in **Controls → Panels in the game → More**.

VINT [learns from play](docs/engineering/pipeline-counts.md) which pipelines the game uses and prepares them at
the next start. New areas can still cause a hitch.

## Building from source

VINT is a development fork of [Jaxe](https://git.gtahub.st/MrEikka/jaxe). Build the renderer with
`python -B tools/build_native.py` and the desktop launcher with `./tools/build-launcher.ps1`.
See the [build and source map](docs/engineering/runtime.md) and the [launcher](docs/engineering/launcher.md).

Use `vint.ini` for launcher choices, `VINT_*` for switches and `vint-*` for the internal crates.
Keep game and save folders separate from source.

## Record a performance problem

Use the frame log key (**F6** by default) to start and stop recording. Find the recordings under **Tools → Frame logs**.
**Tools → City benchmark** flies a warm-up lap and a measured lap without using your saves. Compare only runs of this benchmark.

No game files are included. VINT is licensed under the GNU General Public License v3.0 or later
(see [LICENSE](LICENSE)). The renderer, built from [EngineHook 3.2.0](native/UPSTREAM.md), includes GPL v3-only
files and is distributed under GPL v3. Bundled third-party components keep their own licences.
See `bin/licenses` and `bin/native/licenses` for component notices.
