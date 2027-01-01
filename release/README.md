<h1><img src="vint-wordmark.svg" width="300" alt="VINT for Windows"></h1>

## Get started

1. Extract `vint-v<version>-full.zip` into a new writable folder outside the source checkout.
2. Start **vint-launcher.exe** or **Vint Launcher.cmd**. Choose the game folder containing `MicrosoftGame.Config` and the executable. Keep the original game installed.
3. On **Renderer → Preparation and storage**, choose a cache folder outside the game folder. Select **Check**, then **Prepare** or **Resume** if needed. You can browse other pages during preparation.
4. Select **Play game** when ready. Allow pipeline preparation to finish on first launch.

You need an AMD Radeon RX 6000 or newer, a processor with AVX2, and Resizable BAR and Above 4G Decoding turned on in the firmware. Check explains what is missing.

**Coming from an earlier VINT.** The standard renderer has been removed, and VINT now always uses the Direct renderer. Your saves stay where they are and are backed up before you play. Most settings carry over. If you used the standard renderer, you need to run step 3 once. **System** can remove the old shader cache. If you have progress from an early full renderer build, review **Recover earlier saves** before replacing any slots.

## Storage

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

Native AA uses more GPU time than the other FSR presets. The frame limit is a cap.

VINT offers experimental FSR 4 upscaling with 2× frame generation, temporal masks, Ray Regeneration and Beer. HDR10 uses the same tone mapper and brightness controls for original and generated frames. Enable HDR in Windows before starting. The bundled [VISE and Kerosene menus](#optional-vise-mods) are experimental.

The **Renderer** page also offers the console profiles and quality presets from F10. Choosing a console sets its starting graphics values. **All quality levels** changes the ordinary quality rows together and leaves the output size, FPS cap and advanced choices alone. A mix of levels shows Custom. F10 changes appear in the launcher after play. For the dark corners that appear while driving, turn off **Aiming and speed vignette** and restart the game.

Press **View + Y** (Create + Triangle) for F9. **View + Menu** (Create + Options) or **LB + RB + View** (L1 + R1 + Create) opens and closes F10.

Controller only blocks mouse and keyboard gameplay. F9, F10 and window shortcuts still work. Select PlayStation prompts if a controller remapper presents your pad as Xbox. During pipeline compilation, the bar shows completed jobs out of the work submitted so far. The total can rise as the game discovers more pipelines.

**Overview → Quick settings**, **Display** and search all edit the same choices. Find **Frame pacing** just below **FPS cap** on Overview. Choose Immediate, Smooth, Smooth+ or EngineHook. Smooth is the default. Auto follows the active profile. The summary explains when frame generation requires FSR. The window has square corners and keeps the native Windows frame and shadow.

**FPS cap** counts all displayed frames. Drag the slider or type a whole number from 20 to 1000. The default is 60. Enter 0 for Uncapped. Auto also uses 60. At 60 FPS with 2× generation, VINT targets 30 rendered frames and 30 generated frames per second, one picture every 16.67 ms. Actual rates depend on the hardware and scene.

**Overview → Console profile** starts on **PS5 Pro**, which runs on the Series X device model. Its texture limits are experimental and can cause instability. With the upscaling preset on Auto it uses Balanced. Installs that had this on Auto stay on Series X, which is what Auto used. Explicit detail choices take priority. In **Controls**, choose PlayStation button icons independently and adjust DualSense triggers and feedback. Auto switches hints after 400 ms of input from another device. Adaptive triggers and ordinary rumble work over USB or Bluetooth. One finger on the touchpad moves the map.

**Controls → DualSense haptics** defaults to Auto, which keeps ordinary rumble. Select **On** to try audio haptics. A four-channel 48 kHz USB controller endpoint takes priority. Bluetooth is experimental and requires the native DualSense HID device to be visible to VINT. No additional driver is required. If feedback is missing, return to Auto and restart the game.

**System → City benchmark** uses your chosen exposure, overlay colours and frame generation provider override. It runs two city laps without using your saves. The launcher shows the result when both laps finish. Compare only runs of this benchmark. **F6** starts or stops a frame log by default. Find the last 20 CSV files under **System → Frame logs**.

**Direct data mods** are experimental and off by default. Turn off VISE and use **Mods** to review trusted data folders or ZIPs under `native-data/mods`. Direct leaves loose DLL and ASI files alone. It does not load replacements for streamed models or textures.

**Display → HDR** follows Windows HDR on the game display. Start with Auto peak, 203 nits for both the scene and the interface. Choose Game, PhotopicDRT, Vanilla+, PsychoV or Neutral in the launcher before starting. Moving to a different HDR monitor requires restarting for its peak and primaries. If the game started in SDR, enable Windows HDR and restart for native HDR detail.

**World → Dynamic weather** defaults to Seasonal. Choose Varied for Beer weather spells, or Off for the story schedule. Rain fix restores missing rain during wet free-roam weather.

Before Play, confirm the menu shortcuts with A or Cross. Cancel returns to the launcher. If you choose **Don’t show this again**, restore the reminder under **Controls → Show menu shortcuts before play**.

| Action | Xbox | DualSense | Keyboard |
| --- | --- | --- | --- |
| Settings | View + Menu | Create + Options | F10 |
| Cycle the performance display | View + Y | Create + Triangle | F9 |

**Controls → Background opacity** changes F9, F10 and status panels. The default is 80%. Choose a value below 100% to see through them and turn on Background blur to soften the scene behind the text. F9 cycles through compact, expanded and hidden. Expanded keeps the compact readings in place and adds details below. The gauges show CPU, GPU, system memory and video memory usage. Frame-time variance appears in ms² below FPS. Lower values mean more consistent frame spacing.

**Picture → Beer raw reflections** is experimental. Enable FSR Ray Regeneration with Auto, Opaque or All to use it. It leaves glass and water unchanged.

**Warm up pipelines** on Overview or in System → Shaders prepares recorded pipelines without launching the game. Finish setup first. VINT learns its list during play. If the list is empty, play once and run warmup again. You can repeat this after a driver change. New areas and driver changes can still require work during play. Keep the same cache folder between releases.

If an earlier build stopped at Pipelines with missing history, keep the same folder and conversion mode, then choose **Check → Resume**.

## Updates

The desktop launcher checks [public GitHub releases](https://github.com/vint-vi/vint/releases/latest) in the background on startup. No sign-in is needed. **Tools → VINT updates** shows the result, turns automatic updates off and offers **Check and update**. To opt out before first launch, set `AutoUpdate=Off` in `vint.ini`. Play works offline. Starting a session during a download cancels the update.

Updates include the launcher, the renderer and supporting libraries. Your settings, mods, converted files, saves and pipeline cache stay in place. Reopen VINT to use the new launcher. Previous versions of changed files are kept under `backups`. If you modified a packaged file, restore the original before updating.

Launchers from 2026.12.31 and earlier cannot install this version. They show **Incompatible runner** and keep working as they are. Extract the full ZIP over your VINT folder once. Later updates install normally.

## Optional VISE mods

1. In **Mods**, turn on **VISE loader**. Keep **VISE menu** enabled for **Insert**. Enable **Kerosene menu** if you also want **F7**. Close one menu before opening the other. No separate installer or network connection is needed.
2. Choose **Play game**. Only the bundled VISE 1.2.2 and Kerosene 0.15.0-alpha versions are supported. If you installed a different Kerosene ZIP, disable that copy or restore the bundled version first.
3. Use **F10** for graphics settings. The extra EngineHook Graphics tab stays hidden because it changes a function VISE checks at startup.

On a controller, press **RB / R1 + D-pad Left** for VISE. New Kerosene installs use **LB / L1 + D-pad Down**. Press the two buttons together. Existing settings take priority. If both menus use the same shortcut, change Kerosene’s **Open / Close Menu** binding in its settings.

Turn on **Custom VISE plugins and scripts** to include enabled ASI plugins (`bin/plugins`) and Luau scripts (`bin/scripts`) from Mods. ASI plugins are native code with your full Windows access, so only add ones you trust. Switching one off moves it to a `.disabled` folder beside it and never deletes it. Script changes take effect on the next launch. Loose DLL and ASI files in `bin/mods` and replacements for models, textures and sounds are not loaded.

[No Filter](https://github.com/keiranross/nofilter) by keiranross is one of the scripts. It neutralizes the vignette, gradient and colour tint, and leaves film grain and lens effects alone. Edit `bin/scripts/nofilter.luau` to change those choices. To check it, look for `nofilter:` in the latest `native-data/vise/custom-…/vise.log`. [Kerosene](https://github.com/ACDevkit/Kerosene) is by ACDevkit.

Switch **VISE loader** off before the next launch to disable the loader. Your plugin settings and scripts stay in place. The package includes the [original VISE archive](https://github.com/letilav0/VISE/releases/tag/v1.2.2) with Kerosene and their licences, the unmodified No Filter source in `vise-scripts` and its licence in `bin/licenses/NoFilter-GPL-3.0.txt`.

## Picture notes

- **FSR preset** controls the input resolution. Choose Native AA, Ultra Quality, Quality, Balanced or Performance. At 1440p, Ultra Quality uses 1968 × 1104, Quality uses 1712 × 960 and Native AA uses 2560 × 1440.
- **Frame generation** requires FSR 4 upscaling. Select FSR 2×. VINT tries FSR 4 then 3.1 for generation and shows the active version in F9.
- Ray Regeneration is experimental and starts off. Auto covers eligible opaque and glass reflections. Choosing Water or All opts into water reflections that can look softer or darker.
- Depth of field can only change a scene where the camera is applying blur. Motion blur, fog and low input resolution can also soften distant detail.

## Files

Keep everything in `bin/native` together. `bin/vint.exe` no longer starts the game. The updater checks it. This archive contains no game files, saves or compiled pipeline cache. The launcher uses local `data` for saves. Keep a separate backup before copying saves between installations. The desktop launcher reads `vint.ini`. Use the `VINT_` prefix in Advanced switches.

The archive includes file checksums in `SHA256SUMS.txt`, the project licence in `LICENSE`, and component notices in `bin/licenses`. The renderer's `version.txt`, `SHA256SUMS.txt` and `licenses/` are under `bin/native/`. The renderer is distributed under GPL version 3.
