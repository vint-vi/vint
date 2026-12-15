---
id: "ray-regeneration"
title: "FSR Ray Regeneration for reflected light"
kind: "source"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["image quality","AMD","FidelityFX","Ray Regeneration","reflections","water","glass","shadows","denoising","packaging","F10"]
symbols: ["VINT_RAY_REGENERATION","VINT_RAY_SCOPE","VINT_FSR_PATH","Denoiser::create","frame_boundary","defer_glass","Surface::in_scope","State::publish","compatible","history_blend","dlss::sizes","FFX_API_EFFECT_ID_DENOISER","RADIANCE_UNIT","ffxDispatchDescDenoiserIndirectSpecular"]
---

# FSR Ray Regeneration for reflected light

## Using the control

Ray Regeneration starts **off**. In the [launcher](launcher.md), choose Picture and set the reflection surfaces. The [F10 Picture menu](picture-menu.md) can then change the denoiser during play. Default follows the startup request. A direct launch accepts `VINT_RAY_REGENERATION=1`. These controls leave the upscaling, exposure and frame generation preferences intact. After a session uses both FSR frame generation and Ray Regeneration, changing the [upscaler or its preset](frame-generation.md) requires a restart.

| Launcher | `VINT_RAY_SCOPE` | Eligible lighting reads |
|---|---|---|
| Auto | unset or `auto` | Opaque and glass |
| Opaque | `opaque` | Glossy opaque material |
| Glass | `glass` | Matching BreakableGlass reflections |
| Water | `water` | Experimental deferred water |
| All | `all` | All three paths |

