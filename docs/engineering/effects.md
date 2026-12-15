---
id: "effects"
title: "Picture controls, temporal history and FSR Ray Regeneration"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["image quality","depth of field","circle of confusion","autofocus","vignette","TAA","heat haze","motion blur","reflections","RT denoising","FSR Ray Regeneration","jitter","temporal history"]
symbols: ["VINT_DOF","VINT_VIGNETTE","VINT_TEMPORAL_AA","VINT_HEAT_HAZE","temporal_aa","heat_haze","taa","motion_blur","motion_blur_scale","motion_blur_limit","screenfx::from_env","nodof::disabled_container","temporal_aa::disabled_container","heat_haze::disabled_container","picture_program::variant","reset_frame","DispatchUpscale","ffxDispatchDescDenoiserIndirectSpecular"]
---

# Picture controls, temporal history and FSR Ray Regeneration

The original study used [indoor captures](indoor.md) through profile 4 and read-only inspection of the installed title on 14 December 2026. The first table records that historical state. Later sections describe the current [Picture menu](picture-menu.md) and separate quality checks. The [design notes](picture-design.md) explain how to qualify additional effects.

## What the indoor view used

All 17 valid launches through profile 4 had identical `settings.ini` contents, FSR 4.1.2 Quality at 1712×960 into 2560×1440, sharpening 0.2 and frame generation forced off. The five detailed profiles matched the same programs for the six effects below. Counts are distinct program identities, so a shared resolve can appear in more than one row.

| Effect | Direct evidence | What remains open |
| --- | --- | --- |
| Depth of field (DoF) | Three autofocus programs and nine programs in Vint's DoF list, including a DoF-aware temporal resolve. No disable request. | How much foreground or background blur was visible in this view. |
| Vignette | VINT installed its screen-effects hook and loaded the composite replacement that suppresses dark corners in all 17 launches. | Whether any other overlays darken the frame edges. |
| Temporal anti-aliasing (TAA) | The title restored mode **2** after its reset. Three temporal utilities ran before FSR. None of four separately named TemporalAA programs appeared. | Which output supplies each later consumer and how much history reaches FSR. The trace cannot establish two full AA passes. |
| Heat haze | A heat-haze draw, a dilation draw and a shared indirect scattering dispatch ran. | Whether the sampled pixels had any heat distortion indoors. |
| Motion blur | The first renderer settings application changed the title from on to off. None of eleven motion-blur-labelled programs appeared. | The enabled path, including motion masks and any residual smearing from temporal reconstruction. |
| RT denoising | Eight `sr_denoising` programs, one packed shadow-mask filter and one alpha-transmission filter ran. | Which resources contain raw rays, hybrid results, material data and history. These labels alone cannot identify a compatible denoiser input. |

## How the evidence was obtained

