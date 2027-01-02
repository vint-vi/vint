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

## Performance

**1920 × 1080 · Xbox Series X profile · FSR 4 Native AA**

We tested VINT **2027.01.01.2** on the full [VIrage reference track](https://github.com/VIrage-bench/VIrage) twice on 1 January 2027.
Both runs used Direct mode, EngineHook pacing, an uncapped frame rate and SDR. Frame generation and Ray Regeneration were off.
We enabled VIrage’s camera interface in a private build of the release source.

| Section | Average FPS | 1% low FPS | Frames at 60+ FPS |
|---|---:|---:|---:|
| Abismo Key road | 95.6 | 52.4 | 99.0% |
| Vice City downtown | 62.1 | 47.4 | 72.8% |
| Atlantic coast | 78.8 | 63.1 | 99.8% |
| Port Gellhorn road | 70.3 | 55.8 | 97.8% |
| Jason’s house | 72.0 | 49.1 | 95.7% |
| Fast drive, 150 km/h | 56.7 | 39.2 | 36.8% |
| Fast drive, 220 km/h | 54.1 | 36.0 | 33.1% |
| **Whole track** | **64.8** | **38.8** | **65.9%** |

**Test PC** — Ryzen 9 5950X, Radeon RX 9070 XT 16 GB, 32 GB DDR4-3600, Windows 11 and AMD driver 32.0.32031.5009.
VINT rendered at 1920 × 1072 after tile alignment. FSR produced a 1920 × 1080 image, which the borderless window scaled to a 2560 × 1440 desktop.

We pooled game frame times from both runs. **1% low** is the frame rate over the slowest 1% of frames.
**Frames at 60+ FPS** is the share that took 16⅔ ms or less. All 80,694 measured frames finished within the 33⅓ ms budget for 30 FPS.
The whole-track row includes all seven sections, so longer drives carry more weight.

### Why 1080p and Xbox Series X?

In the November 2026 [Steam Hardware Survey for Windows](https://store.steampowered.com/hwsurvey/?platform=pc&l=english),
1080p was the most common primary display resolution (51.56%). Among the 17 supported desktop Radeon models we counted,
the median GPU had 54 compute units after weighting each model by its survey share. The nearest console was
[Xbox Series X](https://www.xbox.com/en-US/consoles/xbox-series-x) with 52.

Compute units vary across GPU generations. The survey guides the settings, and the results describe the test PC above.
See the [selection method](docs/engineering/virage.md#choosing-the-graphics-profile),
[run details and limitations](docs/engineering/virage.md#direct-results) and [earlier renderer results](docs/engineering/virage.md#standard-renderer-results).

## Known Issues

- Potential failure to start on 8GB GPUs
- Large performance delta between city & elsewhere (confidently CPU-bound)
- Occasional & infrequent texture and geometry pop-in
- FSR Frame Generation drops frames, fix should be out soon and add ~3% more presented frames
- VISE ASI plugins may prevent the game from starting

## Recommended Configuration

I recommend starting with the **Direct** storage mode, as this should give the best performance-to-storage ratio, in my testing the difference between this and **Full** is ~2 FPS.

The **PS5 Pro** graphical preset will give you the best visuals-to-vram ratio at the moment, I recommend starting here, and lowering to **Xbox Series X**, then **Series S**, in that order, if performance suffers.

I would strongly consider using at-most **FSR Ultra Quality**, **Native AA** will look the best, but it is honestly negligible between that and **Ultra Quality**, so you may as well take the free performance.

## Currently Untested Features

Since VINT has, and still is, largely been a personal project, some things are untested. Absolutely feel free to try these features, and contact me on Fluxer `vint#4754` if you encounter issues.

- VISE ASI plugins
- 8GB VRAM GPUs, or lower
- Selective storage mode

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
