<h1><img src="vint-wordmark.svg" width="300" alt="VINT for Windows"></h1>

## Get started

1. Extract `vint-v<version>-full.zip` into a new writable folder outside the source checkout. It includes both renderers and CPU training. Fresh installs start with the full renderer in **Direct** mode.
2. Start **vint-launcher.exe** or **Vint Launcher.cmd**. Choose the game folder containing `MicrosoftGame.Config` and the executable. Keep the original game installed.
3. On **Full renderer → Preparation and storage**, choose a cache folder outside the game folder. Select **Check**, then **Prepare** or **Resume** if needed. You can browse other pages during preparation.
4. Select **Play game** when ready. Allow pipeline preparation to finish on first launch.

For a smaller install, extract `vint-v<version>.zip` instead and skip step 3. This starts with the standard renderer. To add the full renderer later, extract `vint-v<version>-native.zip` of the **same version** into the folder containing `vint-launcher.exe`. The archive creates `bin/native/` itself. Turn on **Full renderer → Use the full renderer** and follow step 3.

Turn off **Use the full renderer** to return to the standard renderer. Updates keep your renderer and storage choices. Both renderers share your VINT profile, setup and story saves. To restore different progress from an older full renderer, review **Recover earlier saves** before replacing any slots. VINT backs up your saves first.

## Full renderer storage

Choose **Conversion mode** under **Preparation and storage**. Allow the following free space for a new setup.

| Mode | Free space | What it does |
|---|---:|---|
| **Direct** | 6 GiB | Builds a small index, prepares shaders and known pipelines, and reads the original archives as you play. |
| **Full** | 190 GiB | Converts textures, geometry and CPU data before play. |
| **Selective** | 150 GiB | Converts textures and geometry, then reads CPU data from the game archives during play. |

Our Direct setup used about 0.84 GiB, plus a separate graphics driver cache. Direct and Selective may use more CPU time during play. Frame rates can be lower in Direct than with Full conversion.

Switching modes keeps existing files. In Direct mode, **Clear & rebuild** replaces only Direct data. In Full or Selective mode, it permanently removes converted files before starting over. After a successful Direct session, the launcher may offer **Remove old files** for earlier conversions. Confirm only if you no longer need those files. Switching back after removal requires preparation again.

**Check game files** is an optional read-only check of the original game archives. It can take time. For Full and Selective conversions, **Texture readers** defaults to 1. On an SSD, try 2 or 4 to overlap texture reads on the next Prepare or Resume. This experimental choice leaves already converted data in place. Higher values may slow other disk activity.

## Graphics and controls

On the RX 9070 XT, the tested settings were **2560 × 1440**, **FSR 4.1 Quality** and **frame generation off**. The frame limit is a cap. Native AA uses more GPU time.

