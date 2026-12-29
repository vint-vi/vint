---
id: "hdr"
title: "HDR display mapping and calibration"
kind: "source"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["HDR10","DXGI","ST 2084","scRGB","RenoDX","RenoDRT","PsychoV","ACES","F10"]
symbols: ["hdr::display_info","hdr::Follow","hdr::mapping","hdr::set_swap_chain","planes::record_hdr","hdr_plane_readback","hdr_output_switch","map_scene"]
---

# HDR display mapping and calibration

## Controls

Enable Windows HDR on the game display before starting VINT. The [launcher](../../launcher/Options.cs) groups these settings under **Display → HDR**. [F10 → Picture](picture-menu.md) puts them after Exposure. Preview with Left/Right, save with Enter or A, cancel with Escape or B. The compact editor reports the current output and effective peak. [LaunchPlan](../../launcher/LaunchPlan.cs) sets the startup values. [GameSettings](../../launcher/GameSettings.cs) imports saved F10 choices unless that launcher setting was edited. Advanced variables supply resettable launch values.

| Setting | Launcher default | Variable | Effect |
|---|---|---|---|
| `hdr_mode` | Auto | `VINT_HDR` | `auto` follows Windows for a native HDR source. `1` also allows an SDR source to display at interface white on an HDR desktop. `0` forces SDR presentation. Direct execution without a setting defaults to SDR. |
| `hdr_tonemap` | Game | `VINT_HDR_TONEMAP` | Selects the scene transform below. |
| `hdr_peak` | Auto | `VINT_HDR_MAX_NITS` | Zero reads the current display. Override an inaccurate peak in the range 200–10000 nits. |
| `hdr_game_white` | 203 | `VINT_HDR_GAME_NITS` | Scales scene brightness around a 203-nit reference. The curve can move diffuse white. |
| `hdr_ui_white` | 200 | `VINT_HDR_PAPER_WHITE` | Controls separate SDR planes and VINT overlays. Direct execution retains the 150-nit fallback. Both white controls take 80–500 nits and stop at the effective peak. |

## Source and output

The [title display API](../../crates/vint-hle/src/modules/display.rs) reads the initial HDR contract once. [DXGI selection](../../crates/vint-gpu/src/hdr.rs) uses the title window or, before it exists, the desktop origin. The [launcher summary](../../launcher/Platform.cs) uses the primary source at [desktop position (0,0)](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_source_mode). Windows 11 builds with the newer advanced colour query distinguish wide gamut from HDR.

[Presentation](../../crates/vint-gpu/src/host.rs) checks for monitor moves every 32 presents. Display and settings messages or an output switch trigger an immediate recheck. The renderer drains outstanding work before changing colour space. HDR10 requires a ten-bit chain, an HDR desktop and DXGI presentation support. On fallback, VINT decodes HDR into SDR with a shoulder. Re-enabling HDR restores native output if the game supplied HDR at startup. After an SDR start, restart to obtain native HDR planes. The code never toggles the Windows setting.

Following [Microsoft's HDR guidance](https://learn.microsoft.com/windows/win32/direct3darticles/high-dynamic-range), the [plane shader](../../crates/vint-gpu/src/hdr/planes.hlsl) converts scRGB at 80 nits per unit, full-range PQ or studio-range PQ to linear Rec.2020. It applies scene exposure and the selected transform before blending the separate interface. Content already baked into the scene cannot be separated. Output uses [ST 2084](../../crates/vint-gpu/src/hdr/pq.hlsl). VINT no longer sends display capabilities as [static mastering metadata](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_5/nf-dxgi1_5-idxgiswapchain4-sethdrmetadata). The [overlay](../../crates/vint-gpu/src/overlay/composite.hlsl) blends PQ panels in linear light. The [clipboard preview](../../crates/vint-gpu/src/screenshot.rs) uses a fixed 203-nit SDR reference.

## Scene transforms

The [display transforms](../../crates/vint-gpu/src/hdr/mapping.hlsl) receive the game's graded HDR plane. They cannot recover detail clipped upstream or replace the game's original grading pass. [RenoDX](https://github.com/clshortfuse/renodx) supplies multiple methods. VINT uses two named presets of [RenoDRT](../../crates/vint-gpu/src/hdr/renodx/tonemap/reno_drt.hlsl) to distinguish the two choices.

| Token | Rendering |
|---|---|
| `game` | Keep native PQ codes when the startup peak and scene brightness still match. Use the Neutral shoulder if the destination peak falls below the startup peak. |
| `renodx` | Per-channel RenoDRT with hue correction. |
| `renodrt` | Luminance-based RenoDRT with the same grey anchor. |
| `psychov` | [PsychoV-22](../../crates/vint-gpu/src/hdr/renodx/tonemap/psychov/test22.hlsl) with automatic compression and a Rec.2020 gamut limit. |
| `aces` | RenoDX's [ACES 1](../../crates/vint-gpu/src/hdr/renodx/tonemap/aces.hlsl) gamut compression, reference rendering and output transforms. |
| `neutral` | VINT's ratio-preserving shoulder above 75% of peak. Lower levels stay linear. |

The [GPU build](../../crates/vint-gpu/build.rs) uses the [Windows SDK compiler](../../crates/vint-gpu/dxc.rs) to embed native and mapped variants separately. [Packaging](../../tools/package_vint.py) includes the [MIT notice](../../crates/vint-gpu/src/hdr/renodx/LICENSE.txt). The [frame generator](../../crates/vint-gpu/src/framegen.rs) receives a mapped PQ scene. Its final composition skips scene mapping and exposure. XeSS receives the same calibration on its HUD-free copy.

## Verification

Run the [automated workload](workload.md) and these focused checks. The output-switch test needs a Windows HDR desktop. Run the GPU tests serially because they share device and display state.

```powershell
cargo test --locked -p vint-gpu --lib -- hdr_ hdr:: panel_settings_and_shader screenshot:: --include-ignored --test-threads=1
cargo test --locked -p vint-hle --lib picture_tests -- --include-ignored --test-threads=1
tools/test-launcher.ps1
```

On a Radeon RX 9070 XT, the [offscreen R10 readback](../../crates/vint-gpu/src/planes.rs) distinguished all six looks at 400, 600 and 1000 nits. Black stayed black, the white HUD patch remained at 150 nits and full-range PQ, studio-range PQ and scRGB matched within two codes on the greys. This checks digital values. Confirm appearance on the panel separately with a highlight-rich scene, saturated lights, HUD and menu edges, a monitor move, a Windows HDR toggle and generated frames.
