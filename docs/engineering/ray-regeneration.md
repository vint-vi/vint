---
id: "ray-regeneration"
title: "FSR Ray Regeneration for reflected light"
kind: "source"
revision: "7f9a30373fc712ffde3bdec0cd7f7dc26ae4c5e5"
tags: ["image quality","AMD","FidelityFX","Ray Regeneration","reflections","water","glass","shadows","denoising","packaging","F10"]
symbols: ["VINT_RAY_REGENERATION","VINT_RAY_SCOPE","VINT_FSR_PATH","Denoiser::create","frame_boundary","defer_glass","Surface::in_scope","State::publish","FFX_API_EFFECT_ID_DENOISER","RADIANCE_UNIT","ffxDispatchDescDenoiserIndirectSpecular"]
---

# FSR Ray Regeneration for reflected light

## Using the control

Ray Regeneration starts **off**. In the [launcher](launcher.md), choose Picture and set the reflection surfaces. The [F10 Picture menu](picture-menu.md) can then change the denoiser during play. Default follows the startup request. A direct launch accepts `VINT_RAY_REGENERATION=1`. These controls do not change upscaling, exposure or frame generation.

| Launcher | `VINT_RAY_SCOPE` | Eligible lighting reads |
|---|---|---|
| Auto | unset or `auto` | Opaque and glass |
| Opaque | `opaque` | Glossy opaque material |
| Glass | `glass` | Validated glass shader only |
| Water | `water` | Experimental deferred water |
| All | `all` | All three paths |

An unrecognised scope admits no surfaces. The [frame latch](../../crates/vint-gpu/src/ray_regeneration.rs#L73) clears publications and invalidates history on a change. The SDK contexts can stay warm. A first enable can take longer while VINT creates resources. [Status](../../crates/vint-gpu/src/ray_regeneration.rs#L103) names recently bound consumers. A bound texture can contain only native pixels if nothing in view qualifies.

## Signed runtime and release verification

The [local packager](../../tools/package_vint.py) pins the [AMD SDK 2.4.0 denoiser](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_denoiser_dx12.dll), the matching [notices](../../release/bin/fsr/FidelityFX-SDK-LICENSE.md) and a reviewed set of runtime dependencies. The signed denoiser DLL version is 1.2.1.4555. Its SHA-256 is `4ca5182d5c8a855441e0c82673716e4776f9afcfadfdb4225d2fc6113b0f853c`. Keep all four AMD DLLs in `bin/fsr`. Set `VINT_FSR_PATH` to its absolute path on direct launches. The [shared loader](../../crates/vint-gpu/src/ffx.rs#L377) caches the first load in the process. Avoid competing copies beside the executable.

Use the [inventory script](../../tools/inspect-fsr-package.ps1) against both folders before loading. Check valid AMD signatures and reviewed hashes. Review package means the inventory is complete and still requires a device check. The [DX12 integration](../../crates/vint-gpu/src/ray_regeneration.rs#L227) requests indirect specular alone. It enumerates effect `0x50000` and requires the exact 1.2.1 name and provider `0x7456000100402001`. The generic created-version query returned a blank ID and null name on this machine. VINT pins the enumerated version, rejects conflicting identities and requires an effect-specific response for maximum radiance. The [ABI tests](../../crates/vint-gpu/src/ray_regeneration.rs#L1249) use the [2.4.0 public header](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/denoisers/include/ffx_denoiser.h).

## Where the signal goes

These are observations for the measured build and the main 16:9 view. The [extent gate](../../crates/vint-gpu/src/ray_regeneration.rs#L361) accepts 1712×960 or 2560×1440 with a matching half-resolution trace. Live evidence below uses FSR 4.1.2 Quality at 2560×1440. Treat Native AA as a separate visual check.

| Path | Producer and checks | Consumer |
|---|---|---|
| Opaque | Read the [original ray inputs](../../crates/vint-gpu/src/ray_regeneration.rs#L660) at `ff6fdf23ce0b9048`. Match metadata at `71883e40620a567a` and the same history image at `6fad2980c2774c90`. | Lighting table 0 entry 57 |
| Water | [Late resolve](../../crates/vint-gpu/src/ray_regeneration.rs#L683) `9a33a94e28209a2f`, radiance 1.13, output 1.16, water geometry and surface depth | Four matched deferred shaders, entry 58 |
| Glass | `34992f2b65a789a5`, radiance 1.14, output 1.17, pane guide 0.117. Compact one traced ray in each unambiguous 2×2 block of the sparse grid. | `5630e9f88a7bf24d`, entry 154 |

The [adapter](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl) writes private inputs, [dispatches the SDK](../../crates/vint-gpu/src/ray_regeneration.rs#L483) and reconstructs a private lighting texture with depth, roughness and normal checks. Keep native RGB9E5 for missing, ambiguous, very rough or invalid samples. The [AMD signal contract](https://gpuopen.com/manuals/fsr_sdk/techniques/denoising/) needs hit distance in input alpha. The observed provider preserves destination alpha. Only filtered RGB is consumed. The game still applies its lighting response and writes its own history. This approach retains native GPU work for instant fallback.

A constant 128-unit linear scale around the denoiser prevented disproportionate green loss on bright test patches. Only radiance changes units. Hit distances, normals, depth and albedo are independent. Stability bias 0 preserved more detail than the provider default in a stripe test. Schlick reflectance guides are approximate. Opaque uses title screen motion with camera-derived depth motion. The water and glass adapters reproject by camera motion, without per-object velocity.

[Publication](../../crates/vint-gpu/src/ray_regeneration.rs#L833) requires a matching resource in the same frame. [Glass](../../crates/vint-gpu/src/ray_regeneration.rs#L937) can record its draw before the producer records, even though it executes later. Leave a valid native descriptor in the list's private slot. At submission, retarget only after the matching producer, retaining resources through the consumer fence. Do not alter a shared descriptor or title texture.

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

## Exclusions

The observed distant shadow trace `a1b20bc47e3c9597` supplies packed filtered visibility and auxiliary bits to `17829ac71aab4e8d`. Local light masks at `0ea6fac38d096770` are also packed. Neither check established a single directional light's raw occluder distance, fully exposed sentinel and matching light parameters required by AMD dominant-light visibility. Shadows stay with the title. Transmission at `559fb027c6d5b1db`, other transparent surfaces, diffuse lighting and probes remain untouched.
