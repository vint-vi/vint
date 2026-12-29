<h1><img src="release/vint-wordmark.svg" width="300" alt="VINT"></h1>

An Xbox Series compatibility layer for Windows, for AMD Radeon cards only (RX 6000 and newer).
It offers FSR upscaling, FSR Frame Generation and FSR Ray Regeneration. XeSS Frame Generation is optional.

See the [engineering guide](docs/engineering/README.md) for the source map, profiling counters and five-step performance investigation.

The [Windows workflow](.github/workflows/windows.yml) checks changes to main and prepares the
ZIP and standalone runner. See [release instructions](docs/engineering/releases.md) for pinned
dependencies and release tags.

## Playing a packaged build

Download the full ZIP from [VINT releases](https://github.com/vint-vi/vint/releases/latest).
Extract it into a new writable folder outside the source tree. Run
`vint-launcher.exe` or `Vint Launcher.cmd` and select the game folder containing
`MicrosoftGame.Config`. Keep the launcher beside `bin`. A fresh extraction has its own
`data` folder. Back up existing saves before migrating any data.

**Tools → Runner updates** controls the automatic startup check. It uses public
GitHub releases without a sign-in and replaces only `bin\vint.exe`. You can play
offline. Use a complete ZIP for launcher, shader or DLL changes.
See [how updates are verified](docs/engineering/releases.md).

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
`cargo build --locked --release -p vint`, build the native launcher with
`./tools/build-launcher.ps1` and check `target/release/vint.exe --help`.
See the [launcher](docs/engineering/launcher.md), [Picture controls](docs/engineering/picture-menu.md)
and [Ray Regeneration checks](docs/engineering/ray-regeneration.md).
The first launch builds shaders and pipelines. See [runtime setup](docs/engineering/runtime.md).
On this Radeon test machine, changing the executable name triggered a [cold driver cache](docs/engineering/lighting.md)
even though the previous pipeline files were available. Allow for a warmup before comparing performance.
The optional [benchmark](docs/engineering/capture.md) needs a separate save copy in `bench/save`.
See the [indoor frame budget](docs/engineering/indoor.md) for the RX 9070 XT results and optional upload and CPU placement settings for the launcher.

Use `vint.ini` for launcher choices, `VINT_*` for switches and `vint-*` for the internal crates.
For an existing installation, set **Cache folder** to the folder that already contains `pipelines`.
Keep game and save folders separate from source. See the [cache and build map](docs/engineering/runtime.md).

## Record a performance problem

Use **F10 → HUD** or **Shift+F9** to start and stop. Press **Ctrl+F9** after a hitch.
**Tools → Performance captures** opens the folder. See the [play session guide](docs/engineering/gameplay.md)
for markers, partial captures and analysis.

No game files are included. Licensed under the GNU General Public License v3.0 or later (see LICENSE); a modified
version of GPL-3.0 code. Bundled third-party parts keep their own licences.
See `bin/fsr` and `bin/licenses` for the AMD, Microsoft, SDL, Kumbh Sans and font renderer notices.
