## One renderer

VINT now always uses the Direct renderer. The standard renderer has been removed.

- Your saves stay in the same place and are backed up before you play. Most settings carry over, including saved setups.
- If you used the standard renderer, open **Renderer** and choose **Check**, then **Prepare**. Allow 6 GiB of free space. Keep the game installed.
- You need an AMD Radeon RX 6000 or newer, a processor with AVX2, and Resizable BAR turned on. If your PC cannot do that, keep an earlier release in its own folder and turn off its updates.
- **Download the full ZIP once.** Older launchers cannot install this version and show **Incompatible runner**. Extract the ZIP over your VINT folder. Later updates install normally.
- **System** can remove the old renderer's shader cache.

Some things went with the standard renderer.

| Gone | What to use |
|---|---|
| XeSS frame generation at 2×, 3× and 4× | FSR 2×. A saved XeSS choice turns frame generation off. |
| FSR 3.1 upscaling | FSR 4, or the game's own upscaler |
| Loose DLL and ASI mods in `bin/mods` | Custom VISE plugins and Luau scripts |
| Model, texture, map and sound replacements, other Kerosene builds | Nothing yet. Data file mods and the bundled Kerosene work. |
| Touchpad pinch, swipes and split click | One finger on the map |
| Texture detail and grass detail | Nothing equal. Texture streaming, filtering and sharpness stay. |
| Exclusive fullscreen, 720p and 936p output, caps below 20 FPS | Borderless, 1080p and a 20 FPS minimum |
| Experiments and Train VINT | Nothing. They tuned the old renderer. |
| Shift+F9 recordings | Frame logs with F6, and the city benchmark |

## Direct renderer

- Adjust DualSense trigger strength on USB or Bluetooth. Auto and Off retain ordinary rumble. On enables experimental audio haptics over USB or Bluetooth. USB requires four channels at 48 kHz and takes priority.
- Choose **FSR 2×** for frame generation. Direct tries FSR 4 first, then 3.1. Check F9 for the version in use. Older version-specific launcher choices now use automatic selection.
- Start **Benchmark** in the launcher to fly two city laps without using a player save. The benchmark uses your exposure, overlay colours and frame generation override. Compare scores with other runs of this benchmark only.
- Press **F6** by default to start and stop a Direct CSV recording. Find the last 20 recordings under Logs.
- Adjust scene exposure and choose an overlay palette. Volumetrics sets fog lighting and sampling together. Reset graphics settings in the game to apply them. F10 can change them separately. Your existing fog choices survive the first launch after updating.
- Choose the in-game menu language in the launcher. Turkish is available for review.
- Review the order and conflicts of experimental data mods in **Mods**. This feature starts off. Use trusted folders or ZIPs and leave the VISE loader off. Streamed model and texture replacements remain unsupported.
- Setup explains missing AVX2 or GPU upload support before the cache is prepared.
