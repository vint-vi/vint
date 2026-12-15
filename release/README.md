<h1><img src="vint-wordmark.svg" width="300" alt="VINT for Windows"></h1>

1. Extract the entire archive to a new writable folder outside the source checkout. Keep the folder structure intact.
2. Start **vint-launcher.exe**. The **Vint Launcher.cmd** shortcut opens the same launcher.
3. Choose the game folder containing `MicrosoftGame.Config` and the executable. Select **Play game**. Allow pipeline preparation to finish on first launch.

On the RX 9070 XT, the tested settings were **2560 × 1440**, **FSR 4.1 Quality** and **frame generation off**. The frame limit is a cap. Native AA uses more GPU time.

**Overview → Quick settings**, **Display** and search all edit the same choices. Auto follows the active profile. The summary explains when frame generation requires FSR. Custom window controls use the native Windows frame, corners and shadow.

**Pipeline compilation** defaults to Smooth. Both modes remember previously used pipelines and prepare them at startup. Smooth can defer some draws to reduce hitches. Complete waits for missing pipelines, which can pause the game. New areas, driver changes and damaged cache entries can still require work. Keep the same cache folder between releases.

The runner defaults to bounded graphics uploads, local upload staging on supported GPUs and separate job and recording workers on compatible CPUs. Existing advanced switches take precedence. Choose **Profiles → 1440p Quality** to apply the indoor test's picture settings. This leaves mods, folders and advanced switches alone.

## Updates

The desktop launcher checks [public GitHub releases](https://github.com/vint-vi/vint/releases/latest) in the background on startup. No sign-in is needed. **Tools → Runner updates** shows the result, turns automatic updates off and offers **Check and update**. To opt out before first launch, set `AutoUpdate=Off` in `vint.ini`. Play works offline. Starting a session during a download cancels the update.

Only `bin\vint.exe` is replaced after verification. Your saves, settings, add-ons and pipeline cache stay in place. The launcher shows the current runner version. The original `version.txt` and `SHA256SUMS.txt` still describe the extracted package. Download the complete ZIP for launcher, shader or runtime changes. Keep your existing cache folder selected.

## Record a performance profile

1. Open **F10 → HUD → Start performance profile** and press Enter or A. On a controller, press View + Menu together, then choose HUD. Close F10 and play normally. **Shift+F9** also starts or stops a recording without opening the menu.
2. When a hitch happens, press **Ctrl+F9** or use **Add marker** on the HUD page. A marker after the hitch is fine. VINT keeps the preceding frames. The compact and full F9 panels show the recording timer and marker number. Recording also works with F9 hidden.
3. Choose **Stop and save profile** or press **Shift+F9** again. In the launcher choose **Tools → Performance captures → Open folder**. Give the analyst the corresponding `play-*.jsonl` file and a short description of what you saw near each marker.

Profiles stay in `logs\profiles` under the launcher folder. The recording contains frame timings, performance counters, rendering settings and numbered markers. It excludes screenshots, audio, keystrokes, file paths and save contents. Nothing is uploaded. Each file stops around 256 MiB. Older captures stay in place.

If the game freezes, leave it a few seconds if possible. A background writer records long gaps and sampled waits. After a crash or forced close, keep the unfinished file. Its last fraction of a second may be missing. A completely frozen process cannot write.

The optional offline reader needs Python 3.10 or later. From this folder run `python tools/play_profile.py` to summarize the latest file or add `--mark 1` to inspect the five seconds on either side of the first marker. The report separates game frames from generated presents and skips F10 and background intervals by default. Use `--include-background` for a focus problem. The recording itself needs no Python.

## Optional VISE mods

1. In **System → Content and add-ons**, switch **VISE menu** on. Choose **Play game**. This uses the verified local VISE 0.5.0 bundle. No separate installer or network connection is needed.
2. Press **F4** or **Insert** in single player to open the menu. **F10** still opens VINT picture settings. Use **Tools → VISE** to open the folders for trusted ASI plugins (`bin/plugins`), Luau scripts (`bin/scripts`) and file overrides (`bin/mods`). VISE and the separate Mods folder loader are independent. Install each plugin in one place.
3. [No Filter](https://github.com/keiranross/nofilter) by keiranross starts with VISE. It neutralizes the vignette, gradient and colour tint. It leaves film grain and lens effects alone. Edit `bin/scripts/nofilter.luau` to change those choices. Rename that file to `nofilter.luau.off` to disable just the script. Its vignette override can still apply when the F10 vignette setting is on. Check `bin/vise.log` for `nofilter:` messages.

Switch **VISE menu** off before the next launch to disable the loader. Your plugin settings and scripts stay in place. The package includes the [original VISE archive](https://github.com/letilav0/VISE/releases/tag/v0.5.0) with its licences, the unmodified No Filter source in `vise-scripts` and its licence in `bin/licenses/NoFilter-GPL-3.0.txt`.

Keep older VISE installers separate. If a manual installer reports a missing checksum for `plugins/hello.asi`, use a fresh extraction and keep your own files outside the installer source. The upstream installer predates the VINT name. For manual setup, the runner directory is `bin` beside `vint.exe`. VINT's built-in setup avoids the duplicate keyboard plugin and example scripts.

## Picture

Press **F10** in game and choose **Picture**. Press Enter to edit, use the arrow keys to choose a value, then Enter to apply or Esc to cancel. Default follows the startup choice.

- **FSR preset** controls the input resolution. Choose Native AA, Quality, Balanced, Performance or Ultra Performance. Auto uses Native AA at 1080p, Quality at 1440p and Performance at 4K. At 1440p, Quality uses 1712 × 960 and Native AA uses 2560 × 1440. The same presets apply to XeSS.
- **Frame generation** is separate from FSR upscaling. FSR 2x (Auto) uses AMD's selection on supported RX 9000 cards. Choose FSR 4 2x or FSR 3.1 2x to request a specific family. An unavailable choice falls back to AMD's selection. Check the status in F10 for the active version. Extra displayed frames are counted separately in recordings.
- Ray Regeneration is experimental and starts off. The launcher’s Auto scope covers eligible opaque and glass reflections. The first live enable can pause briefly. The menu shows the bound surfaces or the game denoiser.
- Choosing Water or All opts into experimental water reflections that can look softer or darker. Shadows and transmission keep the original rendering.
- Scene TAA controls the game's half-resolution scene history. FSR still smooths edges, including in Native AA. Depth of field can only change a scene where the camera is applying blur. Motion blur, fog and low input resolution can also soften distant detail. Heat haze covers the above-water effect.

## Files

Keep `bin/fsr`, `bin/D3D12` and `bin/shader-replace` together with the runner. This archive contains no game files, saves or compiled pipeline cache. The launcher uses local `data` for saves and can reuse an existing cache. Keep a separate backup before copying saves between installations. The desktop launcher reads `vint.ini`. Set the cache folder to the one containing `pipelines` to reuse an existing cache. Use the `VINT_` prefix in Advanced switches.

The archive includes file checksums in `SHA256SUMS.txt`, the project licence in `LICENSE`, and component notices in `bin/licenses`, `bin/fsr` and the optional component folders.