An unrecognised scope admits no surfaces. The [frame latch](../../crates/vint-gpu/src/ray_regeneration.rs#L73) clears publications and invalidates history on a change. The SDK contexts can stay warm. A first enable can take longer while VINT creates resources. [Status](../../crates/vint-gpu/src/ray_regeneration.rs#L103) names recently bound consumers. A bound texture can contain only native pixels if nothing in view qualifies.

## Signed runtime and release verification

The [local packager](../../tools/package_vint.py) pins the [AMD SDK 2.4.0 denoiser](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_denoiser_dx12.dll), the matching [notices](../../release/bin/fsr/FidelityFX-SDK-LICENSE.md) and a reviewed set of runtime dependencies. The signed denoiser DLL version is 1.2.1.4555. Its SHA-256 is `4ca5182d5c8a855441e0c82673716e4776f9afcfadfdb4225d2fc6113b0f853c`. Keep all four AMD DLLs in `bin/fsr`. Set `VINT_FSR_PATH` to its absolute path on direct launches. The [shared loader](../../crates/vint-gpu/src/ffx.rs#L377) caches the first load in the process. Avoid competing copies beside the executable.

Use the [inventory script](../../tools/inspect-fsr-package.ps1) against both folders before loading. Check valid AMD signatures and reviewed hashes. Review package means the inventory is complete and still requires a device check. The [DX12 integration](../../crates/vint-gpu/src/ray_regeneration.rs#L228) requests indirect specular alone. It enumerates effect `0x50000` and requires the exact 1.2.1 name and provider `0x7456000100402001`. The generic created-version query returned a blank ID and null name on this machine. VINT pins the enumerated version, rejects conflicting identities and requires an effect-specific response for maximum radiance. The [ABI tests](../../crates/vint-gpu/src/ray_regeneration.rs#L1447) use the [2.4.0 public header](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/denoisers/include/ffx_denoiser.h).

## Where the signal goes

The [extent gate](../../crates/vint-gpu/src/ray_regeneration.rs#L368) requires an exact half-resolution ray grid. Once an upscaler dispatch is available, the geometry must match its **render** size, including 16-pixel padding. A smaller auxiliary view with the same aspect ratio stays native. The gate accepts near-16:9 outputs from 1280×720 through 3840×2160 and aligned render buffers at least 640×360. Before the first dispatch it accepts only the original two verified layouts, 1712×960 and 2560×1440. See the [preset tests](../../crates/vint-gpu/src/ray_regeneration.rs#L1346) for all five 1440p presets.

For an **Unsupported view** report, look for `Ray Regeneration kept title lighting`. Its `channel`, `frame`, `why` and `upscaler` fields identify the failing path and the last render and output dimensions. Check the actual `max_render` and `max_upscale` log lines too. A recognized view alone is insufficient. The descriptor type, format, sample count, mip count, extent, camera and consuming resource must also agree.

| Path | Producer and checks | Consumer |
|---|---|---|
| Opaque | Read the [original ray inputs](../../crates/vint-gpu/src/ray_regeneration.rs#L737) at `ff6fdf23ce0b9048`. Match metadata at `71883e40620a567a` and the same history image at `6fad2980c2774c90`. | Lighting table 0 entry 57 |
| Water | [Late resolve](../../crates/vint-gpu/src/ray_regeneration.rs#L760) `9a33a94e28209a2f`, radiance 1.13, output 1.16, water geometry and surface depth | Four matched deferred shaders, entry 58 |
| Glass | `34992f2b65a789a5`, radiance 1.14, output 1.17, pane guide 0.117. Compact one traced ray in each unambiguous 2×2 block of the sparse grid. | 24 explicit BreakableGlass variants, entry 154 |

The isolated shader catalog had 189 pixel programs declaring an SRV at entry 154. Only 24 belonged to the inspected BreakableGlass family, including intact, bump mapped, cracked and fire variants. Each translated program sampled RGB from a float Texture2D at table 0 byte 4928, LOD 0. Static coverage of these variants does not imply every one has appeared in a live capture. Generic transparent materials and transmission are separate paths.

The [adapter](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl) writes private inputs, [dispatches the SDK](../../crates/vint-gpu/src/ray_regeneration.rs#L537) and reconstructs a private lighting texture with depth, roughness and normal checks. Keep native RGB9E5 for missing, ambiguous, very rough or invalid samples. The [AMD signal contract](https://gpuopen.com/manuals/fsr_sdk/techniques/denoising/) needs hit distance in input alpha. The observed provider preserves destination alpha. Only filtered RGB is consumed. The game still applies its lighting response and writes its own history. This approach retains native GPU work for instant fallback.

A constant 128-unit linear scale around the denoiser prevented disproportionate green loss on bright test patches. Only radiance changes units. Hit distances, normals, depth and albedo are independent. Stability bias 0 preserved more detail than the provider default in a stripe test. Schlick reflectance guides are approximate. Opaque uses title screen motion with camera-derived depth motion. The water and glass adapters reproject by camera motion, without per-object velocity.

[Publication](../../crates/vint-gpu/src/ray_regeneration.rs#L915) requires a matching resource in the same frame. [Glass](../../crates/vint-gpu/src/ray_regeneration.rs#L1019) can record its draw before the producer records, even though it executes later. Leave a valid native descriptor in the list's private slot. At submission, retarget only after the matching producer, retaining resources through the consumer fence. Do not alter a shared descriptor or title texture.

## Binding lifetime and diagnostics

Each surface keeps [up to eight reusable descriptor sets](../../crates/vint-gpu/src/ray_regeneration.rs#L606). The open pass and recorded command list retain their references until work retires. A unique reference is required before rewriting the heap. When all entries are busy, allocate another set without adding a ninth cached entry. Preserve this rule across a preset change.

For a delayed glass retarget, [record the final descriptor write](../../crates/vint-gpu/src/ray_regeneration.rs#L1049) in the diagnostic mirror. A discrepancy in this mirror can be a missing diagnostic update. Verify the consumer and GPU retirement before treating it as proof of a stale resource. In an isolated six-switch check, correcting the mirror removed 75 apparent stale reads. A separate device removal still occurred on a build that reused the heaps. Pooling is an allocation change and does not establish the cause of device removal.

## Isolated RX 9070 XT checks on 14 December 2026

Used independent house save copies, a copied cache, adaptive retention, SDR, no frame generation, FSR 4.1.2 Quality and a bench build under the warm executable name. The image comparison binary SHA-256 was `c50993f3b7fb6ab3ae398fec85881a90e9a62276e53aa4357bf28b9250482058`. This precedes the automatic water exclusion and the monochrome theme used at the time. Quality checks are separate from the [performance baseline](indoor.md).

The [bench hook](../../crates/vint-hle/src/benchfly.rs#L487) accepts `VINT_PICTURE_CAPTURES=1` on the isolated house driver. A `picture-native` marker suppresses the opted-in path. Remove it for the provider. After settling the camera and waiting for history, request sequential `picture-001` etc. Compare native, provider, native and provider again. [GPU samples](../../crates/vint-gpu/src/ray_regeneration/audit.rs) inspect one in 64 pixels after fence retirement. Counts show actual substitutions in a 25,680-point grid. They do not score quality.

| View | First off / on | Second off / on | First on sample |
|---|---|---|---|
| Red pickup, driver's side | 14056 / 14153 | 14248 / 14339 | 4,461 changed, 180 bindings, zero invalid |
| Patio door | 3948 / 4019 | 4090 / 4159 | 6,730 changed, four bindings, zero invalid |
| Canal ramp | 10409 / 10476 | 10545 / 10608 | 11,392 changed, four bindings, zero invalid |

Pickup changes were subtle. The glass colour cast no longer appeared in the matched daylight view. Water lost ripple detail and darkened near the camera. Its sampled radiance ratio to native was 0.475 at frame 10476. **Keep water explicitly opt-in.** The next investigation should separate missing rays, guide motion and the title's composition weights on that ramp. These are live scenes. Foliage, traffic, idle animation and surface motion can differ between images.

The F10 test switched off at frame 7224, on at 7467 and reset all histories at 7468. A separate start with RR off created the provider only after F10 enabled it. These tests explicitly exercised all surfaces. No game data, test saves, diagnostic captures or caches belong in a distribution.

## Isolated RX 9070 XT checks on 15 December 2026

An earlier launcher run used a 1920×1088 render buffer with a 2560×1440 output and reported unsupported views on all three paths. The old size list rejected this geometry before creating any provider. Three independent boots of `vint.exe` with the new view check and glass coverage used a copied pipeline cache and separate house saves. The `bench` binary SHA-256 was `cfff13ed98b22e027228ec0ca0554e040dce184e1f659919b7d05a138d57e0aa`. These checks preceded the history and water changes below. They used FSR 4.1.2, SDR, all reflection surfaces, adaptive retention and no frame generation.

| Render grid | RR / native / RR capture frames | First RR sample, opaque / water / glass changed |
|---|---|---|
| 1920×1088, historical main view | 3292 / 3451 / 3695 | 30 / 1,740 / 2,446 of 32,640 |
| 1712×960, Quality | 2973 / 3134 / 3329 | 30 / 1,692 / no glass draw |
| 2560×1440, Native AA | 3019 / 3168 / 3426 | 10 / 3,897 / no glass draw |

Each boot created all three AMD 1.2.1 contexts and had nonzero changes on each path during the opening scene. No invalid samples or unsupported-view warnings appeared. Glass needs a matching draw and was absent at two stationary poses. Each pair held the character at its own start location. The precise position varied between boots, so counts across rows are not a quality comparison.

The [history ramp](../../crates/vint-gpu/src/ray_regeneration.rs#L636) keeps the reset frame native while the provider populates its history. The next eight uninterrupted dispatches blend in the result. Temporal checks now include vertical focal changes and roll cuts. Water has an additional confidence term based on weighted absolute RGB disagreement. It limits each correction to 10% of native luminance, with a small near-black floor. The goal is to retain wave detail and limit darkening when camera motion cannot predict the water's motion.

### Canal and patio verification

With Quality selected in `settings.ini`, the updated `vint.exe` bench build (`75b2cad295482d9857c4e4d93bc41c4a1adae75f775cbaf1fe931690d3996541`) reported 1712×960 to 2560×1440. The title's final HUD captures were 3840×2160. A separate house copy and the same private warm cache were used for the walk to the patio glass and the canal ramp. Twelve comparison switches completed. Across 752 GPU sample reports with lighting bindings there were no invalid sample values or unsupported-view warnings.

| Surface | RR / native / RR frames | Changed samples in the two RR frames | Ratios to native |
|---|---|---|---|
| Patio glass | 3471 / 3544 / 3636 | 6,798 and 6,764 | 1.027 and 1.030 |
| Canal water | 11173 / 11278 / 11403 | 10,547 and 10,754 | 0.941 and 0.944 |

Ratios use the sum of the sampled RGB means on eligible pixels in the same frame, before composition. These are separate from the display comparison. Ripples remained visible with mild darkening. In a 435×308 patch of the water at HUD coordinates (1875, 1166), the three mean absolute differences between adjacent SDR pixels were 1.00, 1.05 and 1.03 on a 0–255 scale. These live frames include water motion and the player stood about half a metre from the earlier canal test position. The result is a check for lost detail. Water stays opt-in.

The same walk showed occasional small patches of glass and opaque reflections with large relative excursions during movement. The final adapter also reduces confidence smoothly for those surfaces when weighted RGB disagreement exceeds 10% on glass or 20% on opaque material. These thresholds are relative to local linear light. The adapter has no new absolute brightness clamp or spatial blur. SDR checks cannot establish HDR display quality.

### Pickup and glass verification

The final Quality walk used another isolated save with the same display and cache configuration. The `vint.exe` bench binary had SHA-256 `a50d703db21432e6fc17ab24a968a9fe76577001201ff74e0241243ef563717a`. It completed twelve comparison switches, with zero invalid values in 398 GPU sample reports and no unsupported-view warnings.

| Surface | RR / native / RR frames | Changed samples in the two RR frames | Ratios to native |
|---|---|---|---|
| Patio glass | 3506 / 3538 / 3587 | 6,436 and 6,392 | 1.008 and 1.010 |
| Red pickup, first sequence | 6956 / 7047 / 7154 | 5,166 and 5,097 | 0.987 and 0.988 |
| Red pickup, second sequence | 7596 / 7706 / 7833 | 5,206 and 5,141 | 0.987 and 0.988 |

The pickup's hood and roof reflections looked slightly softer with similar brightness. The close glass still showed reflections of the trees and the player. Among the 52 glass reports with at least 100 eligible samples, the ratio ranged from 0.910 to 1.073. The earlier walk included a reading above 3 on a small patch. The routes and animation differed, so use these observations to guide further checks in motion. The screenshots and GPU reports do not measure flicker or prove a general quality gain.

## Exclusions

The observed distant shadow trace `a1b20bc47e3c9597` applies temporal blending and packs square-root visibility with four auxiliary bits before `17829ac71aab4e8d`. Local light masks at `0ea6fac38d096770` are also packed. The [AMD dominant-light contract](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/denoisers/include/ffx_denoiser.h#L415-L436) requires raw occluder distance, 65504 for a fully exposed ray, light direction, emission and the exact sampling cone half-angle. The observed outputs cannot recover these inputs. Shadows stay with the title. Transmission at `559fb027c6d5b1db` follows a prefilter and two Gaussian passes. It supplies no verified raw indirect specular hit distance. Other transparent surfaces, diffuse lighting and probes also stay native.
