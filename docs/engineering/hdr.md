---
id: "hdr"
title: "HDR display mapping and calibration"
kind: "source"
revision: "41fedff7ee28ec9906cee262ccefb0b41e8d48d75f93f8c0b9e53b060dae3d46"
tags: ["HDR10","DXGI","ST 2084","scRGB","RenoDX","PhotopicDRT","PsychoV","Vanilla+","F10"]
symbols: ["hdr::display_info","hdr::Follow","hdr::mapping","hdr::tone::publish","Shifts::write_tail","hdr::set_swap_chain","planes::record_hdr","hdr_plane_readback","hdr_output_switch","map_scene"]
---

# HDR display mapping and calibration

See [full renderer HDR and tone mapping](full-renderer.md#hdr-and-tone-mapping) for the native implementation and its validation limits. The controls and checks below apply to regular VINT.

## Controls

Enable Windows HDR on the game display before starting VINT. The [launcher](../../launcher/Options.cs) groups these settings under **Display → HDR**. [F10 → Picture](picture-menu.md) puts them after Exposure. Preview with Left/Right, save with Enter or A, cancel with Escape or B. The compact editor reports the current output and effective peak. [LaunchPlan](../../launcher/LaunchPlan.cs) sets the startup values. [GameSettings](../../launcher/GameSettings.cs) imports saved F10 choices unless that launcher setting was edited. Advanced variables supply resettable launch values.

| Setting | Launcher default | Variable | Effect |
|---|---|---|---|
| `hdr_mode` | Auto | `VINT_HDR` | `auto` follows Windows for a native HDR source. `1` also allows an SDR source to display at interface white on an HDR desktop. `0` forces SDR presentation. Direct execution without a setting defaults to SDR. |
| `hdr_tonemap` | Game | `VINT_HDR_TONEMAP` | Selects the scene transform below. |
| `hdr_peak` | Auto | `VINT_HDR_MAX_NITS` | Zero reads the current display. Override an inaccurate peak in the range 200–10000 nits. |
| `hdr_game_white` | 203 | `VINT_HDR_GAME_NITS` | Diffuse white of the scene tone mappers. For Game and Neutral it scales the finished picture around a 203-nit reference. |
| `hdr_ui_white` | 203 | `VINT_HDR_PAPER_WHITE` | Controls separate SDR planes and VINT overlays. Direct execution uses the same value. Both white controls take 80–500 nits and stop at the effective peak. |

## Source and output

The [title display API](../../crates/vint-hle/src/modules/display.rs) reads the initial HDR contract once. [DXGI selection](../../crates/vint-gpu/src/hdr.rs) uses the title window or, before it exists, the desktop origin. The [launcher summary](../../launcher/Platform.cs) uses the primary source at [desktop position (0,0)](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_source_mode). Windows 11 builds with the newer advanced colour query distinguish wide gamut from HDR.

[Presentation](../../crates/vint-gpu/src/host.rs) checks for monitor moves every 32 presents. Display and settings messages or an output switch trigger an immediate recheck. The renderer drains outstanding work before changing colour space. HDR10 requires a ten-bit chain, an HDR desktop and DXGI presentation support. On fallback, VINT decodes HDR into SDR with a shoulder. Re-enabling HDR restores native output if the game supplied HDR at startup. After an SDR start, restart to obtain native HDR planes. The code never toggles the Windows setting.

Following [Microsoft's HDR guidance](https://learn.microsoft.com/windows/win32/direct3darticles/high-dynamic-range), the [plane shader](../../crates/vint-gpu/src/hdr/planes.hlsl) converts scRGB at 80 nits per unit, full-range PQ or studio-range PQ to linear Rec.2020. It applies scene exposure and the selected transform before blending the separate interface. Content already baked into the scene cannot be separated. Output uses [ST 2084](../../crates/vint-gpu/src/hdr/pq.hlsl). VINT no longer sends display capabilities as [static mastering metadata](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_5/nf-dxgi1_5-idxgiswapchain4-sethdrmetadata). The [overlay](../../crates/vint-gpu/src/overlay/composite.hlsl) blends PQ panels in linear light. The [clipboard preview](../../crates/vint-gpu/src/screenshot.rs) uses a fixed 203-nit SDR reference.

## Scene transforms

There are two kinds. **Scene tone mappers** replace the curve inside the game's tone-map LUT, so they see scene-linear colour up to the LUT's top input of about 50.9. **Presentation transforms** receive the game's finished HDR plane and cannot recover what it clipped.

| Token | Where | Rendering |
|---|---|---|
| `game` | Presentation | Keep native PQ codes when the startup peak and scene brightness still match. Use the Neutral shoulder if the destination peak falls below the startup peak. |
| `photopic` | LUT | [PhotopicDRT](../../shaders/renodx/gta6/tonemap/photopic_drt.hlsli): per-cone curve with gamut compression into the display's own primaries. RenoDX's default. |
| `vanilla plus` | LUT | [Vanilla+](../../shaders/renodx/gta6/tonemap/vanilla_plus.hlsli): the game's SDR ACES look with a toe in place of the black crush and its top at the display peak. |
| `psychov` | LUT | [PsychoV-37](../../shaders/renodx/gta6/tonemap/psychov.hlsli), matched to the SDR mid grey and slope, fitted to Rec.2020. |
| `neutral` | Presentation | VINT's ratio-preserving shoulder above 75% of peak. Lower levels stay linear. |

Settings from earlier builds still load: `renodx` and `renodrt` select `photopic`, and `aces` selects `vanilla plus`. Those three and PsychoV-22 mapped the finished picture a second time.

### How the scene tone mappers reach the game

The shaders are adapted from the [GTA VI mod for RenoDX](https://github.com/mqhaji/renodx/tree/04f5a171e48914b48ddf7682fccbcbc7ee46c187/src/games/gta6). [SOURCE.txt](../../shaders/renodx/SOURCE.txt) lists the changes. They are ordinary [replacement shaders](../../shaders/replace/README.md):

| Program | Role |
|---|---|
| `9cf35ba02ea589f6` and `56a4ccd7485ca6c1` compute | HDR tone-map LUT builders, with and without gamut compression |
| `76cf21306691cd0c` pixel | HDR output pass. Skips the game's paper-white scaling and shoulder for a scene tone mapper. |
| `ef40c3effec760ba` pixel | Paper-white calibration page |

A replacement can bind only what the translation binds. [hdr::tone](../../crates/vint-gpu/src/hdr/tone.rs) therefore writes the mapper, peak, scene white and display primaries to the unused end of the raw view shift table (`t253`), past every heap slot. A table starts as zeros, which selects the game's own arithmetic. Settings are sent once per present when they change. The larger heap of `VINT_VIEW_HEAP=uncapped` has slots there, so it gets none.

The game's HDR screenshot conversion (`6cabb2ec53ed114d`) and the blurred scene copies behind its menus (`a2530e1f5fec64a3`, `b70bf4564303b0ee`) do not bind that table, so they keep the game's conversion and can differ slightly in brightness under a scene tone mapper.

A LUT scene is not mapped again at presentation. The live exposure offset only clips at the peak. If Windows HDR is switched off during play, the scene white returns to 203 nits for the SDR shoulder.

The [GPU build](../../crates/vint-gpu/build.rs) uses the [Windows SDK compiler](../../crates/vint-gpu/dxc.rs) to embed native and mapped variants separately. [Packaging](../../tools/package_vint.py) includes the [MIT notice](../../shaders/renodx/LICENSE.txt). The [frame generator](../../crates/vint-gpu/src/framegen.rs) receives a mapped PQ scene. Its final composition skips scene mapping and exposure. XeSS receives the same calibration on its HUD-free copy.

## Verification

Run the [automated workload](workload.md) and these focused checks. The output-switch test needs a Windows HDR desktop. Run the GPU tests serially because they share device and display state.

```powershell
cargo test --locked -p vint-gpu --lib -- hdr_ hdr:: panel_settings_and_shader screenshot:: --include-ignored --test-threads=1
cargo test --locked -p vint-hle --lib picture_tests -- --include-ignored --test-threads=1
tools/test-launcher.ps1
```

On a Radeon RX 9070 XT, the [offscreen R10 readback](../../crates/vint-gpu/src/planes.rs) distinguished Game and Neutral at 400, 600 and 1000 nits. Black stayed black, the white HUD patch remained at 150 nits and full-range PQ, studio-range PQ and scRGB matched within two codes on the greys. This checks digital values.

The [tone map replays](../../crates/vint-gpu/src/hdr/tone/replay.rs) run the replacements offscreen on made-up parameters. They need `target/shader-replace` from a VINT build. `scene_tone_mappers` checks neutral, rising greys, black, the peak and a mid grey within 5% of the SDR curve at three calibrations. `scene_tone_reference` compares the `game` branch with the translated title programs and needs a private folder of them in `VINT_HDR_REFERENCE`. The two agreed within 0.03% there, apart from the black texel of its luminance-only mode, which the title tints by 0.06 nits.

In a bench build with `VINT_PICTURE_CAPTURES=1`, a `tone-mapper` file in the drive folder holding a mapper's number switches it at the current pose. HDR10 references and captured frames are saved as raw `.rgb10a2` codes.

On 29 December 2026 one bench launch on a 400-nit HDR10 display switched the five choices at a fixed indoor pose. Each changed the picture within four seconds without a restart and returning to `game` restored its levels, so the title rebakes the LUT during play. Peak scene luminance was 332 nits for `photopic`, 315 for `vanilla plus` and 383 for `psychov`, against 462 for `game`. A city flight with `photopic` stayed at or below 398 nits in 14 daylight and shadow frames. These are captured output codes from one display. The weapon wheel, pause menu, photo export, calibration page and live F10 switching were not exercised.

Confirm appearance on the panel separately with a highlight-rich scene, saturated lights, HUD and menu edges, a monitor move, a Windows HDR toggle and generated frames.