The full renderer offers experimental FSR 4 upscaling with 2× frame generation, temporal masks, Ray Regeneration and Beer. HDR10 uses the same tone mapper and brightness controls for original and generated frames. Enable HDR in Windows before starting. The bundled [VISE and Kerosene menus](#optional-vise-mods) are experimental on the full renderer.

The **Full renderer** page also offers the console profiles and quality presets from F10. Choosing a console sets its starting graphics values. **All quality levels** changes the ordinary quality rows together and leaves the output size, FPS cap and advanced choices alone. A mix of levels shows Custom. F10 changes appear in the launcher after play. For the dark corners that appear while driving, turn off **Aiming and speed vignette** and restart the game.

Press **View + Y** (Create + Triangle) for F9. **View + Menu** (Create + Options) or **LB + RB + View** (L1 + R1 + Create) opens and closes F10.

Controller only blocks mouse and keyboard gameplay. F9, F10 and window shortcuts still work. Select PlayStation prompts if a controller remapper presents your pad as Xbox. During pipeline compilation, the bar shows completed jobs out of the work submitted so far. The total can rise as the game discovers more pipelines.

**Overview → Quick settings**, **Display** and search all edit the same choices. Find **Frame pacing** just below **FPS cap** on Overview. Both renderers offer Immediate, Smooth, Smooth+ and EngineHook. Smooth is the default. Auto follows the active profile. The summary explains when frame generation requires FSR. The window has square corners and keeps the native Windows frame and shadow.

**FPS cap** counts all displayed frames. Drag the slider or type a whole number from 1 to 1000. The default is 60. Enter 0 for Uncapped. Auto also uses 60. At 60 FPS with 2× generation, VINT targets 30 rendered frames and 30 generated frames per second, one picture every 16.67 ms. At 3× the same cap targets 20 rendered frames and 40 generated frames. Actual rates depend on the hardware and scene.

In **Borderless** mode, VINT fits larger same-aspect interface layers to the selected output. At 1440p the scene and interface are presented at 2560 × 1440 even when the game draws its interface at 4K. With the standard renderer on supported AMD systems, select **Borderless**, **Smooth** and **FSR 2×** before starting the game to use AMD's frame pacing. If you enable **AMD Anti-Lag 2**, the FSR swap chain tells the driver which pictures are generated. The desktop can stay at 240 Hz. Check the monitor's live refresh counter during play. Slow frames can cause repeated refreshes.

**Experiments → Runtime** holds the CPU, streaming and shader work that used to be split across Runtime V1 to V9. The recommended options are on. They have been tried on an RX 9070 XT, without a matched FPS comparison yet. If something looks wrong or runs worse, choose **All off** and restart the game. Installs that had chosen some of the old switches keep those choices.

**Experiments → FSR pacing reserve** is off by default. It also appears in **F10 → Experiments** and can be switched during play. With an FPS cap, Smooth pacing and the AMD FSR 2× swap chain, VINT can hold early frames for up to 4 ms to reduce uneven spacing. This may add input delay. Late frames go straight through. F10 shows whether the experiment is active. It cannot compensate for sustained slow rendering or guarantee a particular monitor refresh rate.

For troubleshooting, set `VINT_REFRESH_STATS=1` in advanced launch settings and look for `DXGI refresh counters` in the run log. To compare the previous behaviour, `VINT_FSR_SWAPCHAIN=0` restores manual frame generation scheduling and `VINT_SWAPCHAIN_OUTPUT=0` restores the largest layer's buffer size. Restart after changing either switch.

**Overview → Console profile** starts on **PS5 Pro**, which shares graphics settings across both renderers on the Series X device model. Some settings only exist on one renderer. The full renderer’s PS5 Pro texture limits are experimental and can cause instability. With the upscaling preset on Auto it uses Balanced. Installs that had this on Auto stay on Series X, which is what Auto used. On smaller cards, Series X also lowers some Auto detail settings. Explicit detail choices take priority. In **Controls**, choose PlayStation button icons independently and adjust DualSense triggers and feedback. Auto switches hints after 400 ms of input from another device. Adaptive triggers and ordinary rumble work over USB or Bluetooth. On the standard renderer, choose Map for one-finger panning and two-finger pinch zoom. On adds swipes and Split also distinguishes clicks.

**Direct → Controls → DualSense haptics** defaults to Auto, which keeps ordinary rumble. Select **On** to try audio haptics. A four-channel 48 kHz USB controller endpoint takes priority. Bluetooth is experimental and requires the native DualSense HID device to be visible to VINT. No additional driver is required. If feedback is missing, return to Auto and restart the game.

**Direct benchmark** uses your chosen exposure, overlay colours and frame generation provider override. It runs two city laps without using your saves. The launcher shows the result when both laps finish. Compare only Direct results. **F6** starts or stops a Direct frame log by default. Find the last 20 CSV files under Logs.

**Direct data mods** are experimental and off by default. Turn off VISE and use **Mods** to review trusted data folders or ZIPs under `native-data/mods`. Direct leaves loose DLL and ASI files alone. It does not load replacements for streamed models or textures.

**Display → HDR** follows Windows HDR on the game display. Start with Auto peak, 203 nits for both the scene and the interface. For the full renderer, choose Game, PhotopicDRT, Vanilla+, PsychoV or Neutral in the launcher before starting. Moving to a different HDR monitor requires restarting for its peak and primaries. The standard renderer also offers live previews in **F10 → Picture** with Left/Right. Press Enter to save or Esc to cancel. If the game started in SDR, enable Windows HDR and restart for native HDR detail.

**World → Dynamic weather** defaults to Seasonal. Choose Varied for Beer weather spells, or Off for the story schedule. Rain fix restores missing rain during wet free-roam weather. You can also toggle it in F10 → Picture.

Before Play, confirm the menu shortcuts with A or Cross. Cancel returns to the launcher. If you choose **Don’t show this again**, restore the reminder under **Controls → Show menu shortcuts before play**.

| Action | Xbox | DualSense | Keyboard |
| --- | --- | --- | --- |
| Settings | View + Menu | Create + Options | F10 |
| Cycle the performance display | View + Y | Create + Triangle | F9 |
| Switch between picture adjustment and play | Right stick click | R3 | F6 |

In the standard renderer’s Picture menu, select a setting to see the game behind it. Exposure, sharpening and HDR controls preview immediately. Confirm to save. Back cancels a preview and returns to the list when there are no pending changes. Switch settings with LB/RB or L1/R1.

**Controls → Background opacity** changes F9, the picture editor and status panels. The default is 80%. Choose a value below 100% to see through them and turn on Background blur to soften the scene behind the text. F9 cycles through compact, expanded and hidden. Expanded keeps the compact readings in place and adds details below. The gauges show CPU, GPU, system memory and video memory usage. Frame-time variance appears in ms² below FPS. Lower values mean more consistent frame spacing.

**Picture → Beer raw reflections** is experimental. Enable FSR Ray Regeneration with Auto, Opaque or All to use it. It leaves glass and water unchanged.

**Warm up pipelines** on Overview or in System → Shaders prepares the selected renderer’s recorded pipelines without launching the game. Each renderer learns its own list during play. If the list is empty, play once and run warmup again. You can repeat this after a driver change.

For the full renderer, finish setup in your chosen mode first. Warmup checks shaders and pipelines while keeping your prepared files. If an earlier build stopped at Pipelines with missing history, keep the same folder and conversion mode, then choose **Check → Resume** in the updated launcher.

**Pipeline compilation** defaults to Smooth. Both modes remember previously used pipelines and prepare them at startup. Smooth can defer some draws to reduce hitches. Complete waits for missing pipelines, which can pause the game. New areas, driver changes and damaged cache entries can still require work. Keep the same cache folder between releases.

The runner defaults to bounded graphics uploads, local upload staging on supported GPUs and separate job and recording workers on compatible CPUs. Existing advanced switches take precedence. Choose **Profiles → 1440p Quality** to apply the indoor test's picture settings. This leaves mods, folders and advanced switches alone.

## Updates

The desktop launcher checks [public GitHub releases](https://github.com/vint-vi/vint/releases/latest) in the background on startup. No sign-in is needed. **Tools → VINT updates** shows the result, turns automatic updates off and offers **Check and update**. To opt out before first launch, set `AutoUpdate=Off` in `vint.ini`. Play works offline. Starting a session during a download cancels the update.

Updates include the launcher, standard runner, shaders, supporting libraries and any installed full renderer or CPU training files. Standard-only installs stay standard-only. Your settings, mods, converted files, saves and pipeline cache stay in place. Reopen VINT to use the new launcher. Previous versions of changed files are kept under `backups`. If you modified a packaged file, restore the original before updating. Older runner-only launchers need one manual package refresh.

## Train VINT for your gameplay

In the desktop launcher open **Tools → Train VINT**. The full ZIP includes the training files. For a smaller install, download the `cpu-training` ZIP for your version from [VINT releases](https://github.com/vint-vi/vint/releases) and extract it into the VINT folder first. Use Python 3.11 or newer on PATH, Rust via rustup with the pinned LLVM tools, Visual Studio C++ Build Tools and the Windows SDK. Allow several GB of disk space and time for two builds. The first build may download dependencies.

1. Choose **Build and play**. The trainer uses a separate copy of your saves with mods off. Changes in that session do not carry over.
2. Reach the area you want to optimize. Press **Shift+F9**, play a typical route for a few minutes, press **Shift+F9** again and wait for the save message. Exit normally. Only the first recording is used.
3. After compilation choose **Install** to replace the runner. Use **Tools → Restore** to switch back. Restore the stock runner before applying a package update.

Earlier performance reports lack compiler counts. A personal build trains CPU code and cannot increase the GPU memory budget. Results vary. Profiles stay local. The trainer, private save copy, recordings and build cache are under `%LOCALAPPDATA%\vint\tune`. You can remove this folder after closing VINT and the launcher. The previous runner is stored separately in `bin`.

## Record a performance profile

1. Open **F10 → HUD → Start performance profile** and press Enter or A. On a controller, press View + Menu together, then choose HUD. Close F10 and play normally. **Shift+F9** also starts or stops a recording without opening the menu.
2. When a hitch happens, press **Ctrl+F9** or use **Add marker** on the HUD page. A marker after the hitch is fine. VINT keeps the preceding frames. The compact and full F9 panels show the recording timer and marker number. Recording also works with F9 hidden.
3. Choose **Stop and save profile** or press **Shift+F9** again. In the launcher choose **System → Performance captures → Open folder**. Give the analyst the corresponding `play-*.jsonl` file and a short description of what you saw near each marker.

Profiles stay in `logs\profiles` under the launcher folder. The recording contains frame timings, performance counters, rendering settings and numbered markers. It excludes screenshots, audio, keystrokes, file paths and save contents. Nothing is uploaded. Each file stops around 256 MiB. Older captures stay in place.

If the game freezes, leave it a few seconds if possible. A background writer records long gaps and sampled waits. After a crash or forced close, keep the unfinished file. Its last fraction of a second may be missing. A completely frozen process cannot write.

The optional offline reader needs Python 3.10 or later. From this folder run `python tools/play_profile.py` to summarize the latest file or add `--mark 1` to inspect the five seconds on either side of the first marker. The report separates game frames from generated presents and skips F10 and background intervals by default. Use `--include-background` for a focus problem. The recording itself needs no Python.

## Optional VISE mods

On either renderer, press **RB / R1 + D-pad Left** for VISE. New Kerosene installs use **LB / L1 + D-pad Down**. Press the two buttons together. Existing settings take priority. If both menus use the same shortcut, change Kerosene’s **Open / Close Menu** binding in its settings.

**Full renderer (experimental)**

1. In **Mods**, turn on **VISE loader**. Keep **VISE menu** enabled for **Insert**. Enable **Kerosene menu** if you also want **F7**. Close one menu before opening the other.
2. Choose **Play game**. Only the bundled VISE 1.2.2 and Kerosene 0.15.0-alpha versions are supported. If you installed a different Kerosene ZIP, disable that copy or restore the bundled version first.
3. With either menu enabled, use **F10** for graphics settings. The extra EngineHook Graphics tab stays hidden because it changes a function VISE checks at startup.

The full renderer keeps separate menu settings. Turn on **Custom VISE plugins and scripts** to include enabled ASI plugins and Luau scripts such as No Filter from Mods. Only enable trusted code. Script changes take effect on the next launch. To check No Filter, look for `nofilter:` in the latest `native-data/vise/custom-…/vise.log`. Loose file overrides still require the standard renderer.

**Standard renderer**

1. On the **Mods** page, switch **VISE loader** on. Choose **Play game**. This uses the verified local VISE 1.2.2 bundle. No separate installer or network connection is needed.
2. Press **Insert** in single player to open the VISE menu. **F10** still opens VINT picture settings. The **Mods** page adds ASI plugins (`bin/plugins`) and Luau scripts (`bin/scripts`), and switches each one on or off. Off moves the file to a `.disabled` folder beside it and never deletes it. ASI plugins are native code with your full Windows access, so only add ones you trust. File overrides go in `bin/mods`. VISE and the separate Mods folder loader are independent. Install each plugin in one place.
3. [No Filter](https://github.com/keiranross/nofilter) by keiranross starts with VISE. It neutralizes the vignette, gradient and colour tint. It leaves film grain and lens effects alone. Edit `bin/scripts/nofilter.luau` to change those choices. Switch **No Filter** off on the **Mods** page to disable just the script. Its vignette override can still apply when the F10 vignette setting is on. Check `bin/vise.log` for `nofilter:` messages.

4. [Kerosene](https://github.com/ACDevkit/Kerosene) by ACDevkit is a second menu, off by default. Switch **Kerosene menu** on and press **F7** in game to open it. It needs the VISE loader. Close one menu before you open the other. **Add ZIP** installs another version from a release ZIP. VINT copies only its plugin and data folder.

Switch **VISE loader** off before the next launch to disable the loader. Your plugin settings and scripts stay in place. The package includes the [original VISE archive](https://github.com/letilav0/VISE/releases/tag/v1.2.2) with Kerosene and their licences, the unmodified No Filter source in `vise-scripts` and its licence in `bin/licenses/NoFilter-GPL-3.0.txt`.

Keep older VISE installers separate. If a manual installer reports a missing checksum for `plugins/hello.asi`, use a fresh extraction and keep your own files outside the installer source. The upstream installer predates the VINT name. For manual setup, the runner directory is `bin` beside `vint.exe`. VINT's built-in setup avoids the duplicate keyboard plugin and example scripts.

## Picture

Press **F10** in game and choose **Picture**. Press Enter to edit, use the arrow keys to choose a value, then Enter to apply or Esc to cancel. Default follows the startup choice.

- **FSR preset** controls the input resolution. Choose Native AA, Ultra Quality, Quality, Balanced, Performance or Ultra Performance. Auto uses Native AA at 1080p, Quality at 1440p and Performance at 4K. At 1440p, Ultra Quality uses 1968 × 1104, Quality uses 1712 × 960 and Native AA uses 2560 × 1440.
- **Frame-rate cap** uses the same displayed FPS as the launcher. While editing, use Left and Right for presets or Up and Down for one FPS at a time.
- **Frame generation** on the full renderer requires FSR 4 upscaling. Select FSR 2×. Direct tries FSR 4 then 3.1 for generation and shows the active version in F9. Earlier version-specific choices now select automatic generation. The standard renderer allows generation independently of upscaling. Extra displayed frames are counted separately in recordings.
- Ray Regeneration is experimental and starts off. The launcher’s Auto scope covers eligible opaque and glass reflections. The first live enable can pause briefly. The menu shows the bound surfaces or the game denoiser.
- Choosing Water or All opts into experimental water reflections that can look softer or darker. Shadows and transmission keep the original rendering.
- Scene TAA controls the game's half-resolution scene history. FSR still smooths edges, including in Native AA. Depth of field can only change a scene where the camera is applying blur. Motion blur, fog and low input resolution can also soften distant detail. Heat haze covers the above-water effect.

On 16 GB graphics cards, VINT shares render memory by default to reduce VRAM use. If grass or water edges show a coloured tint at night, open **Tools → Advanced switches → Render memory sharing → Review** and disable sharing. The change takes effect on the next launch. Use Review again to restore sharing.

## Files

Keep `bin/fsr`, `bin/D3D12` and `bin/shader-replace` together with the runner. This archive contains no game files, saves or compiled pipeline cache. The launcher uses local `data` for saves and can reuse an existing cache. Keep a separate backup before copying saves between installations. The desktop launcher reads `vint.ini`. Set the cache folder to the one containing `pipelines` to reuse an existing cache. Use the `VINT_` prefix in Advanced switches.

The standard archive includes file checksums in `SHA256SUMS.txt`, the project licence in `LICENSE`, and component notices in `bin/licenses` and `bin/fsr`. The full ZIP and the separate native archive include the full renderer's `version.txt`, `SHA256SUMS.txt` and `licenses/` under `bin/native/`. The EngineHook build is distributed under GPL version 3.
