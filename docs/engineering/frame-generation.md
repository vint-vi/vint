---
id: "frame-generation"
title: "FSR presets and frame generation"
kind: "source"
revision: "e85cce67c6f06a273961fc61a66f14807c87d52225e3b60fa1eff0c3e499a40d"
tags: ["FSR 4","frame generation","F10","AMD","presets","resolution","Native AA","Quality","interpolation"]
symbols: ["GameLink","LaunchPlan","UpscalePreset","preset_size","ask_preset","ask_line","Preference","pinned_version","Made","FSR_RUNS","fsr_version"]
---

# FSR presets and frame generation

## Find the effective resolution

Output resolution, the preset and the generation provider are separate choices. [Overview and Display](../../launcher/Options.cs) edit the same `UpscaleQuality` entry. The [launcher mapping](../../launcher/GameSettings.cs) sends it to `upscaler_mode` in the [Picture menu](picture-menu.md). The desktop launcher imports a subsequent menu change on return unless the player made a newer launcher edit. The stored tokens `Profile` and `native` display as Auto and Native AA. A legacy custom Ultra Quality entry in the launcher becomes Native AA to preserve detail.

The [settings table](../../crates/vint-game/src/settings.rs#L375) uses [AMD's five ratios](https://gpuopen.com/manuals/fsr_sdk/techniques/super-resolution-ml/). The [renderer](../../crates/vint-gpu/src/dlss.rs#L325) takes the new preset at a frame reset and rounds each axis to the nearest multiple of 16 without exceeding the output. Auto follows the output height. Through 1080 it uses Native AA, from 2160 it uses Performance and in between it uses Quality. XeSS shares the size choice. The game renderer uses its own path.

| FSR preset | Output divided by | Actual input for 2560 × 1440 |
|---|---:|---:|
| Native AA | 1.0 | 2560 × 1440 |
| Quality | 1.5 | 1712 × 960 |
| Balanced | 1.7 | 1504 × 848 |
| Performance | 2.0 | 1280 × 720 |
| Ultra Performance | 3.0 | 848 × 480 |

The title’s fractional render scale is hidden. Its internal `scaling_mode` can only request full size when upscaling is off. Numerical preset values and the old monitor and free-scale overrides are no longer accepted. They could pin 1920 × 1088 on a 1440p display while the file said Quality. The [indirect dispatch check](../../crates/vint-gpu/src/indirect.rs) retains the display-size bound even when a lower preset is active, because a later switch can select Native AA.

For a new measurement verify `max_render` and `max_upscale` in the most recent active upscaler log, the render and output sizes in F10 and the tested preset. The title can use a distinct 3840 × 2160 presentation surface for its UI. Old reports describe their recorded build and dimensions. Avoid inferring internal pixels from the swap chain, screenshot dimensions or a historical preset label.

## Select the generation provider

[AMD’s sample](https://gpuopen.com/manuals/fsr_sdk/samples/super-resolution/) documents distinct upscaler and interpolation versions. VINT leaves generation off by default. The 2× option adds a displayed picture between rendered frames. A [play profile](gameplay.md) counts game frames and swaps separately. Use generation off for the [indoor benchmark](walking.md).

| Frame generation | `frame_gen` in settings.ini | Requested provider |
|---|---|---|
| Off | `off` | Disabled |
| FSR 2x (Auto) | `fsr 2x` | AMD selection or launch preference |
| FSR 4 2x | `fsr 4 2x` | 4.x |
| FSR 3.1 2x | `fsr 3.1 2x` | 3.1.x |

The [launch plan](../../launcher/LaunchPlan.cs) sets `VINT_FRAME_GENERATOR=fsr` and `VINT_FRAME_GENERATION=2x` for the three FSR choices. Auto on older GPUs retains a 3.1 preference. An explicit `VINT_FSR_FG_VERSION` in advanced settings supplies the launch preference for Auto. The upscaler's `VINT_FSR_VERSION` and `fsr_version` setting remain independent. The launcher can select FSR to supply the inputs needed by generation. XeSS generation requires enabling it at launch.

The [live choice](../../crates/vint-gpu/src/dlssfg.rs#L254) enters the [feature key](../../crates/vint-gpu/src/dlssfg.rs#L985). Changing between FSR families replaces the generation context and resets the interpolation history even at the same resolution. [Provider selection](../../crates/vint-gpu/src/fsrfg.rs#L117) matches whole version components. A missing or rejected pin falls back to AMD's selection. Read the active provider from the newly created context in the [HUD](../../crates/vint-gpu/src/overlay/perf.rs#L1510) or `FSR frame generation: context made` in the log. An offered version alone proves only availability. An unsuccessful creation leaves original frames available.

## Radeon verification on 15 December 2026

Windows release build, RX 9070 XT, warm copied cache and isolated free-roam house save. Runner SHA-256 `279daffc922c42e7bc001396524a5d9015cf2c39fdad70cec0085a59ee9939c7`, generation DLL `e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6`. This provider check preceded the monitor override removal and explicitly disabled that fallback. The 2560 × 1440 output used Quality, 1712 × 960 input, FSR upscaling 4.1.2, Complete, VISE off and Ray Regeneration off.

Launch with `VINT_LOG=info` and FSR 2x (Auto). Wait for a live context in the world. In F10 → Picture select FSR 4, FSR 3.1 and FSR 4 again. Confirm each menu edit and wait for the active version before proceeding. The log showed 4.0.2 → 4.0.2 → 3.1.6 → 4.0.2. An active recording closed on exit with 387 game frames, 776 swaps and zero lost records. Exit status was zero. Runtime log SHA-256 `aeada1aab6cc06048f2663db0ca0cd485e6cee6a2a740c9a05a307147091c660`. Profile SHA-256 `0c6d61537dc50f33d48e165fb3495ea527350bb730a727cb5e28d39900845836`. This checks switching and recording. It does not measure a sustained FPS improvement.

A second run used Smooth with no monitor override, VISE off, Ray Regeneration off and a copied 69-key compute profile. With FSR 2x (Auto), cycle Quality → Balanced → Performance → Ultra Performance → Auto → Native AA → Quality in F10. Wait for each upscaler and frame generation context before advancing. The five input sizes matched the table. Auto chose Quality and generation used 4.0.2 throughout. The profile recorded 358 game frames, 716 swaps and zero lost records on a clean exit. An idle menu could still display the previous size. The [status refresh](picture-menu.md) now covers preset, upscaler and generator rows.

- Runner SHA-256 `c4c4da871d056b1b9a745e9e8bfa529076ff56f09af3b819ce2bfc12a0f4c651`
- Runtime log SHA-256 `e9a68eff00b67449f2af5f5608cf1ca2660697db8ff84f2498eb1c57789a97c3`
- Profile SHA-256 `1a1975ee10bfe171e7370e8cdfa5bbd4b4e1642c8b486003c4556dfa4ae40a3d`

## Live status and recording checks

Two [Smooth launches](pipeline-counts.md) on the same card used release runner `vint.exe`, SHA-256 `d8c1a918bae9e10956cec88a1ba9d6277e7fa6808a14500ae2303187d4a93a21`. These used new save copies, the same copied cache, VISE on, motion blur and DoF off, Ray Regeneration on with All selected, SDR and borderless 1440p. No external warmup profile was supplied. In Picture, leave the cursor on the preset after applying Quality → Native AA → Quality, then inspect Ray Regeneration and switch frame generation from Auto to 4, 3.1 and 4 again. Start a profile on the HUD page, close F10, then close the test window while recording.

The preset status updated while idle. The OSD and the creation logs agreed on 1712 × 960 → 2560 × 1440 → 1712 × 960, upscaling 4.1.2 and interpolation 4.0.2 → 4.0.2 → 3.1.6 → 4.0.2. Ray Regeneration showed 1.2.1 with opaque, water and glass bound. The two profiles ended with 362 game frames and 726 swaps, then 341 and 682, each with zero lost records. Both processes exited with code zero and no device removal. Both logged a one-second title suspend timeout on window close and existing GPU-owned buffer overlap and read diagnostics, 11 and eight respectively. Preserve those diagnostics when investigating memory coherence. These were short functional checks.

| Run | Runtime log SHA-256 | Profile SHA-256 |
|---|---|---|
| Initial | `c52830be8142a4102b9bf01c4adf674ac0c2c2aea4eb4a25a3342c2692512091` | `241b32b1ef8108a274bf874d1c0b0ef272285e901fa1c1df83dc6ab35e7e8bde` |
| Restart | `8752719bf6711fe59d9cfeec58084d565618533eb0f23f8d0e7c89af909248a6` | `c19daf9f92cdc8b5c9ffb26833cb9e1706786e5a15fd84ebd222001d240a3ca9` |