Read the title's named [SGD5 records](../../crates/vint-game/src/sgd5.rs#L74) in memory. Check the unpacked DXBC signature and declared length. Match [Vint's original container hash](../../crates/vint-gpu/src/pipeline.rs#L100) to the program IDs in the [GPU profile](../../tools/gpu_profile.py#L296). The scan found 26,503 named records with 25,889 distinct full BLAKE3 digests. No two different digests shared the first 16 hex digits in this scan. Six digests had multiple names. Keep aliases together and leave unknown IDs unresolved. Repeat the collision check on each title update.

Profile 4 matched 2,059 of 2,062 distinct stage IDs. Use the pixel or compute program for the effect counts. A [GPU marker](../../crates/vint-gpu/src/cardzones.rs#L302) can group commands, and an indirect command can cover no pixels. A replacement retains the original ID, so check the loaded variant separately. Keep title-derived names, tables and captures [outside Git](../../crates/vint-core/src/policy.rs).

Of 522 presents, 521 [FSR markers](../../crates/vint-gpu/src/fsr.rs#L591) lay fully inside the GPU window. All 520 complete intervals between them had the same order of selected graphics-queue post-processing markers. Reading around the FSR boundary gives this sequence.

1. Surface reconstruction, disocclusion detection, autofocus depth reductions, lens parameters and a dual-output temporal resolve aware of DoF.
2. Heat haze and dilation, DoF tile classification, diffusion downsampling and upsampling, then scattering with heat haze.
3. Colour and circle-of-confusion downsampling, boundary prefilter, main blur and indirect blend, then FSR.
4. Mask dilation, hair processing, bloom including a history-labelled stage, exposure, flares, grading and the final composite with the vignette control.

This is execution order. Proving a dependency requires the resource, view, subresource and frame written by the producer and read by each consumer.

## Live picture settings

[F10 → Picture](picture-menu.md) distinguishes the requested choice from the last matching pass. Default follows the launch choice for Vint's shader controls. The [frame boundary](../../crates/vint-gpu/src/picture.rs) publishes the selection. The [pipeline selector](../../crates/vint-gpu/src/pipeline/variants.rs) keeps the original host pipeline alive and prepares additional variants for eligible programs. Unknown programs, a failed variant or an unsupported combination keep the corresponding original behaviour. A selected program can still cover no visible pixels.

## Depth of field

DoF starts enabled unless explicitly disabled. The [classic launcher](../../release/vint.ps1) now passes both `VINT_DOF=on` and `VINT_DOF=off` as appropriate. Earlier versions omitted Off and left the effect active on a clean launch. The [private variant](../../crates/vint-gpu/src/nodof.rs#L63) zeroes the recognised circle-of-confusion clamps on eligible programs. Classification, autofocus and blur can still run. Preparing the variant can log clamp counts while DoF is on. Check the selected pipeline separately and compare near/far focus, hair and silhouettes.

Four of the 23 DoF candidates also support the scene history control. For those, VINT prepares separate DoF, history and combined variants. The combined variant verifies and edits the original temporal program first, then applies the DoF clamps to that copy. A combined edit cannot overwrite the original program dump.

## Vignette

On the supported title build, the [screen-effects hook](../../crates/vint-hle/src/screenfx.rs) temporarily neutralises vignette intensity, requested vignettes and edge gradients during the settings build. It restores the inputs afterwards and leaves grain and flares alone. The [composite selector](../../crates/vint-gpu/src/shader_replace.rs) uses the same preference for the [default](../../shaders/replace/7c649c422f6208e4.pixel.hlsl) and [title-vignette](../../shaders/replace/vignette/7c649c422f6208e4.pixel.hlsl) shaders. VINT defaults to suppressed corners. Launch with `VINT_VIGNETTE=on` or select On in Picture to request the game's shading. Compare corners and centre at stable exposure.

## Motion blur

The [Picture settings](../../crates/vint-game/src/settings.rs) include the title's `motion_blur` switch and the live `motion_blur_scale` and `motion_blur_limit` values, whose title defaults are 1 and 16. The switch uses the [renderer settings manager](../../crates/vint-hle/src/settings.rs) and takes effect on a renderer reset. Default delegates to the title. The original indoor measurements used Off. Check a fixed pan and the first stationary frames afterwards to distinguish blur from temporal trails. Keep motion vectors for other effects.

## Temporal anti-aliasing

**Scene TAA** (`temporal_aa`, launch default `VINT_TEMPORAL_AA=on`) controls the title's pre-upscale scene-colour history. The [eight recognised resolves](../../crates/vint-gpu/src/temporal_aa.rs#L11) have a common reset check. When a previous sample would be usable, Off forces the existing current-sample path by [changing one unsigned comparison](../../crates/vint-gpu/src/temporal_aa.rs#L42). Neighbourhood filtering, DoF weighting, disocclusion and output formats stay in the shader. The title continues writing fresh history. On resumes accumulation with the most recent available data.

In the 1440p Quality captures, the active DoF-aware resolve read 1712×960 scene colour and a previous 856×480 history. Its two 856×480 outputs matched byte for byte in all 27 central crops. The first matched the diffusion downsample input and the next frame's history. The second was bound again as an output in the later scattering dispatch. This identifies **half-resolution scene history**. It does not demonstrate a second full-screen AA pass.

The [upscaler selection](../../crates/vint-gpu/src/dlss.rs#L64), camera jitter and mirror AA remain independent. With FSR enabled, FSR still performs temporal reconstruction. The legacy integer `taa` controls a separate renderer mode. Leave it at `default` with FSR. The launcher's previous persistent 0 caused black or blurred frames. The [transient reset](../../crates/vint-hle/src/settings/menu.rs) still uses a temporary 0 followed by restoration. Do not use that reset to disable scene history.

## Heat haze

**Heat haze** (`heat_haze`, launch default `VINT_HEAT_HAZE=on`) targets the regular above-water mask. The [off variant](../../crates/vint-gpu/src/heat_haze.rs#L29) neutralises the four weights after the producer has accounted for the previous frame, before the output format conversion. Zero remains zero through the weighted dilation maxima. The four calibrated intensity bands had zero lower values in all three captures. The unmodified scattering program handles displacement, its motion correction, fog and diffusion. The underwater producer has a different identity and receives no edit. On lets the regular mask accumulate from the current view again.

The 320×180 RGBA8 producer and its 320×180 BGRA8 dilated target were tracked into the shared scattering program. Of 14,400 texels per 160×90 crop, 937–1,273 had a nonzero channel at the producer and 1,218–1,828 after dilation. In every crop the first mask matched the dilation input and the second matched the scattering input exactly. A nonzero mask identifies a useful test view. The final distortion also depends on distance, surface eligibility and strength.

## Repeating the scene history and heat checks

Use a fresh isolated save with the [capture policy](capture.md). The read-only control captures used a warm driver identity, `diagnostics,bench`, FSR 4.1.2 Quality at 2560×1440 and frame generation off. Record three stationary views, including a sunlit street, using the following [pass recorder](../../crates/vint-gpu/src/passrec.rs) controls.

```powershell
$env:VINT_RECORD = '0ae87df57872cddb,a9f81cb27f8acf70,731a39171b568298,c89f7bd38af4f529,4edee813f2d43b22,f987c56098b9faff'
$env:VINT_RECORD_FIRST = '1'
$env:VINT_RECORD_COPIES = '144'
$env:VINT_RECORD_RING_MB = '1024'
$env:VINT_RECORD_CONSTANTS = '512'
$env:VINT_RECORD_CROP = '0.25,0.25,0.5,0.5'
```

Read full target dimensions from the recorder index. The crop headers contain only the copied extent. Remove row padding before comparing. Follow matching resources through the resolve's table 1 entries 7 and 8, first diffusion read at 1.0 and next-frame history at 1.3. The regular mask goes through render target 0, dilation at 1.0 and the indirect scattering read at 1.2. The reference covers three nine-frame windows and 24 within-window history transitions. Binary SHA-256 is `f3818460b49a837ac78a07714106fb62ee9c4a00a8b77e88438868a4d30471ec`. SHA-256 of the three original index files concatenated chronologically is `4f2d2551e70d3c1d94a2fecf5a3fa45d4a09349661ce27696a4ed672aea04a3a`.

The [variant builder](../../crates/vint-gpu/src/picture_program.rs#L32) verifies the full container digest, stage, native code, export compatibility and exact round trip of each private edit. A private translation check covered all eight scene variants, four joint scene/DoF variants and the regular heat variant. Across the eight scene-only variants, host disassembly differed by exactly one comparison in each case. The heat variant retained all four output channels and exported zero for each.

### Live validation on 14 December 2026

A separate isolated run used the same six watches, render scale and crops. Ray Regeneration was off. Seven record requests yielded five complete nine-frame windows. Correlate the recorded frame numbers with the logged picture selections, since two requests produced no separate window. Heat, Scene TAA and DoF began enabled.

| Present range | Settings changed from launch | Active heat texels per frame, raw / dilated | Scene samples outside the current colour range |
| --- | --- | --- | --- |
| 4958–4966 | None | 690–698 / 1,046–1,058 | 80,503 |
| 5123–5131 | Heat off | 0 / 0 | 84,554 |
| 5341–5349 | Scene TAA off | 666–668 / 1,164–1,180 | 0 |
| 5574–5582 | Scene TAA and DoF off | 835–841 / 1,423–1,436 | 0 |
| 5807–5815 | All restored | 1,713–1,723 / 2,063–2,105 | 48,064 |

The current-only path averages scene samples with nonnegative weights. For each of 912,492 interior pixels per window, compare the decoded RGB9E5 output to the channel minima and maxima of its current 3×3 neighbourhood. Build each neighbourhood from 2×2 averages of the linear scene input. Exclude a one-texel border, allow 0.55 output quantisation steps plus the larger of 0.000001 and 0.01% of the local maximum, and count pixels with any channel outside the range. A value within the range alone cannot prove history was absent. The two zero counts corroborate the verified shader selection and the positive counts on restoration. Both output copies, diffusion input and next-frame history stayed consistent throughout. The views changed during the run, so these counts establish functional switching, without ranking image quality. The underwater path and other seven scene variants were not exercised live.

The integrated test binary SHA-256 is `f4e17196893d76d8a973433315e57baa06453a540687132fc58b74792c23a8b9`. SHA-256 of its five recorder index files concatenated chronologically is `af4370ff61e6af6e37b951ad04463fb4b31cd78b4133a4e9b0b2cc336afbb053`.

## RT denoising and Ray Regeneration

VINT now bundles AMD's **FSR Ray Regeneration 1.2.1** provider for selected indirect specular lighting. See [Ray Regeneration for reflected light](ray-regeneration.md) for the signed package, signal mapping, fallback and measured comparisons. The original three-library installation had no denoiser. The [upscaler](../../crates/vint-gpu/src/fsr.rs#L61) remains independent.

During the original trace, two spatial filters and a bilateral tile clear preceded the [opaque temporal stage](../../crates/vint-gpu/src/indirect.rs#L516) in all 520 complete intervals. Bilateral blur and a history update followed. VINT preserves that history and supplies a separate texture to the matched lighting reads. Auto includes eligible glossy opaque and glass reflections. Water requires an explicit choice and showed a near-camera brightness regression. Transmission, shadows and probes retain their original processing.

## Visual acceptance

Use fresh isolated save copies and a matched [house walk](walking.md) for routine comparisons. Hold the camera, lighting, exposure, sharpening and output mode constant. Compare one change at a time after the load reset settles, then restore the original setting and repeat. Keep Quality and Native AA comparisons separate. Save full-resolution crops and consecutive frames privately. For reflections, watch fine highlights, rough surfaces, moving edges, disocclusions, flicker and trailing images. If a scene never excites the effect, mark it untested. Keep these judgments separate from the performance baseline.
