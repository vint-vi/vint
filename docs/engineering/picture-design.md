---
id: "picture-design"
title: "Independent picture controls and Ray Regeneration integration"
kind: "plan"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["image quality","depth of field","vignette","TAA","heat haze","motion blur","reflections","RT denoising","FSR Ray Regeneration","history reset","settings","DLL"]
symbols: ["VINT_DOF","VINT_VIGNETTE","VINT_FSR_PATH","motion_blur","taa","nodof::container","screenfx::from_env","ffx::prepare","ffx::versions","ffxDispatchDescDenoiserIndirectSpecular","FFX_API_EFFECT_ID_DENOISER","PictureOpaqueIndirectSpecular","PictureVersion","inspect-fsr-package.ps1","record_views","ffx::surface_format"]
---

# Independent picture controls and Ray Regeneration integration

**Historical design and remaining acceptance checks.** The proposal below predates the implementation. Use [F10 Picture](picture-menu.md), the [desktop launcher](launcher.md), [effect evidence](effects.md) and [Ray Regeneration](ray-regeneration.md) for shipped keys and behaviour. The implementation uses per-frame switches, private descriptors and separate SDK contexts. The proposed `PictureVersion` keys and `--picture` argument below were never introduced. Hit distance is in input alpha. The provider may leave destination alpha untouched. Only its filtered RGB is consumed.

## One control per effect

