---
id: "ray-regeneration"
title: "FSR Ray Regeneration for reflected light"
kind: "source"
revision: "41fedff7ee28ec9906cee262ccefb0b41e8d48d75f93f8c0b9e53b060dae3d46"
tags: ["image quality","AMD","FidelityFX","Ray Regeneration","reflections","water","glass","shadows","denoising","packaging","F10"]
symbols: ["VINT_RAY_REGENERATION","VINT_RAY_SCOPE","VINT_RAY_RAW","VINT_RAY_VIEW","VINT_RAY_CHECK","VINT_RAY_STABILITY","VINT_FSR_PATH","Denoiser::create","frame_boundary","defer_glass","Surface::in_scope","State::publish","compatible","history_blend","detailAxis","detailMatch","detailResolve","upscale::sizes","FFX_API_EFFECT_ID_DENOISER","RADIANCE_UNIT","ffxDispatchDescDenoiserIndirectSpecular"]
---

# FSR Ray Regeneration for reflected light

See [full renderer Ray Regeneration and Beer](full-renderer.md#ray-regeneration-and-beer) for the native implementation and its validation limits. The controls and checks below apply to regular VINT.

## Using the control

Ray Regeneration starts **off**. In the [launcher](launcher.md), choose Picture and set the reflection surfaces. The [F10 Picture menu](picture-menu.md) can then change the denoiser during play. Default follows the startup request. A direct launch accepts `VINT_RAY_REGENERATION=1`. These controls leave the upscaling, exposure and frame generation preferences intact. After a session uses both FSR frame generation and Ray Regeneration, changing the [upscaler or its preset](frame-generation.md) requires a restart.

| Launcher | `VINT_RAY_SCOPE` | Eligible lighting reads |
|---|---|---|
| Auto | unset or `auto` | Opaque and glass |
| Opaque | `opaque` | Glossy opaque material |
| Glass | `glass` | Matching BreakableGlass reflections |
| Water | `water` | Experimental deferred water |
| All | `all` | All three paths |

An unrecognised scope admits no surfaces. The [frame latch](../../crates/vint-gpu/src/ray_regeneration.rs#L74) clears publications and invalidates history on a change. The SDK contexts can stay warm. A first enable can take longer while VINT creates resources. [Status](../../crates/vint-gpu/src/ray_regeneration.rs#L111) names recently bound consumers. A bound texture can contain only native pixels if nothing in view qualifies.

## Glossy detail with Beer and Ray Regeneration

Turn on both **Beer raw reflections** and **FSR Ray Regeneration** in Picture. Select **All** to include water. Auto covers glossy opaque surfaces such as car paint and metal, plus supported glass. Water stays experimental. These controls leave the global sharpening setting alone.

The [glossy resolve](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl#L447) runs after the existing confidence and RGB disagreement checks, before broad rough-surface filtering. It reads four adjacent pixels from the game's full-resolution reflection history. Each opposing pair needs compatible depth, normal and roughness. Contrast between the two taps supports an edge. A centre spike between equal neighbours has no such support. Move the luminance target away from the pair midpoint by 55% of its distance from that midpoint, clamped to the two tap values. Weight the target by up to 86%. If all four neighbours match the receiver, pull output beyond their range back toward it by up to 70%, allowing 6% headroom at either end.

The [gain limit](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl#L484) scales all colour channels together by at most ±12%. Do not increase absolute RGB disagreement beyond the greater of the previous error or 16% of native luminance, 10% for water. The history ramp applies to the correction. It fades across roughness 0.065–0.16 on opaque and glass, 0.16–0.30 on water. Reset frames and pixels with no accepted denoised candidate gain no detail. The pass adds no textures, history copies, rays or dispatches. A sparse trace can still miss a reflected feature entirely.

For a matched control set `VINT_RAY_VIEW=baseline` at launch. This disables only the new glossy correction. It keeps the selected grid, opaque owner correction and rough-surface option. Leave the variable unset for the new resolve. Check `beer_detail` for each surface in the dispatch log.

### Same-frame comparison on 27 December 2026

The first experiment mixed detail into the denoiser candidate and removed the opaque owner correction. The camera driver stopped after nine views when the position record went stale. The available glossy opaque samples showed **285 → 357** isolated extrema. Discarded that version. The revised [shader](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl) keeps the owner correction, adjusts the resolved signal and limits isolated excursions.

An isolated RX 9070 XT camera sweep completed ten captures with an iterate bench build, SHA-256 `674b330f8beb91071a98503f33c1e29d7ef9d2d51a167d1235cf8fa22abf79a7`. Used 2560×1440, FSR Quality at 1712×960, sharpening 0.4, both masks, All, Beer Half, rough surfaces on and frame generation off. Both attempts used independent copies and verified the original saves and seed. The temporary diagnostic build recorded Rec. 709 luminance immediately before the correction and at the resolve output, together with native luminance and accepted roughness. All 30 readbacks were finite. Restrict opaque to roughness below 0.12 to exclude broad filtering. Use 0.16 for glass and 0.30 for water. Only six views had eligible water.

| Surface | Eligible pixels | Edges | Mean edge contrast before → after | Isolated extrema before → after | Mean luminance change |
|---|---:|---:|---:|---:|---:|
| Glossy opaque | 6,854 | 97 | 0.572 → 0.636 | 52 → 47 | −0.92% |
| Glass | 545,593 | 8,112 | 0.643 → 0.775 | 2,774 → 2,024 | −4.05% |
| Water | 18,609 | 208 | 0.871 → 0.894 | 63 → 58 | +0.29% |

For each horizontal or vertical run of four eligible pixels, require native endpoint mean above 0.01, endpoint difference above 55% of that mean, and the two outer absolute steps together below 35% of the endpoint difference. Divide the signed middle output step by the signed native endpoint difference and clip to [−1, 2] before averaging. Count a centre more than 1.35 times as bright or dim as **all four** eligible direct neighbours, requiring the brighter side above 0.01. This can include real point highlights.

Glass moved from 106.9% to 102.6% of native luminance. In nearly uniform glass regions the mean absolute deviation from the two opposing neighbours' average rose slightly, from 0.439% to 0.450% of local native light. The evidence supports stronger edges and fewer large excursions in these views. It does not measure temporal flicker, final display sharpness or FPS. Check moving car paint, independent wave motion, HDR and the Full grid separately. The temporary full-resolution readbacks are absent from the production adapter.

## Experimental opaque ray reconstruction

Picture → Beer raw reflections (`VINT_RAY_RAW=1`, default off) selects an [opaque shader variant](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl) at launch. This directional path requires a scope that includes opaque surfaces. VINT already reads unfiltered radiance and hit distance. This variant borrows LMB's owner offsets, traced-ray rejection, sky miss handling and inverse-depth plane test. It takes the normal from the traced receiver. A private R32_UINT texture retains the packed vector and owner bits through AMD denoising. The low 24 bits hold the sampled GGX facet in world space. The game's spatial filter `ff6fdf23ce0b9048` reflects the owner's camera ray about it in both places it reads it. The [adapter](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl) does the same to recover the ray. For a neighbour, reconstruct the hit relative to the camera and compare the receiving and source GGX lobes. A sky miss keeps its direction. Reject incompatible planes, normals and materials before weighting. Search eight more cells only for holes. Compress luminance relative to native history while averaging and limit isolated bright samples. This is a local estimate because the title exposure binding is unverified.

Owners and interpolated pixels use the same glossy detail estimate. The opaque adapter first restores up to 40% of the raw residual at an owner, bounded per channel to a final correction of 20% of the brighter local or filtered luminance and fading by roughness 0.12. The filtered signal fades from 0.065 to 0.20, with a wider disagreement tolerance for direct owners. Invalid rays, provider passthrough without a usable neighbour and reset frames retain native history. The game's trace grid stays at half render dimensions.

With Beer enabled, Picture → Beer reflection resolution defaults to Half. Full (`VINT_RAY_FULL=1`) selects a matching raw ray per render pixel before the AMD dispatch. Preserve actual owners, compare GGX weights for neighbours and move a finite hit to the receiving pixel's coordinate system. Reject incompatible depth, normals and roughness. Unsupported pixels retain the game's reconstruction. At 1440p Quality the opaque AMD input grows from 856×480 to 1712×960. This quadruples denoiser pixels without adding new traced rays. Glass and water keep their original sizes.

Picture → Beer rough surfaces (`VINT_RAY_ROUGH=1`) extends the guided opaque path in Half and Full. The [broad resolve](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl#L523) fades in across roughness 0.12–0.22 and out across 0.29–0.38. It adds a limited denoised contribution where a valid ray exists. Even without a ray, a compatible 3×3 neighbourhood can stabilize native radiance. Plane, normal and material checks protect edges. A local variance bound limits isolated spikes. A separate full-size jitter-corrected receiver lookup validates previous depth, normal and roughness. Clip prior colour to local statistics and fade it on fast movement and lighting changes. Cuts, interrupted resolves and missing history restart from native. Legacy and inspection views bypass this option.

The private offset and previous colour cost 12 bytes per render pixel before alignment, about 18.8 MiB at 1712×960. The resolve copies its output after prior reads on the same queue. In bench audit, used includes broad-only changes while filtered requires an input denoiser delta. The [floor measurements](effects.md) cover Full. A separate Half walk on the iterate bench build completed with rough reconstruction and both masks active, without the temporary buffer readbacks. It verified integration only. Check moving scenes and matched release timing before promoting either default.

For moving opaque pixels, compare title velocity with the camera projection. Above a half-pixel difference, look up the previous geometry with both jitter offsets. Accept previous depth only within a depth envelope on matching normals and roughness. Otherwise keep camera-derived depth motion. The geometry snapshot is private to the current work allocation. Reset frames bypass it. During [memory recovery](memory.md) the renderer releases the work at a frame boundary and resumes with fresh history.

Use `VINT_RAY_VIEW=legacy` at launch for the older half-grid, non-directional resolve with the same R32 allocation. Leave it unset for the experimental guided resolve. With bench enabled, `native`, `raw`, `filtered`, `owner`, `distance`, `roughness`, `normal` and `confidence` replace the opaque lighting input for inspection. Raw and filtered show one sample per 2×2 block in Half mode and one per render pixel in Full mode. Distance is log-scaled. The game's lighting still modulates these views. Do not score diagnostic captures as normal output. Check `beer_raw` and `beer_view` on the opaque dispatch log.

The [GPU probes](../../crates/vint-gpu/src/ray_regeneration/beer_tests.rs) cover finite-hit parallax, sky direction, curved receivers, bounded highlight recovery, moving depth, occlusion and material rejection, and luminance round trips. The D3D12 probes passed on the development machine. A bench launch recorded the full-size provider, bound opaque lighting and kept the original glass grid. Compare legacy and guided at the same exposure and pose on parked and moving glossy vehicles. Check roughness and hit distance against the producing shaders before changing their decoding. Check floor sparkles, thin edges and camera resets, then measure matched GPU time. Earlier Radeon results below predate directional reuse.

Until 28 December 2026 the adapter read the packed facet as the ray direction. The two agree only head-on, which is how the original probes looked at the surface. An angled probe now covers this. In a calculation with a flat surface viewed at 45°, roughness 0.05 and a neighbour 1 cm away on each axis, the average reuse weight was 0.98 with the old reading and 0.20 with the correct one. Beer captures and timings from before that date used the old reading, including the 27 December comparison above. The corrected version accepts fewer neighbours, so more pixels can fall back to the game's reconstruction. Picture walks through the first house on 29 December, one with half-rate and one with full-rate Beer, showed no visible fault on the floor reflections. Wet streets, water and car paint up close have not been checked. Glass and water do not use this lookup, and whether their packed vectors mean the same is unverified. They reject a ray whose packed vector lies more than about 26° from the surface normal.

The [descriptor heaps](../../crates/vint-gpu/src/ray_regeneration/gpu.rs) cache private views for the lifetime of a surface's images. Resizing drops the pool and recorded lists hold their previous resources until retirement. The title descriptors are rewritten each time. A reused heap avoids 12 private view writes per normal signal (13 with audit), plus two owner views and one previous geometry view for raw opaque. These counts describe CPU calls and do not measure frame time. The raw resolve may add GPU cost. Check glossy edges, missing rays, moving highlights and reset frames against the standard adapter before changing defaults.

### Radeon check on 26 December 2026

The initial two [indoor walks](walking.md) lacked complete startup cache evidence. After precompiling the private cache, release bench SHA-256 `1c31ae136b18d8b7f240096e3e6a70a247cd1cf907070a59f37f630a8ded468e` ran raw then standard on an RX 9070 XT, 2560×1440, FSR Quality, adaptive mips and generation off. Ray Regeneration and the free-roam rain fix were on in both arms. Both warm runs loaded 5,776 pipeline blobs with no misses, refusals or flagged rows. Each used an independent copy and verified the source and seed afterward.

| Opaque adapter | Presents | FPS | Mean ms | p95 ms | Matched FPS |
|---|---:|---:|---:|---:|---:|
| Raw | 542 | 38.84 | 25.75 | 29.48 | 38.96 |
| Standard | 549 | 39.23 | 25.49 | 28.65 | 39.28 |

One pair does not establish a speedup. Both arms used cached private descriptors. A separate [GPU audit](../../crates/vint-gpu/src/ray_regeneration/audit.rs) counted 932 filtered opaque samples across 98 grids of 25,680 sites, 925 changed and zero invalid. This scene exercises very little of the opaque path. Keep the variant opt-in and check motion on a wet street with glossy surfaces before considering wider coverage. These measurements preceded the overlay appearance changes.

## Signed runtime and release verification

The [local packager](../../tools/package_vint.py) pins the [AMD SDK 2.4.0 denoiser](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_denoiser_dx12.dll), the matching [notices](../../release/bin/fsr/FidelityFX-SDK-LICENSE.md) and a reviewed set of runtime dependencies. The signed denoiser DLL version is 1.2.1.4555. Its SHA-256 is `4ca5182d5c8a855441e0c82673716e4776f9afcfadfdb4225d2fc6113b0f853c`. Keep all four AMD DLLs in `bin/fsr`. Set `VINT_FSR_PATH` to its absolute path on direct launches. The [shared loader](../../crates/vint-gpu/src/ffx.rs#L377) caches the first load in the process. Avoid competing copies beside the executable.

Use the [inventory script](../../tools/inspect-fsr-package.ps1) against both folders before loading. Check valid AMD signatures and reviewed hashes. Review package means the inventory is complete and still requires a device check. The [DX12 integration](../../crates/vint-gpu/src/ray_regeneration.rs#L299) requests indirect specular alone. It enumerates effect `0x50000` and requires the exact 1.2.1 name and provider `0x7456000100402001`. The generic created-version query returned a blank ID and null name on this machine. VINT pins the enumerated version, rejects conflicting identities and requires an effect-specific response for maximum radiance. The [ABI tests](../../crates/vint-gpu/src/ray_regeneration.rs#L1781) use the [2.4.0 public header](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/denoisers/include/ffx_denoiser.h).

## Where the signal goes

The [extent gate](../../crates/vint-gpu/src/ray_regeneration.rs#L464) requires an exact half-resolution ray grid. Once an upscaler dispatch is available, the geometry must match its **render** size, including 16-pixel padding. A smaller auxiliary view with the same aspect ratio stays native. The gate accepts near-16:9 outputs from 1280×720 through 3840×2160 and aligned render buffers at least 640×360. Before the first dispatch it accepts only the original two verified layouts, 1712×960 and 2560×1440. See the [preset tests](../../crates/vint-gpu/src/ray_regeneration.rs#L1636) for all five 1440p presets.

For an **Unsupported view** report, look for `Ray Regeneration kept title lighting`. Its `channel`, `frame`, `why` and `upscaler` fields identify the failing path and the last render and output dimensions. Check the actual `max_render` and `max_upscale` log lines too. A recognized view alone is insufficient. The descriptor type, format, sample count, mip count, extent, camera and consuming resource must also agree.

| Path | Producer and checks | Consumer |
|---|---|---|
| Opaque | Read the [original ray inputs](../../crates/vint-gpu/src/ray_regeneration.rs#L967) at `ff6fdf23ce0b9048`. Match metadata at `71883e40620a567a` and the same history image at `6fad2980c2774c90`. | Lighting table 0 entry 57 |
| Water | [Late resolve](../../crates/vint-gpu/src/ray_regeneration.rs#L991) `9a33a94e28209a2f`, radiance 1.13, output 1.16, water geometry and surface depth | Four matched deferred shaders, entry 58 |
| Glass | `34992f2b65a789a5`, radiance 1.14, output 1.17, pane guide 0.117. Compact one traced ray in each unambiguous 2×2 block of the sparse grid. | 24 explicit BreakableGlass variants, entry 154 |

The isolated shader catalog had 189 pixel programs declaring an SRV at entry 154. Only 24 belonged to the inspected BreakableGlass family, including intact, bump mapped, cracked and fire variants. Each translated program sampled RGB from a float Texture2D at table 0 byte 4928, LOD 0. Static coverage of these variants does not imply every one has appeared in a live capture. Generic transparent materials and transmission are separate paths.

The [adapter](../../crates/vint-gpu/src/ray_regeneration/opaque.hlsl) writes private inputs, [dispatches the SDK](../../crates/vint-gpu/src/ray_regeneration.rs#L707) and reconstructs a private lighting texture with depth, roughness and normal checks. Keep native RGB9E5 for missing, ambiguous, very rough or invalid samples. The [AMD signal contract](https://gpuopen.com/manuals/fsr_sdk/techniques/denoising/) needs hit distance in input alpha. The observed provider preserves destination alpha. Only filtered RGB is consumed. The game still applies its lighting response and writes its own history. This approach retains native GPU work for instant fallback.

A constant 128-unit linear scale around the denoiser prevented disproportionate green loss on bright test patches. Only radiance changes units. Hit distances, normals, depth and albedo are independent. Standard opaque uses title screen motion with camera-derived depth motion. Beer can also use the matched previous receiver depth. Water reprojects by camera motion alone. Its title resolve binds no velocity either.

## Guides, motion and limits since 28 December 2026

These changes apply to the standard adapter without any Beer option. **None has been seen in the game or timed yet.**

- **Normals.** Every surface now passes its own normal to the SDK. The opaque adapter used to pass the sampled facet and drop rays more than about 26° from the surface normal, so rough surfaces lost valid rays.
- **Reflectance.** The guide uses AMD's fit of the GGX directional albedo with roughness. The earlier Schlick term overstated grazing reflectance on rough surfaces.
- **Glass motion.** The title's glass resolve reads opaque velocity (table 0 entry 66) and depth (entry 94), and follows them where that surface lies within 12.5% of its distance from the pane. The adapter does the same, which covers a car window in front of its cabin. Elsewhere, and if either texture is missing or has another format, it keeps camera motion. The depth is the `R32_FLOAT_X8X24_TYPELESS` view of a texture that also holds stencil, unlike the single-plane depth at the water resolve. `object_motion` in the dispatch log reports whether both were bound, and one line starting "Ray Regeneration glass follows the camera only" describes both entries when they were not.
- **Opaque limits.** The denoised result now fades out across roughness 0.065–0.20 instead of 0.048–0.12. Full trust extends to 35% disagreement with the native reconstruction instead of 20%, with a slower rolloff. Guided Beer already used these values for neighbours. `VINT_RAY_VIEW=legacy` restores the old standard limits for a matched comparison. Glass and water limits are unchanged, because sparse panes can mix in a bright neighbour and water darkened in the December check.

An [offscreen test](../../crates/vint-gpu/src/ray_regeneration/denoiser_tests.rs) runs the adapter on synthetic surfaces and checks the normal, albedo and motion it writes.

### Stability bias

The provider's default matched 1.0. VINT sets 0. The same test file runs the signed SDK on 8-pixel stripes (0.2 and 0.8) at 512×288 for 40 frames and scores the last 16 against the clean image. It ran on an RX 9070 XT with an iterate bench build. Values are root mean square error.

| Reflection | Ray noise | Bias 0 | Bias 0.5 | Default |
|---|---:|---:|---:|---:|
| Still | ±10% | 0.059 | 0.164 | 0.260 |
| Still | ±60% | 0.106 | 0.177 | 0.269 |
| Moving 1 pixel a frame | ±10% | 0.178 | 0.208 | 0.346 |
| Moving 1 pixel a frame | ±60% | 0.209 | 0.227 | 0.339 |

Frame-to-frame change on still stripes rose from 0.001 at the default to 0.003–0.005 at 0. On moving stripes 0 also changed least. Keep 0. This is a mirror-like synthetic surface, so check broad highlights in the game before generalising.

### SDK diagnostics in bench builds

| Variable | Effect |
|---|---|
| `VINT_RAY_CHECK=1` | Turns on AMD's validation and sends its messages to the log. It costs time. Do not measure with it. |
| `VINT_RAY_VIEW=amd`, `amd-0` to `amd-11` | Replaces the opaque lighting input with the SDK's debug overview or one viewport. The game's lighting still multiplies it, so look at glossy surfaces. |
| `VINT_RAY_STABILITY=0` to `1`, or `default` | Overrides the stability bias. |

With validation on, the generic provider query returns a parameter error. VINT accepts that only in this mode and still requires the pinned ID and the effect-specific reply. The offscreen check drew no complaint from validation about its synthetic inputs.

[Publication](../../crates/vint-gpu/src/ray_regeneration.rs#L1193) requires a matching resource in the same frame. [Glass](../../crates/vint-gpu/src/ray_regeneration.rs#L1297) can record its draw before the producer records, even though it executes later. Leave a valid native descriptor in the list's private slot. At submission, retarget only after the matching producer, retaining resources through the consumer fence. Do not alter a shared descriptor or title texture.

## Binding lifetime and diagnostics

Each surface keeps [up to eight reusable descriptor sets](../../crates/vint-gpu/src/ray_regeneration.rs#L801). The open pass and recorded command list retain their references until work retires. A unique reference is required before rewriting the heap. When all entries are busy, allocate another set without adding a ninth cached entry. Preserve this rule across a preset change.

For a delayed glass retarget, [record the final descriptor write](../../crates/vint-gpu/src/ray_regeneration.rs#L1327) in the diagnostic mirror. A discrepancy in this mirror can be a missing diagnostic update. Verify the consumer and GPU retirement before treating it as proof of a stale resource. In an isolated six-switch check, correcting the mirror removed 75 apparent stale reads. A separate device removal still occurred on a build that reused the heaps. Pooling is an allocation change and does not establish the cause of device removal.

## Isolated RX 9070 XT checks on 14 December 2026

Used independent house save copies, a copied cache, adaptive retention, SDR, no frame generation, FSR 4.1.2 Quality and a bench build under the warm executable name. The image comparison binary SHA-256 was `c50993f3b7fb6ab3ae398fec85881a90e9a62276e53aa4357bf28b9250482058`. This precedes the automatic water exclusion and the monochrome theme used at the time. Quality checks are separate from the [performance baseline](indoor.md).

The [bench hook](../../crates/vint-hle/src/benchfly.rs#L555) accepts `VINT_PICTURE_CAPTURES=1` on the isolated house driver. A `picture-native` marker suppresses the opted-in path. Remove it for the provider. After settling the camera and waiting for history, request sequential `picture-001` etc. Compare native, provider, native and provider again. [GPU samples](../../crates/vint-gpu/src/ray_regeneration/audit.rs) inspect one in 64 pixels after fence retirement. Counts show actual substitutions in a 25,680-point grid. They do not score quality.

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

The [history ramp](../../crates/vint-gpu/src/ray_regeneration.rs#L831) keeps the reset frame native while the provider populates its history. The next eight uninterrupted dispatches blend in the result. Temporal checks now include vertical focal changes and roll cuts. Water has an additional confidence term based on weighted absolute RGB disagreement. It limits each correction to 10% of native luminance, with a small near-black floor. The goal is to retain wave detail and limit darkening when camera motion cannot predict the water's motion.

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