Add a Picture panel to the launcher. Store these proposed keys in [vint.ini](../../launcher/Preferences.cs). Show the same choices and runtime status in the [F10 menu](../../crates/vint-hle/src/settings/menu.rs#L1606). The example preserves existing behaviour.

```ini
PictureVersion=1
PictureDepthOfField=inherit
PictureVignette=inherit
PictureTitleTAA=inherit
PictureHeatHaze=inherit
PictureMotionBlur=inherit
PictureOpaqueIndirectSpecular=title
```

The first five accept **Inherit** (existing preset and overrides), **Title** (allow the game's own choice) and **Off** (suppress that contribution). Title can leave an effect dormant. The last offers **Title** or **FSR Ray Regeneration** (`fsr_rr`) for opaque indirect specular alone. Keep unsupported choices visible with the missing requirement. A reset button restores the values above.

1. Extend [LaunchPlan](../../launcher/LaunchPlan.cs) to resolve the legacy profile, Detail picks and [extra variables](../../launcher/LaunchPlan.cs) first. Preserve them for Inherit. Treat absent keys and ambiguous old DoF Off as Inherit. Require a deliberate new Off selection. Reject malformed values with a visible reason and retain the prior valid choice.
2. Pass one versioned request to the child, for example a proposed `--picture` argument with enumerated values only. A single Rust resolver in `vint-core` overlays explicit choices on legacy settings before hooks, shader lookup or renderer setup. Report overridden legacy values. Reuse this resolver for direct launches and reset. Keep the underlying preset intact.
3. Freeze the launch plan before first use. For each effect and view, expose **Requested**, **Effective**, **State** and **Reason**. States are Inherited, Pending restart, Pending reset, Unverified, Applied, Unsupported and Fallback. Include provider or variant, affected views and last successful frame. For example, requesting Ray Regeneration with a missing DLL shows Title effective, Unsupported and the missing filename. Mark a dormant scene unverified. Reserve Applied for a verified path observed at the consumer.
4. Initially restart for shader, hook or provider changes. Queue motion blur through the renderer reset and confirm readback. Keep the previous effective state until the change commits. F10 must route edits through the same owner or show the control as read-only. Do not let a transient reset write overwrite the saved choice.

## Resolve only verified variants

Start with the main gameplay view. Record scope explicitly for mirrors, other cameras, cutscenes, underwater scenes and menus. A global hook or renderer setting affects every view it touches. Require coverage of that scope or implement a view-specific binding before offering a narrower switch. Otherwise retain the inherited path. Never infer view identity from dimensions alone.

Use the [pass recorder](../../crates/vint-gpu/src/passrec.rs#L1) to map producer to consumer across direct and indirect commands. Track view and frame, allocation generation, format, mip, slice, active rectangle, clear value, read/write access, queue order and history ownership. Require positive evidence of indirect execution and actual reads. Keep captures and title-derived mappings private under the [output policy](../../crates/vint-core/src/policy.rs).

Match a reviewed build, stage, [full source digest](../../crates/vint-gpu/src/pipeline.rs#L101), bindings, output layout and view. Verify the final program after [replacement](../../crates/vint-gpu/src/pipeline.rs#L189). Key derived shaders and pipeline variants by the affected choices, recipe revision and final code digest. Preserve original lookup identities. Preflight all participating variants together. If two controls share a resolve, require a tested combined variant or refuse the new combination. Never let the last patch silently replace the first.

| Control | Proposed implementation and proof |
| --- | --- |
| Depth of field | Resolve explicit Off to `VINT_DOF=off` semantics. The [desktop launcher now sets this explicitly](../../launcher/LaunchPlan.cs). Verify [radius and blend edits](../../crates/vint-gpu/src/nodof.rs) on near and far paths, then compare scene colour before and after the final blend. Retain autofocus, both temporal outputs and hair masks. Title leaves the clamps intact. |
| Vignette | Treat the [settings hook](../../crates/vint-hle/src/screenfx.rs#L5) and [composite choice](../../crates/vint-gpu/src/shader_replace.rs#L270) atomically. Title uses canonical `VINT_VIGNETTE=on` and the verified title variant. Off requires both suppression paths. If either is missing, report inherited behaviour. Preserve exposure, flares, grain and UI. |
| Motion blur | Map Title and Off to [motion_blur](../../crates/vint-game/src/settings.rs#L470) values `default` and `off`. Confirm the [renderer application](../../crates/vint-hle/src/settings.rs#L1030) after reset. Preserve vector generation, stored strength and limit. |
| Heat haze | Find nonzero displacement behind visible shimmer. Validate the decoded neutral vector against clear and dilation results. Select it only where scattering reads displacement. Keep shared diffusion, fog, transmission, coverage and underwater work. Gate Off on a matching composite and unchanged pixels outside the affected area. |
| Title TAA | Keep [taa at default](../../launcher/LaunchPlan.cs) and preserve the [reset sequence](../../crates/vint-hle/src/settings/menu.rs#L259). Trace both temporal outputs and prove which history weight affects scene colour. Only then test a current-sample variant with valid auxiliary outputs, jitter, disocclusion, DoF and bloom inputs. Leave mirror TAA and FSR reconstruction intact. If inseparable, keep Off unsupported. |

### Prove the bindings before writing an override

1. In a diagnostics build, watch the producer, first filter and final reader in the same view. The recorder accepts [short hash prefixes](../../crates/vint-gpu/src/passrec.rs#L118). Resolve them against the full build-specific digest set first. Reject partial captures, missing subresources and ambiguous aliases.
2. [Recorded views](../../crates/vint-gpu/src/draw.rs#L6206) include named entries and some root-constant selections. They can expose only the start of a range and omit indices computed inside the shader. [Indirect recording](../../crates/vint-gpu/src/draw.rs#L9531) wraps a whole command or split batch. Neither a table entry nor an issued command proves a read. For unresolved cases, add a diagnostics-only trace of the selected descriptor, actual argument counts and touched pixels. Require a positive read in the target view. An unknown selection keeps the original binding.
3. Retain the mapping privately, keyed by title build, producer and consumer digests, pass, stage, slot and entry. Re-resolve the live allocation generation, frame, subresource and queue dependency each time. Test address reuse and a second view with identical dimensions. A stale mapping invalidates only the affected control and dependent combinations.
4. Implement the point of substitution next to the verified consumer in command recording. A separate `vint-gpu` module owns the picture variants and the optional denoiser. The diagnostics recorder stays out of release builds. Never mutate shared heap entries, shared cached shader objects or a title history buffer. If a consumer computes its own index, require an isolated table range or a reviewed consumer variant before substituting anything.

## Admit a Ray Regeneration provider

Treat the [opaque temporal stage](../../crates/vint-gpu/src/indirect.rs#L565) as a search anchor. Locate the **noisy opaque indirect specular** signal before its first filter and a distinct downstream lighting consumer. Reject unresolved mixtures of screen-space reflections, filtered history, direct lighting or missing rays. Preserve the title's water, alpha, transmission, shadows, probes and all other signals. The later [FSR upscaler](../../crates/vint-gpu/src/fsr.rs#L61) remains responsible for jitter resolution.

1. Accept a lawfully acquired, approved x64 package matching pinned headers. AMD's [integration guide](https://gpuopen.com/manuals/fsr_sdk/techniques/denoising/) specifies `amd_fidelityfx_loader_dx12.dll` and `amd_fidelityfx_denoiser_dx12.dll`. Verify provenance, signatures and approved hashes for the complete bundle, including the upscaler. [SDK 2.4 discovery](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/releases/tag/v2.4.0) includes the executable and loader directories. Resolve both locations before loading. Reject unexpected or competing copies. Never infer SDK compatibility from a loader file version.
2. Select a trusted absolute `VINT_FSR_PATH` before [ffx::prepare](../../crates/vint-gpu/src/ffx.rs#L377) caches the result. Use one loader per process. Leave a verified existing installation untouched when the optional package fails preflight. If discovery itself is ambiguous, stop before loading and report the conflict. Never load an arbitrary denoiser path or swap libraries live.
3. For [Ray Regeneration 1.2.1](https://gpuopen.com/amd-fsr-sdk/) check Windows 11, DirectX 12, Shader Model 6.6 and Radeon RX 9000 series or later. Extend [ffx::versions](../../crates/vint-gpu/src/ffx.rs#L312) to distinguish query failure from no supported provider. Query `FFX_API_EFFECT_ID_DENOISER` on the actual host device for count, then IDs and names. Check the [created provider](../../crates/vint-gpu/src/ffx.rs#L355) against the approved set.
4. Generate or verify Rust ABI layouts against the [matching SDK header](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/main/Kits/FidelityFX/denoisers/include/ffx_denoiser.h). Use a DX12 backend and one `ffxCreateContextDescDenoiser` per device, view and signal. Set `FFX_DENOISER_VERSION`, maximum render size and only `FFX_DENOISER_SIGNAL_INDIRECT_SPECULAR`. Initially require full-rate samples and no checkerboarding.

## Inspect a candidate package

VINT includes a [read-only inventory tool](../../tools/inspect-fsr-package.ps1) and [synthetic fixtures](../../tools/test-inspect-fsr-package.ps1). Run it in PowerShell on Windows from the repository root. Point the first path at the candidate bundle and the second at the folder containing the executable you intend to run. The example uses an isolated staging folder.

```powershell
$report = & ./tools/inspect-fsr-package.ps1 -FsrDirectory ./stage/fsr -ApplicationDirectory ./stage
$report | ConvertTo-Json -Depth 4
```

Use AMD's [signed SDK binaries](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/tree/main/Kits/FidelityFX/signedbin) and the corresponding headers at the same approved revision. Inventory the two required filenames and the known DX12 upscaler and frame generator. A known file in a separate executable directory is ambiguous under this single-bundle policy, even with identical bytes. Resolve the layout in staging and preserve the working installation. Missing means a required file is absent from the selected bundle. Review signature and Review package both need further checks. The tool records file versions, Authenticode results, signers and SHA-256. It cannot certify origin, completeness, architecture, ABI, device capabilities or the guide buffers. It never loads a provider or changes launch settings.

The initial installation and isolated baseline lacked `amd_fidelityfx_denoiser_dx12.dll`. The subsequent [packaged build](ray-regeneration.md) includes the signed SDK 2.4.0 DLL. The 1.2.1 provider was observed on an RX 9070 XT. Water remains an explicit experiment.

## Frame contract and fallback

Give `vint-gpu` a provider interface with `probe`, `create`, `record` and `retire`. A frame request carries a view generation, signal, frame index, borrowed input views and reset reason. Return either the original binding with a reason or a candidate binding with its completion dependency and resource owners. Only the compositor adapter may commit the candidate. The Title provider always returns the original binding.

Build the [AMD dispatch chain](https://gpuopen.com/manuals/fsr_sdk/techniques/denoising/) from `ffxDispatchDescDenoiser` and a tagged `ffxDispatchDescDenoiserIndirectSpecular` extension. Keep the chain alive through `ffxDispatch`. Validate these inputs at the current render resolution before any substitution.

| Field | Required evidence |
| --- | --- |
| Signal | Copy the unfiltered signal into private scratch before reuse. Decode linear RGB without first-bounce albedo modulation. Verify exposure, units, miss encoding and hit distance in alpha. Use separate private input and output textures. The output must retain alpha. |
| Geometry | Signed linear view depth. Previous minus current UV and signed linear depth for motion, including moving objects and excluding jitter. Verify scales and signs with a fixed camera and a known pan. |
| Surface | Octahedral normals in RG, linear roughness in B and encoded material type in A. Supply verified specular albedo using the SDK's square-root encoding or linear values with `FFX_DENOISER_DISPATCH_NON_ENCODED_ALBEDO`. |
| Camera | Current view, unjittered projection, previous minus current world camera position, pixel jitter, absolute depth bounds and active dimensions. Advance the per-view frame index by one on each continuous frame. |

Keep the game's filters, history and original output running. Start by comparing the private result without displaying it. Record conversions and dispatch on a discardable host command list with private descriptors. Capture each input before aliasing or overwrite. Order producer, copy, dispatch and consumer with explicit transitions, UAV barriers and cross-queue fences as needed. Restore expected resource states and invalidate dirty bindings using the [foreign work pattern](../../crates/vint-gpu/src/fsr.rs#L737). Hold lists, descriptors, resources, contexts and loader references until the last dependent GPU fence completes.

Only after validation, bind the converted result at the proven composition read using a private descriptor copy. Match title packing, exposure and blend masks. Restore first-bounce albedo exactly once, accounting for any modulation already in the compositor. Never feed the result through the title denoiser again or overwrite its history. If list isolation, ordering or consumer substitution cannot be guaranteed, keep Title.

On missing input, unsupported view, failed recording or rejected dispatch, discard unsubmitted provider work and use the current title output. Retire failed contexts safely. Reset on first use, camera cuts, discontinuities, skipped frames, provider changes and resize via `FFX_DENOISER_DISPATCH_RESET`. Recreate on device or capacity changes. Coordinate title and [upscale resets](../../crates/vint-gpu/src/fsr.rs#L675) when the visible source changes. Submitted GPU work cannot be rolled back. Device loss follows normal recovery.

### Verify the loader and frame hand-off

- The [launcher](../../launcher/Runtime.cs) sets the default folder, then applies extra variables. Check the final path in the child before loading. Bind the reviewed bundle identity to this process, including the upscaler. Revalidate after a restart. If a package is rejected, preserve the last trusted installation. Do not promise an in-process loader retry after a cached failure.
- Check sizes, offsets, enum values, alignment and pointer lifetimes in a tiny C header test against the [2.4.0 denoiser header](https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/denoisers/include/ffx_denoiser.h) before filling Rust descriptors. Keep the effect ID for version discovery distinct from the typed creation descriptor. Initialise every [header and next pointer](../../crates/vint-gpu/src/ffx.rs#L216), including a null tail. Use the C dispatch entry with the complete chain. Verify the returned provider ID as well as its name and serialize use of each context.
- Reject an unknown [format mapping](../../crates/vint-gpu/src/ffx.rs#L106), unsupported view layout, ambiguous depth sign or incomplete motion. In particular a two-channel motion texture lacks the depth delta. Test a stationary camera with changing jitter, rigid camera translation and an independently moving object. Prove matrix orientation with a projected reference point. Supply row-major matrices for row-vector multiplication. Apply exactly one albedo transfer function.
- Add a private diagnostic mode that dispatches only to scratch. For a frame to qualify, capture the noisy input, decoded guides, original filtered output, candidate and the actual composition read. Verify that meaningful pixels fall inside the depth bounds. A successful API return can still yield pass-through pixels. Verify the visible source on the correct view before reporting Applied. Keep the current title result available for every frame.
- If recording spans a producer and consumer in one open command list, require a proven split and state replay at that boundary or keep the original path. Enqueuing a second list cannot interleave it inside an existing list. For a failed or abandoned recording, drop that context from reuse even when its commands never ran. Reset history before resuming and retain any in-flight owners until their fences complete.

## Rollout and acceptance

1. Test migration, invalid values, legacy conflicts, direct launch and restart. Require identical inherited settings and output. Check pending and failed states against child readback.
2. Admit motion blur, vignette and DoF independently. Compare a pan and stopping frames, corners versus centre, and focus changes across hair and silhouettes. Verify combined choices and restoration.
3. Qualify heat haze and title TAA separately. Require visible shimmer and thin moving edges, disocclusions, cuts and mirror checks. An unexcited effect is untested.
4. Test the provider with synthetic inputs and injected failures, then private side-by-side output. Check hit distance, exposure, highlights, rough surfaces, motion trails and flicker. Exercise missing and duplicate DLLs, empty queries, missing guides, failed dispatch, resize and return to Title. Admit composition only after the original path stays intact in every recoverable case.

Use fresh isolated save copies for the [house walk](walking.md). Compare original, one changed choice, then restored original after each load settles. Match camera, scene, lighting, exposure and sharpening. Keep 2560×1440 Quality and Native AA sequences separate with frame generation off. Use a separate controlled scene if the walk lacks an effect. Review full-resolution crops and consecutive frames against repeat captures of the unchanged scene. Reject unintended changes outside the effect, stale histories, missing draws or a false Applied status.
