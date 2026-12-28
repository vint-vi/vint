---
id: "hybrid"
title: "Hybrid native renderer experiments"
kind: "source"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["native","4K","D3D12","compute","HLSL","bindings","replay","launcher"]
symbols: ["VINT_NATIVE_BIND","VINT_NATIVE_DEPTH_TILES","VINT_NATIVE_AUDIT","VINT_NATIVE_LIGHTING","VINT_NATIVE_GATHER","VINT_NATIVE_PLACEMENT","VINT_NATIVE_CONSTANTS","VINT_NATIVE_OWNER","probe_worklist","probe_reference","reference_twice","synthetic_depth_tile","Candidate::prepare","Layout::compile","VINT_NATIVE_TEMPORAL","VINT_NATIVE_MASKS","VINT_NATIVE_TILE_ORDER","VINT_NATIVE_RAY_CLASSES","synthetic_ray_classes","VINT_NATIVE_LUMINANCE","VINT_NATIVE_TILED","temporal_reference","masks_reference","luminance_reference","VINT_NATIVE_COMPACT","VINT_NATIVE_RADIANCE","VINT_NATIVE_BLUR","VINT_NATIVE_MARCH","VINT_NATIVE_SHADOWS","radiance_reference","blur_reference","VINT_NATIVE_RECONSTRUCTION","VINT_NATIVE_BENT_AO","VINT_NATIVE_MESH_ROWS","VINT_NATIVE_LIGHT_RECORDS","VINT_NATIVE_RESOLVED","VINT_NATIVE_LIGHT_ROWS","VINT_NATIVE_MESH_ALLOCATION","VINT_NATIVE_MARCH_DIR","VINT_NATIVE_MARCH_ROOTS","VINT_NATIVE_RESOLVED_CANDIDATE_DIR","mesh_allocation_reference","march_reference","resolved_march_origins","native_resolved_inputs","native_resolved_light_row_inputs","material_decode_command_reference","VINT_NATIVE_DISOCCLUSION","VINT_NATIVE_DISOCCLUSION_DIR","disocclusion_reference","with_resolved_cbv","bank_march_reference","bank_material_reference","mesh_attributes_reference","mesh_exports_reference","VINT_NATIVE_PRODUCTS","VINT_PIECES_SHARED_GRAPHICS","VINT_NATIVE_DEFERRED","VINT_NATIVE_MESH_CONSTANTS","VINT_NATIVE_MATERIAL_AUDIT","VINT_NATIVE_PLANE_PAIR","VINT_NATIVE_PANEL_SOURCE","VINT_NATIVE_ZERO_TESTS","VINT_NATIVE_LIGHT_PLANES_DIR","plane_material_reference","native_plane_pair_bitwise","deferred_reference","mesh_constants_reference","checker_reference","mesh_grouped_reference","mesh_wind_reference","VINT_NATIVE_MESH_GROUPED_DIR","VINT_NATIVE_MESH_WIND_DIR"]
---

# Hybrid native renderer experiments

The [hybrid renderer](../superpowers/specs/2026-12-27-native-renderer.md) has independent experiments for compute bindings, depth reduction, screen probe activation, final gather, history reprojection, material masks, radiance filtering, exposure, transmission and material lighting. The original pipeline remains available. See the [renderer comparison](native-comparison.md) for other implementations and binding differences. Full pass ownership, private intermediate textures and dispatch fusion are future work. Reviewed against the revision above with local changes.

## Try the experiments

Use [Experiments → Hybrid native renderer](launcher.md#experiments) and restart. All start off. Boolean switches accept only `1` to enable them. Final gather also supports separate trials. For the performance target select 3840×2160, FSR 4.1 Native AA and frame generation off separately. The optional [Tools → 4K Native AA preset](../../launcher/Tools.cs#L52) also changes picture settings and applies PS5 Pro detail. Keep adaptive texture retention fixed between renderer runs.

| Launcher control | Switch | What changes |
|---|---|---|
| Native compute bindings | `VINT_NATIVE_BIND` | Precompute the locations of table offsets and root constants for supported compute layouts. |
| Native depth tiles | `VINT_NATIVE_DEPTH_TILES` | Try one embedded HLSL shader for the 4K alpha-transmission depth reduction. |
| Native lighting | `VINT_NATIVE_LIGHTING` | Specialise the direct 4K screen probe activation dispatch. |
| Native final gather | `VINT_NATIVE_GATHER` | Use Shader and batch (`1`), Shader only (`2`), Batch only (`3`) or Handwritten (`5`) for the two verified variants. |
| Temporal GI reprojection | `VINT_NATIVE_TEMPORAL` | Reproject indirect lighting, depth, normals and transmission history at 4K. |
| Material mask generation | `VINT_NATIVE_MASKS` | Classify the 4K surface and prepare lighting masks and normals. |
| Tiled GI and masks | `VINT_NATIVE_TILE_ORDER` | Order compact groups by 16 by 16 pixel tiles. |
| Ray value checks | `VINT_NATIVE_RAY_CLASSES` | Use direct NaN and infinity tests in five matching ray shaders. |
| Extended lighting trial | [16-program selection](rt-lighting.md#4k-lighting-trial) | Set `VINT_SHADER_TUNE` and four recording switches. Explicit advanced switches take precedence. |
| Local exposure grid | `VINT_NATIVE_LUMINANCE` | Build the 32-slice luminance grid using a private histogram per lane. |
| Alpha transmission blur | `VINT_NATIVE_BLUR` | Filter the five 4K levels horizontally and vertically, leaving intermediate images in the original resources. |
| Probe radiance filter | `VINT_NATIVE_RADIANCE` | Filter the 32,640 active probe groups on the verified 4K path. |
| Compact shader bindings | `VINT_NATIVE_COMPACT` | Supply resolved table indices and byte offsets to native temporal, mask and handwritten gather kernels. |
| Ray-march reconstruction | `VINT_NATIVE_RECONSTRUCTION` | Rebuild indirect lighting for the original classified tiles. |
| History rejection | `VINT_NATIVE_DISOCCLUSION` | Check motion, depth and material compatibility before scene-colour history reuse. |
| Screen-space occlusion | `VINT_NATIVE_BENT_AO` | Compute the two original bent-normal and occlusion outputs on the verified 4K grid. |
| Mesh outputs | `VINT_NATIVE_MESH_ALLOCATION` | Allocate the original mesh outputs ahead of the per-vertex work in eligible AMD mesh programs. Select Early exports (2) to move eligible per-vertex stores, More shaders (3) for eight additional programs, Merged indices (4) for a further seven, or Grouped counts (5) for earlier shared counts and eight more programs. |
| Water lighting | `VINT_NATIVE_DEFERRED` | Use the visible mip level directly for three single-level textures in deferred water lighting. |
| Direct mesh constants | `VINT_NATIVE_MESH_CONSTANTS` | Read bounded, fixed mesh constants directly from current GPU ranges. Retain pipeline (2) keeps the chosen pipeline until the next change. |
| Mesh constant reads | `VINT_NATIVE_MESH_ROWS` | Group bounded adjacent constant reads in selected AMD mesh programs. |
| Light record reads | `VINT_NATIVE_LIGHT_ROWS` or `VINT_NATIVE_LIGHT_RECORDS` | Choose Grouped reads for six AMD material shaders or Predecode for three. |
| Resolve shader views | `VINT_NATIVE_RESOLVED` | Choose View indices (1), Constant offsets (3), Constant buffer (5) or Direct reads (7). |
| Checkerboard shadows | `VINT_NATIVE_SHADOWS` | Group adjacent aligned reads in a single AMD compute shader. |
| Ray marching | `VINT_NATIVE_MARCH` | Choose Reuse inputs (`1`), Scalar loads (`2`), Guarded rows (`3`), Grouped constants (`4`), Shared depth (`5`) or Shared depth + slices (`6`) for two AMD gathers. |
| Tiled material lighting | `VINT_NATIVE_TILED` | Simplify uniform light indices on six AMD pixel programs. |
| AMD expression placement | `VINT_NATIVE_PLACEMENT` | Specialise activation and move eligible expressions closer to their uses on AMD. |
| Constant buffer cache | `VINT_NATIVE_CONSTANTS` | Share matching deferred constant fills within a command list. |
| Legacy multiplication | `VINT_NATIVE_PRODUCTS` | Remove redundant zero checks with a proof for each operation. |
| Shared geometry uploads | `VINT_PIECES_SHARED_GRAPHICS` | Keep batches that update shared geometry on the [graphics queue](copy.md#shared-geometry-and-overlapping-uploads). |
| Native buffer reuse | `VINT_NATIVE_OWNER` | Skip repeated mirror and upload scans of [verified buffer ranges](memory.md#native-ownership-experiment). |
| Native pass diagnostics | `VINT_NATIVE_AUDIT` | Compare eligible root blocks to ordinary values, send the ordinary values and sample dispatches of the depth reduction and both blur directions. Also log the lighting candidates and their eligibility. Shader selection remains independent. Use outside timing runs. |

## Lighting and final gather

This R4 increment uses the game's existing lighting math. The [specialisations](../../crates/vint-gpu/src/native_pass/lighting.rs) emit host DXIL from the live container and keep the translated fallback. The [worker-local settings](../../crates/vint-shader/src/emit/tuning.rs) add exact optimisations to the caller's options for one translation. The three kernels use wider scalar reads and proven offsets. Activation also shares address calculations and shortens exits. Its [group ID](../../crates/vint-shader/src/emit/lower.rs) has a constant zero base, so the companion is restricted to a direct 8,160×1×1 group dispatch of `39f0e9aeb156a61c`. Both ordinary and promoted-table layouts from the launcher's lighting trial have separate pins. The gathers `2dc364df5d3278b8` and `940c2635dc1312f4` share bounds calculations while retaining a dynamic group base.

Selection requires a full container, root signature and original DXIL match, unchanged binding metadata, the verified companion DXIL and successful PSO creation. Replacements and unknown translations retain the original. This includes custom settings that already apply the gather optimisations. A short ID is only a lookup hint. The individual pass switches never alter `VINT_SHADER_TUNE` or store a companion in the ordinary translation cache. The changed translator sources give this build a new translation key even with the switches off. Allow one shader retranslation pass on upgrade. Driver pipeline blobs for unchanged code keep their names.

When batching is selected the [clamp](../../crates/vint-gpu/src/indirect.rs) still charges the same budget once and writes all eight records in order, including empty tails. A [command signature](../../crates/vint-gpu/src/indirect/gather.rs) bound to the same root reads a base followed by three dispatch counts per 16-byte record. The [recorder](../../crates/vint-gpu/src/draw.rs) uses the normal bind and barriers, then one ExecuteIndirect. It restores the PSO, zeroes the base and invalidates the sent constant block. If the batch cannot be prepared, the existing split path uses its own 12-byte layout. The lighting profiler sees one indirect dispatch command with eight records instead of eight part labels.

Read the end-of-run `native lighting recorded dispatches` counts for probes and each gather variant. Each gather count is one logical submission using either experiment, including possibly empty parts. These counts cannot establish pixel coverage or a speedup. The [offscreen workload](workload.md) verifies the submission contract. The [private SDK check](../../crates/vint-gpu/src/pipeline/created/audit.rs) compares all binding fields, checks pinned code, validates both binaries and repeats ordinary translation on the same thread. Run it in an isolated process with `VINT_LIST_BENCH_DIR` set to the trained pipelines directory and `VINT_SHADER_OPT=200959`. Repeat with `VINT_SHADER_TUNE=39f0e9aeb156a61c=295698432` for the second probe layout.

```powershell
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- native_lighting_inputs --ignored --nocapture
```

No title-derived bytecode is embedded. The game retains the worklist, indirect input, ray queries, UAVs and temporal history. Complete independent probe activation, consumer mapping, cuts, disocclusion and pre-upscale history comparisons remain open. Do not remove producers or share intermediates based on these dispatch matches.

## Handwritten final gather

Choose Handwritten (`VINT_NATIVE_GATHER=5`) in Native final gather. VINT builds the [opaque](../../crates/vint-gpu/src/native_pass/gather/opaque.hlsl) and [translucent](../../crates/vint-gpu/src/native_pass/gather/translucent.hlsl) kernels from source. These are GPL-3.0-or-later adaptations of Vodka Continued contributors' two programs under `shaders/replace/` in the [reviewed snapshot](native-comparison.md#final-gather-and-probe-activation). There is no replacement file to install.

The [shared readers](../../crates/vint-gpu/src/native_pass/gather/common.hlsl) use the original b0 words, t252 table map, t253 byte shifts, samplers and descriptor heap. A high bit on a raw entry selects an inline 16-byte offset in the shared heap view. Ordinary raw SRVs apply their slot shift. The [selector](../../crates/vint-gpu/src/native_pass/lighting.rs) requires the original source, root and DXIL digests, two expected table words and the dynamic group base. Unknown or replaced programs and PSO failures keep the original. Both variants retain eight 12-byte records, 65,535 groups per part, the base reset, six output UAVs and existing barriers. Handwritten does not enable batching. In the [16-program trial](rt-lighting.md#4k-lighting-trial), the two original translations already match the specialised DXIL. Both handwritten modes accept these two extra inputs. Only AMD placement accepts the corresponding shared-coordinate probe with its promoted root. The route checks still reject other pairings.

The [reference replay](../../crates/vint-gpu/src/native_pass/gather_replay.rs) compares the original unsplit kernels with split handwritten dispatches on the same root. Set `VINT_NATIVE_GATHER_DIR` to the private analysis directory with the two pinned DXIL and rootsig pairs, then run the following command.

```powershell
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- gather_reference --ignored --nocapture
```

On 27 December the RX 9070 XT matched all six textures bitwise in seven cases per shader. These cover an odd 29 by 13 viewport with guarded edges, reversed tile order, a nonzero group base, clears, sparse active inputs, full and half resolution writes, checkerboard and packed modes, inline and shifted views and specular selection with flat and gradient atlas tiles. The test checks write masks independently and requires varied specular output when the rays and atlas vary. Real materials, moving lights, camera cuts and temporal history still need comparison before any default change.

On 28 December the added 4 × 2 × 3 probe grid exposed a rounding difference that single-cell fixtures missed. The original shader rounds the squared Y distance and fuses squared X into it. A two-component dot product let the compiler reverse those operations. Reversing them deliberately reproduced 22 opaque and 19 translucent differences. Both handwritten paths now use the [original multiply-add order](../../crates/vint-gpu/src/native_pass/gather/reservoir.hlsl), with no tolerance or global math flag change. Replays with and without the D3D12 debug layer matched all six UAVs for both programs and nine cases per program on each of the two pinned translation pairs. Tests exercise several layers, fallback metadata and [compact bindings](../../crates/vint-gpu/src/native_pass/compact.rs).

**Prefetch** (`VINT_NATIVE_GATHER=6`) issues four guaranteed first-layer reads together. It keeps subsequent layer selection, probe order and the split dispatch, and moves the independent [heightfield tint](../../crates/vint-gpu/src/native_pass/gather/heightfield.hlsl) after the reads. On gfx1201 the first load wait follows four 96-bit loads, instead of following each load immediately. In the compact path scalar register use changed from 103 to 88 for opaque and from 100 to 88 for translucent. Vector register use increased from 70 to 73 and 74 to 79 respectively. Check timing separately.

## Temporal GI and material masks

VINT builds [temporal GI](../../crates/vint-gpu/src/native_pass/gather/temporal.hlsl) and [material masks](../../crates/vint-gpu/src/native_pass/gather/masks.hlsl) with DXC at build time. Both are GPL-3.0-or-later adaptations of the corresponding Vodka Continued programs in [the reviewed archive](native-comparison.md). They use VINT's original heap, root words and byte shifts through [common.hlsl](../../crates/vint-gpu/src/native_pass/gather/common.hlsl). No game-derived shader file is distributed.

The [selector](../../crates/vint-gpu/src/native_pass/direct.rs) checks the full source and serialized root, the [complete translated shader and binding record](../../crates/vint-gpu/src/shader_cache/identity.rs) and the replacement flag. The ordinary translation, the [launcher lighting trial](launcher.md) and the [wider selection](rt-lighting.md#4k-lighting-trial) have separate pins. An unrecognised record, replacement, failed PSO, thread-count dispatch, changed grid or missing or repeated primary view keeps the original. With ordinary bindings the [dispatch](../../crates/vint-gpu/src/draw.rs) changes only the compute PSO after binding, keeps it alive on the list and restores the original immediately. The existing resources, transitions, commands, history and FSR handoff remain with VINT and the game.

| Program | Groups and group shape | Primary slots in table 1 | Outputs compared |
|---|---|---|---|
| `34fb51b8a0312e82` | 480 by 540, 8 by 4 | 16, 17, 18 | 11 |
| `f0c91b4d2578f5bf` | 480 by 270, 64 lanes | 1, 2, 6 | 7 |

The [temporal replay](../../crates/vint-gpu/src/native_pass/temporal_replay.rs) checks cuts, rejection, packed inputs, motion, partial transmission weights, varying roughness, tilted normals and HDR. It feeds seven outputs back through a five-frame sequence. Original tap order, the rounding at the view cutoff and the square root followed by squaring even on the fully rejected path affected results. The [mask replay](../../crates/vint-gpu/src/native_pass/masks_replay.rs) checks sky, tile rejection, mixed surface classes, water, wet materials, inline constants, quad masks, normals and guard pixels. The material shader keeps four Morton neighbours together in a wave32 quad. It does not replace the checkerboard shadow shader.

**Tiled GI and masks** (`VINT_NATIVE_TILE_ORDER=1`) visits all groups for one 16 by 16 pixel tile consecutively. This remaps eight 8 by 4 temporal groups or four 8 by 8 mask groups. It preserves the original group and lane neighbourhood and changes neither the group count nor the resources. [Compact bindings](../../crates/vint-gpu/src/native_pass/compact.rs) and the corresponding pass must be active. A rejected tiled PSO falls back to ordinary compact binding. Check `tiled` in the compact dispatch counts. The CPU check enumerates the complete 4K grid. Offscreen replays matched all outputs on the three controls, including a five-frame history and 128 stress seeds.

For each private comparison precompile with `--set VINT_ANALYSE_COMPUTE=34fb51b8a0312e82,f0c91b4d2578f5bf,fd46520032208bed,3d002bca51069e01,f753697c1c03772b,8cb27ccf2d50c606` and the chosen translation settings. Set `VINT_NATIVE_TEMPORAL_DIR`, `VINT_NATIVE_MASKS_DIR`, `VINT_NATIVE_LUMINANCE_DIR`, `VINT_NATIVE_BLUR_DIR` and `VINT_NATIVE_RADIANCE_DIR` to the resulting private compute directory. Set `VINT_LIST_BENCH_DIR` to the trained history, `VINT_SHADER_OPT=200959`, `VINT_HEAP_FIRST_LANE=1` and use the same `VINT_SHADER_TUNE` value as precompile. Run the following in an isolated shell.

```powershell
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- native_direct_inputs temporal_reference masks_reference luminance_reference blur_reference radiance_reference --ignored --nocapture --test-threads=1
```

On the RX 9070 XT all eleven temporal outputs matched bitwise in 12 targeted cases, 128 deterministic seeds and the chained sequence. All seven material outputs matched bitwise in six cases. Both passed on all three translation settings, including SDK validation. These checks use generated input data and float or integer test surfaces. They do not establish equivalence for every in-game history or adapter. The [public workload](workload.md) includes smaller synthetic checks.

[The 4K comparison](indoor.md#28-december-2026-temporal-gi-and-mask-generation-at-4k) measured a combined 0.334 ms reduction in the two command times. With profiling off, settled walks averaged 23.68 and 23.88 FPS. The difference was within control variation. Leave both off by default. The independent hardware counts matched across both arms for all 264 presents.

## Local exposure grid

The [luminance kernel](../../crates/vint-gpu/src/native_pass/gather/luminance.hlsl) replaces the 60 by 34 group dispatch of `fd46520032208bed`. It uses the same exposure, inputs, sampler and 3D output. The two inner loops clip to the viewport. Each lane exclusively owns 32 packed bins until the group barrier. The XOR addressing keeps every bin and lane distinct. The [replay](../../crates/vint-gpu/src/native_pass/luminance_replay.rs) checks ownership, clipping, full 4K coverage, additive layers, exposure, curves, invalid gain, inline constants, all slices and untouched cells. All nine private cases matched bitwise on the same adapter. The first version rounded a curve contribution differently. Restricting precise arithmetic to the coordinate, clipping, radial and range calculations let the colour operations contract like the original on this driver.

## History rejection and wave rounding

[History rejection](../../crates/vint-gpu/src/native_pass/gather/disocclusion.hlsl) is a separate post-effect from GI reprojection. The guard requires the complete `488b12f581b37bfc` source and translation, the original root, all seven views and a direct 480×270×1 grid. Each 8×8 group shares one 10×10 footprint for depth and material classification. The shader clips only the depth, retains the original first winner on tied depths, and tests four motion-adjusted history samples before writing both the mask and the weight. `VINT_NATIVE_DISOCCLUSION=1` selects it. Use `2` in a lighting profile to alternate with the original. The [control replay](../../crates/vint-gpu/src/native_pass/disocclusion_replay.rs) uses `VINT_NATIVE_DISOCCLUSION_DIR` for the original CS and root signature. The two planes matched bitwise over 16 explicit fixtures, 128 seeds and six consecutive history updates.

For [transmission blur](../../crates/vint-gpu/src/native_pass/gather/blur.hlsl), Wave rounding (`VINT_NATIVE_BLUR=3`) uses a 64-lane check over the entire encoded halo before edge lanes exit. A non-finite half selects the existing tap rounding for the whole wave. Finite samples and the exact weights bound every partial sum. Adding then subtracting a power of two gives a single-precision step equal to the local half step, including the subnormal range. Each tap still rounds separately and retains its sign bit. Mode `4` alternates between the two native implementations. Check `wave_delta_ms` for each grid and axis in the [profile](../../tools/lighting_profile.py). The [replay](../../crates/vint-gpu/src/native_pass/blur_replay.rs) compares the original and both candidates, including exceptional taps and partially covered groups.

## Classified reconstruction and bent occlusion

At reviewed base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes, [reconstruction](../../crates/vint-gpu/src/native_pass/gather/reconstruction.hlsl) uses the original writer's indirect record. [Selection](../../crates/vint-gpu/src/native_pass/direct.rs) requires program `982f3cccd5c04294`, its exact ABI, one 12-byte dispatch, no count buffer and the existing group base at root 0 word 7. [Recording](../../crates/vint-gpu/src/draw.rs) keeps the tile list, arguments, resource references and transitions. Each group reconstructs the selected 8 by 8 tile. Only the PSO changes around ExecuteIndirect. The [replay](../../crates/vint-gpu/src/native_pass/reconstruction_replay.rs) checks every word of nine outputs on 14 fixtures, 64 seeds and six linked frames. It covers empty tiles, invalid selectors, corner motion, history rejection, water, shore and inline views. Preserve the pairwise history sums and rounding before clamping. Earlier approximations differed from the translated shader.

[Bent occlusion](../../crates/vint-gpu/src/native_pass/gather/bent_ao.hlsl) uses shader `117143a278e9a631` and a 240 by 270 by 1 grid with 64 lanes per group. It retains the checkerboard mapping, normal folds, projection, sample rejection and history. The [comparison](../../crates/vint-gpu/src/native_pass/bent_ao_replay.rs) checks both outputs on 12 fixtures and 64 seeds, including the two projection and fold cases added after the first timing walk. The [first profile](indoor.md#28-december-2026-classified-reconstruction-and-material-lighting-at-4k) favoured reconstruction. The occlusion difference was small.

Set `VINT_NATIVE_RECONSTRUCTION_DIR` and `VINT_NATIVE_BENT_AO_DIR` to the private compute capture containing the corresponding original DXIL and roots. Run `cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- reconstruction_reference bent_ao_reference --ignored --nocapture --test-threads=1`. Read the [workload guide](workload.md) for synthetic cases that require no title files.

## Resolve shader views and light records

[Resolved views](../../crates/vint-gpu/src/native_pass/resolved.rs) is an AMD experiment for six tiled material draws and eight compute programs. Use View indices (`VINT_NATIVE_RESOLVED=1`) to copy a verified set of descriptor words and byte biases to list scratch after the ordinary bind. [Translation](../../crates/vint-shader/src/emit/bitcode/opt/tiled/resolved.rs) must reproduce the currently bound program byte for byte, prove every use of t253, keep the binding ABI and change the code. The new PSO reads the packet through t253 for one command or one complete eight-part dispatch. [Recording](../../crates/vint-gpu/src/draw.rs) verifies the sent root parameters, view heap, current table bases, stable shifts and packet bounds. The original root and PSO are restored afterwards. Replacements, missing data, unknown uses, unsupported dispatch shapes and failed allocations keep the ordinary path. A previously selected native lighting pass takes precedence.

Constant offsets (`3`) also decodes eligible constant buffer descriptors and starting addresses on the host. The shader proof distinguishes the inline heap bit from a staged slot. It identifies the original slot clamp, inline descriptor, high-bit test and byte shift. The packet adds two words for each match. Only proven fixed offsets can bypass the old address clamps. A dynamic reference keeps its bounds. An out-of-range inline start or more than 192 packet words rejects the binding. In the first private SDK replay all 14 translations retained their original binding digests with one to five precomputed starts in 22 to 80 packet words per shader.

Direct reads (`7`, alternating `8`) combines the b13 packet below with up to five read-only root SRVs starting at t225 in space 1. The [compiler](../../crates/vint-shader/src/emit/bitcode/opt/tiled/resolved.rs) traces each literal byte offset back to an exact raw constant view and records the byte after the last live vector component. Dynamic offsets, unusual masks and offsets that may wrap keep the original bounded descriptor. No data is copied. The [view heap](../../crates/vint-gpu/src/descriptor/host.rs) records addresses and lengths only for successfully created dedicated constant slots. Retiring a slot clears the record. A recycled title slot, missing span, out-of-bounds access, changed heap or unsupported signature must never select an unchecked root. The [binding guard](../../crates/vint-gpu/src/native_pass/resolved.rs) checks every required window after staging, including the inline origin, alignment and exclusive end. A failed check keeps the entire translated draw or dispatch. The extended signature keeps earlier positions, adds twelve DWORDs and participates in the cached PSO identity.

The private SDK exports also pair each `.payload.*.dxil` with a pinned `.views` sidecar. Run `payload_material_reference` and `payload_march_reference` in the bench GPU tests. Both variants of all six materials, with and without grouped light reads, matched the original render targets and D24S8 for four view configurations in each light direction. Both classified gathers matched all ten outputs over 20 fixtures per class, including inline views and the out-of-range fallback. The signed tests use the actual upper bounds and root-selection helpers. These results do not validate other drivers.

Constant buffer (`5`) stores the same immutable packet as View indices in list scratch. Eligible stages use [one extra CBV](../../crates/vint-gpu/src/pipeline/host.rs) at b13 in root-view space, costing two root DWORDs. Guard the register, stage visibility, 64-DWORD budget, translation and exact source. Keep every ordinary parameter in its original position. The new PSO loads each required 16-byte row once per block, including pairs that straddle two rows. The host pads the tail and verifies 256-byte alignment. Mutable resources stay in their original views. Every selected command binds the current packet. Existing hand-written lighting kernels and the separate decoder keep their original roots. An unavailable extension can still use View indices.

The SDK validated fourteen private constant-buffer variants plus the six combinations with grouped light reads. Run `native_resolved_inputs` and `native_resolved_light_row_inputs` under the matching translation settings before [bank_material_reference](../../crates/vint-gpu/src/native_pass/material_replay.rs) and [bank_march_reference](../../crates/vint-gpu/src/native_pass/march_replay.rs). The replays require exact round-trip serialization of the original root before adding b13. Both material directions matched every colour and D24S8 value with all four bounded views per shader. The two march classes matched all ten UAVs across twenty fixtures each.

The [Light record reads](../../crates/vint-gpu/src/native_pass/light_records.rs) menu has two independent implementations. Both require the exact rectangle producer, pixel shader, signature, A[27] binding, staged raw SRV and byte bias. The [stage mirror](../../crates/vint-gpu/src/descriptor/stage.rs) clears a recycled slot before publication. A slot is eligible only after the host wrote the requested view without clipping it against its backing or the refreshed logical resource. A wider shared allocation never proves ownership of the tail bytes.

- Grouped reads (`VINT_NATIVE_LIGHT_ROWS=1`) [combines 29 scalar fields into eight reads](../../crates/vint-shader/src/emit/bitcode/opt/tiled/light_rows.rs) across six pixel programs. It requires 1 to 1,024 complete 512-byte records. When combined with Resolve shader views it uses the same packet only if offsets, entries and metadata agree. Check the packet's light word and bias against the live view at every draw. If unsuitable, the standalone resolved PSO can still run.
- Predecode (`VINT_NATIVE_LIGHT_RECORDS=1`) runs a [compute kernel](../../crates/vint-gpu/src/native_pass/gather/light_records.hlsl) before each eligible draw for the first three materials. Each complete input record produces 48 bytes in scratch for at most 1,024 records. A [pixel companion](../../crates/vint-shader/src/emit/bitcode/opt/tiled/light_records.rs) retains the cold path for other IDs. The producer wait, UAV write, pixel read and return to common state are ordered within the same list. Restore root words 10 and 11, the graphics PSO and invalidate cached compute bindings. This mode takes priority over resolved views on those three draws. Grouped reads takes priority if both light switches are supplied by hand.

Use `--mode profile` and `VINT_LIGHTING_PROFILE=1` for command time or `2` for invocations. Use light reads at `2` to alternate in pairs. To compare with ordinary draws, use resolved views at 2 for View indices, 4 for Constant offsets, 6 for Constant buffer or 8 for Direct reads. To isolate grouping, leave resolved views fixed at 1, 3, 5 or 7 and set grouped reads to `2`. The [analyser](../../tools/lighting_profile.py) reports `paired_vs_resolved_ms` separately. The [private material tests](../../crates/vint-gpu/src/native_pass/material_replay.rs) compare both colour targets, depth and stencil, including an intentionally changed light input and a repeated decode through the command recorder. See the [timing and exclusions](indoor.md#28-december-2026-light-records-and-the-combined-4k-path).

**Include planes** (`VINT_NATIVE_LIGHT_ROWS=3`) keeps the existing grouped light fields and combines the four adjacent plane coefficients inside each material loop. [The proof](../../crates/vint-shader/src/emit/bitcode/opt/tiled/light_rows.rs) requires the very same table, shift and record stride. The dynamic base retains its wrap and is always 32-byte aligned before bias. With at most 12 bytes of bias and 12 bytes of displacement the component additions cannot wrap. The 16-byte group lies entirely inside a complete record or entirely outside the view. Any unrecognised group keeps its scalar reads.

The [material replay](../../crates/vint-gpu/src/native_pass/material_replay.rs) uses `VINT_NATIVE_LIGHT_PLANES_DIR` for the six grouped DXIL and table map pairs from `native_resolved_light_row_inputs`. Both controls use the same light direction. Only the last coefficient in the final plane changes. The first fixture left the plane type bit clear and therefore correctly failed its sensitivity check. With that bit set on accepted lights all six programs matched both colour targets, coverage and D24S8 over four bounded views. The AMD compiler reduced ISA size for all six, with unchanged VGPR counts. These are static results.

## Deferred water lighting

The [companion](../../crates/vint-gpu/src/native_pass/deferred.rs) accepts only the original non-quad `577248728544d74b` program. Pin the full input, root, translation and companion. The [translation pass](../../crates/vint-shader/src/emit/bitcode/opt/tiled/deferred.rs) requires 14 unclamped gradient samples apiece from B2, B3 and B4 using static point sampler s1, clamp on all axes, zero bias and LOD limits 0 to 12. With one mip visible in each view, it requests level zero directly and keeps the same coordinates, masks and writes.

After ordinary binding, require a 480 by 270 direct grid, the exact staged t252 and t253 bindings, the current B table and three single-sample, nonarray Texture2D views with a single visible level, zero shift and zero minimum LOD clamp. A full one-mip texture, an explicit one-level range and a range from the final mip to the end all qualify. Changed, transient, null or unproven views take the original path. Use the fixed option at 1 or alternate at 2 in a [lighting profile](../../tools/lighting_profile.py) only. Inspect the dispatch totals and the direct comparison for this ID in phase 11.

The private [D3D12 replay](../../crates/vint-gpu/src/native_pass/deferred_replay.rs) uses the original and companion in `VINT_NATIVE_DEFERRED_DIR` and `VINT_NATIVE_DEFERRED_DXIL`. Both digests matched the SDK audit. The initial validation run caught a missing sampler heap in the fixture. After correction, all 45 comparisons passed with the debug layer, including first, second and mixed masks, narrowed multi-mip views and independent perturbations of B2, B3 and B4. Offline gfx1201 retained all 46 samples, removed 144 lane moves and reduced vector registers from 72 to 57. Measure GPU command time separately.

## Early mesh outputs

[Mesh outputs](../../crates/vint-shader/src/emit/bitcode/opt/tiled/mesh_allocation.rs) advances the allocation in thirteen AMD mesh programs. Mode `1` requires exact count lowering and a proven common header with both counts in range. The shader can then use the two seven-bit counts directly and remove their private shared-memory exchange. Resource reads remain in place. [Early exports](../../crates/vint-shader/src/emit/bitcode/opt/tiled/mesh_exports.rs) (`2`) also moves the original per-vertex stores when dominance, predecessor order and source definitions establish the same output index, values and active lanes. A different count path, occupied block or incomplete proof leaves the relevant operation in place. This is independent of grouped constant reads.

The [private mesh replay](../../crates/vint-gpu/src/native_pass/mesh_replay.rs) uses signed originals and both candidates for seven different binary pairs, covering the thirteen IDs. Use `VINT_NATIVE_MESH_DIR` with the private exports and `VINT_D3D12_DEBUG=1`. Run `mesh_allocation_reference`, `mesh_exports_reference` and `mesh_attributes_reference` separately from other device tests. All ten group prefixes per pair matched the original D32 coverage, generated primitive and thread counts. Synthetic pixel consumers copied all 90 declared attribute vectors, one semantic at a time, to RGBA32_UINT and matched every bit. Offline gfx1201 reports 1,024 bytes of LDS instead of 13,824–29,696 across these producers. A smaller allocation does not establish how much of the geometry pass can be recovered.

Mode `3` extends early exports to eight more programs. Mode `4` also [merges the triangle index exports](../../crates/vint-shader/src/emit/bitcode/opt/tiled/mesh_indices.rs) in seven grouped programs with a proven mutually exclusive fallback. Keep both count paths, the group barrier, the validity flag and the original per-lane triangle. The two former static export sites share one operation through three phi nodes. A different predicate, overlapping paths or a source outside its original dominance region rejects the rewrite. Across 33 private sources and five settings, all 165 translations passed SDK validation. Twelve probes remained unchanged. On gfx1201 the seven new programs used 1,024 bytes of LDS in place of 5,120–17,920, with up to eight additional VGPRs.

The extended GPU tests cover 28 source IDs, 22 distinct binaries and 187 semantic vectors. With the debug layer on, the seven grouped binaries matched D32, primitive counts, coverage and all 39 semantic vectors at ten group prefixes in `mesh_indices_reference`. At the largest prefix they each ran 1,280 mesh threads and emitted 20 triangles including two degenerate triangles. The replay does not submit invalid meshlets to exercise the invalid-input path. Separate compiler tests reject altered fallback and overlapping conditions.

**Grouped counts** (`VINT_NATIVE_MESH_ALLOCATION=5`) moves the [thread-zero exchange](../../crates/vint-shader/src/emit/bitcode/opt/tiled/mesh_grouped.rs) before the vertex transform in the seven grouped programs and eight further terrain and wind programs. Keep the two original count values, invalid path, barrier, wave reads, exports, table and texture accesses. Every loop crossed needs an unavoidable bounded backedge. Six programs contain a safety return after 256 iterations. Only the exact paired-counter pattern with a zero skip and a nonzero eight-bit exit bound proves that return unreachable. Preserve the return and both counters in the binary.

The first wind PSO test lacked a static sampler in the fixture. Once corrected the two images agreed but the control produced no coverage. A unit weight and bone palette produced 2,304 covered pixels. The [replay](../../crates/vint-gpu/src/native_pass/mesh_replay.rs) checks the seven earlier binaries in `mesh_grouped_reference` with `VINT_NATIVE_MESH_GROUPED_DIR`, plus two wind producers in `mesh_wind_reference` with `VINT_NATIVE_MESH_WIND_DIR`. Both also use `VINT_NATIVE_MESH_DIR` for the controls and consumers. All nine matched depth, statistics and 42 semantic vectors across ten prefixes with D3D12 debug. Tightening the wave-read restrictions preserved 51 signed binaries. The other six new producers have SDK and pipeline checks only. The AMD offline compiler reduced shared storage to 1,024 bytes for six of eight new programs with matching synthetic consumers.

### Direct mesh constants

The [mesh constant companion](../../crates/vint-gpu/src/native_pass/mesh_constants.rs) targets eight full source hashes. The [translator](../../crates/vint-shader/src/emit/bitcode/opt/tiled/mesh_constants.rs) moves literal raw reads from A[17] or A[28] to t225 only when a 640 or 1,320 byte extent can be proved. Dynamic reads retain their bounds checks. Preserve the original binding and visibility work and check each direct or dispatch-only indirect command. Verify the actual list, heap, signature, PSO, b0, t252 and t253 again, including any inline offset. Reapply dynamic depth bias when switching either way. Keep the original PSO if the proof fails.

**Restore after draw** (`VINT_NATIVE_MESH_CONSTANTS=1`) restores the original after each command. **Retain pipeline** (`2`) selects the [actual graphics pipeline](../../crates/vint-gpu/src/draw.rs) after binding and rechecks the current range even when the program is unchanged. A rejected binding returns to the original PSO. Keep both pipeline and root lifetimes and the ordinary state invalidation rules. `mesh_constants_reference` exercises both modes, including repeated draws, switches back to the original and a deliberately invalid input. The retained sequence checks 11 pipeline changes for 20 commands.

The [descriptor heap](../../crates/vint-gpu/src/descriptor/host.rs) accepts a fully bounded, aligned staged raw view as well as an individually created one. The walk bound 1,360 bytes this way for all eight shaders. Clear the proof before descriptor reuse and verify the live shift and range. [Measured coverage](indoor.md#28-december-2026-live-mesh-views-overlay-input-and-zero-comparisons) leaves pipeline mismatches on the control path.

Use the ignored [mesh SDK and PSO tests](../../crates/vint-gpu/src/pipeline/created/audit.rs) with the trained shader history, built replacements, matched tune, exact counts and Wave32. In separate processes test allocation 4 with Direct mesh constants off, on and on with grouped rows. After correcting a missing shader replacement initializer in two attempts, 99 recorded graphics recipes passed each arm, including 73 mesh and pixel pairs and 84 with dynamic depth bias. The [offscreen test](../../crates/vint-gpu/src/native_pass/mesh_replay.rs) used signed export pairs and matching pixel consumers on two additional fixture hashes. Both matched 23 semantics, D32 and clip, thread, primitive and coverage counts over ten prefixes, with direct singles and indirect inline offsets. A deliberately incorrect t225 removed all coverage. Check native and fallback commands in real walks before attributing any saving.

## Ray-march inputs

For the classified gathers `87df99711607dd60` and `915ed81ea580a276`, [grouped constants](../../crates/vint-shader/src/emit/bitcode/opt/tiled/march_constants.rs) rewrites only complete reads of A[100] with the original per-component upper bounds. [Shared depth](../../crates/vint-shader/src/emit/bitcode/opt/tiled/march_depth.rs) shares neighbouring B5 samples within one 32-lane group before any divergence. It retains the centre subsample ID and the original order of comparisons for tied depths. These are separate choices. Each is keyed per shader and requires the AMD path and matching structure. The existing indirect records, 68-slice volume, tile classification and output coordinates are unchanged.

The [private replay](../../crates/vint-gpu/src/native_pass/march_replay.rs) requires matching SDK-checked variants in `VINT_NATIVE_MARCH_DIR`, captured signatures in `VINT_NATIVE_MARCH_ROOTS` and the resolved export in `VINT_NATIVE_RESOLVED_CANDIDATE_DIR`. Run the ignored `march_reference` and `resolved_march_origins` tests in the bench GPU crate on Windows. Both classes matched all ten UAVs bitwise on 20 synthetic cases each, including sparse cells, all nine depth winners, packed half offsets, a three-component tail, an explicit zero pad, nonzero bias, inline constants and a near-limit origin. Light-mask and position perturbations changed B11 colour. The replay does not measure game performance.

Shared depth + slices (`VINT_NATIVE_MARCH=6`) also [unrolls the two volume loops](../../crates/vint-shader/src/emit/bitcode/opt/tiled/march_slices.rs) four slices at a time. Each pair of stores keeps its predicate and position. Preserve all zero-work paths, tied winners, partial tails, wrap and the 4,097-step limits. In the offline gfx1201 comparison the 68-slice tail executed the same 136 stores with 17 loop waits instead of 68. Static code size grew by 472 bytes per shader. `slice_march_reference` matched all ten outputs on both classes over 20 cases each. `payload_slice_march_reference` repeats them with direct reads and the proven fallback using the extra `VINT_NATIVE_MARCH_PAYLOAD_DIR` export.

## Compact resource bindings

Enable `VINT_NATIVE_COMPACT=1` alongside native temporal GI, material masks or handwritten final gather. The [layout](../../crates/vint-gpu/src/native_pass/compact/layout.rs) keeps the same eight user words. The [build step](../../crates/vint-gpu/compact_build.rs) substitutes only literal table and byte-offset lookups in each HLSL program. It rejects unaccounted lookups. Temporal and mask programs use 52 DWORDs, opaque and translucent gather 48 and 52. The alternate signature includes the original static samplers.

The [compact pass](../../crates/vint-gpu/src/native_pass/compact.rs) first requires the regular native pass to qualify. Keep the original bind for resource preparation, ordering and lifetime. Check the actual user block against both staged bases. Resolve every entry and shift again on each dispatch. Missing words, wrapped indices, stale tables or an unknown bias keep the ordinary bindings. A successful bind retains its root and PSO through list execution. For indirect work, restrict selection to the unbatched handwritten route with the original group base at word 6, eight dispatch records, unchanged arguments and the reset to zero. [Restore the original root and PSO](../../crates/vint-gpu/src/draw.rs) and invalidate the compute argument cache. A subsequent dispatch must bind every required root argument again.

## AMD expression placement

`VINT_NATIVE_PLACEMENT=1` includes probe specialisation on AMD. It takes precedence over Native lighting there. Elsewhere Native lighting works independently. The [placement pass](../../crates/vint-shader/src/emit/bitcode/opt/placement.rs), adapted from the same archive's `crates/larp-shader/src/emit/bitcode/opt/values.rs`, moves eligible expressions closer to their uses subject to control flow and loop constraints. Only an explicit uncached activation translation on that worker can run the pass. Both layouts have independent DXIL pins. A rejected translation uses the ordinary pipeline. The ordinary cache key remains unchanged by this addition.

SDK validation passed for both activation layouts. Specialised DXIL size changed from 145,620 to 135,096 bytes for the ordinary layout and 115,964 to 105,976 for the promoted layout. The sparse direct 8,160-group [replay](../../crates/vint-gpu/src/native_pass/probes/device.rs) matched the specialised shader bitwise across all 12,624,320 words including ray payloads for both layouts. The 28-word layout also matched with promotion enabled and disabled. For this comparison, supply the corresponding private `VINT_NATIVE_PROBE_DIR` alongside each invocation of `native_lighting_inputs`. The directory must contain the matching original root from compute analysis. Code size alone cannot establish register pressure or execution time. This experiment is separate from the [independent activation shader](hybrid.md#independent-probe-activation-replay).

## Ray value checks

`VINT_NATIVE_RAY_CLASSES=1` selects [companions](../../crates/vint-gpu/src/shader_replace/ray_classes.rs) for the reviewed `f22a`, `6d7f`, `b58e`, `3592` and `36f0` ray programs. The [build filter](../../crates/vint-gpu/src/shader_replace/ray_classes/filter.rs) requires the complete class decoder and checks its uses. It takes the magnitude bits once and compares them with the infinity pattern. No floating-point arithmetic, traversal or binding changes. The replacement must match its full digest and views, including positions, and both DXIL containers must agree on features, signatures and pipeline validation data. The log names each selection.

The `synthetic_ray_classes` offscreen test compared 294,912 raw words and mask results with the original and required all four witnesses against an incorrect branch, with and without D3D12 debug. Combined gfx1201 ISA size across the five programs fell from 283,824 to 263,772 bytes. This alone says nothing about traversal time.

## Legacy multiplication

For eight selected AMD programs, [legacy multiplication](../../crates/vint-shader/src/emit/bitcode/opt/tiled/products.rs) removes individual zero checks only when the operands prove the same result under the legacy rule. No general finite-input assumption, fused operation or unguarded zero shortcut is allowed. `VINT_NATIVE_PRODUCTS=1` is independent of wave size and rejects conflicts with the existing arithmetic trials. Use the dev-only [probe](../../crates/vint-shader/src/emit/bitcode/opt/tiled/products_probe.rs) in the bench tests. The guarded and specialised variants matched all 8,192 × 12 raw outputs. Deliberately dropping the checks produced two negative-zero and four NaN witnesses. `products_material_reference` matched six pixel shaders with both light directions and four bounded views per shader. The synthetic execution exercises the actual emitted code.

**Zero checks in lighting** has separate Pairs (`VINT_NATIVE_ZERO_TESTS=1`) and Chains (`2`) modes. The [pair pass](../../crates/vint-shader/src/emit/bitcode/opt/tiled/zero_tests.rs) compares the smaller magnitude with zero and leaves other consumers of a comparison intact. [Chains](../../crates/vint-shader/src/emit/bitcode/opt/tiled/zero_chains.rs) carries this test across consecutive guarded products in four shaders. Each intermediate product still rounds and participates in the test, including zeros caused by underflow. Pairs remains in effect on four other shaders. The [arithmetic replay](../../crates/vint-gpu/src/native_pass/products_replay.rs) compares 16 raw words per input, with five variants and four required negative controls. After preventing the compiler from simplifying the deliberately wrong trees, all 73,728 inputs matched in three hardware runs. A separate six-material comparison covered both light directions, both colour targets and depth and stencil. See [first-circuit results](indoor.md#28-december-2026-live-mesh-views-overlay-input-and-zero-comparisons).

## Depth, stencil and overlay copies

[Combined depth and stencil](../../crates/vint-gpu/src/host/plane_pair.rs) (`VINT_NATIVE_PLANE_PAIR=1`) can finish both twins in one draw on hardware supporting pixel shader stencil output. Require a whole, single-sampled, single-mip D24S8 destination and readable R16 and R8 twins of equal extent. Retain the original query exclusion and layout transitions. Missing support or setup retains the existing conversion and two copies. The offscreen test compared every pixel at 4K, including 65,536 depth steps and all 256 stencil values. All six runs matched. Across five runs without the debug layer, the median of GPU means for 64 marks per arm was 0.11660 ms before and 0.06652 ms after per exit.

[Direct overlay blur input](../../crates/vint-gpu/src/overlay/composite.rs) (`VINT_NATIVE_PANEL_SOURCE=1`) reads the untouched source for the first translucent panel on a matching full 4K SDR copy. Keep the presentation copy. Later panels, scaling, other formats, generation or any earlier overlay retain the original input path. Eight offscreen comparisons matched bitwise including blur on and off, all three accepted RGBA8 source formats and the opaque-first fallback.

## Constant buffer cache

`VINT_NATIVE_CONSTANTS=1` lets repeated root and table constant bindings share the same scheduled scratch fill on one list. The [32-entry cache](../../crates/vint-gpu/src/draw/native_constants.rs) checks recording identity, refresh epoch, GPU writes, descriptor generation, address, size, copied length and source identity or fill phase. Collisions miss. Owned or unsupported ranges and pending writes take the ordinary path. Reads still occur at close or submission and the list retains the scratch resources through retirement. There is no cross-list content reuse.

Read `native constant scratch fills` at shutdown. `recorded` counts insertions, `root_reused` and `table_reused` count hits, `saved_fill_bytes` counts duplicate scheduled bytes and `fallback` counts rejected candidates. These are process totals. The device replay checks the uploaded bytes after a post-close edit and invalidation across a deferred title copy. The key tests also check that a GPU write declaration forces a miss.

## Handwritten gather first-circuit screens

On 27 December 2026 the RX 9070 XT and Ryzen 9 5950X ran release bench SHA-256 `29de22c1d4983d4336efa66f0f8c29239de82d3ba7cde73ba4c5b3c4aa331a47` with [the indoor runner](walking.md#screen-real-gameplay-fps-on-the-first-circuit). Precompile and screen used `--preset 4k-native-pro`, 3840 by 2160 FSR 4.1 Native AA, frame generation off, adaptive retained mips on and matched input history, independent seed and warm cache. Set `VINT_NATIVE_GATHER`, `VINT_NATIVE_PLACEMENT`, `VINT_NATIVE_CONSTANTS` and `VINT_NATIVE_LIGHTING` to 0 for control. Use 5 for Handwritten, 1 for placement and 1 for constants, separately and together. Only the specialisation control sets Native lighting to 1. Draw changes below are relative to the initial control.

| First circuit | Presents | FPS | 1% low FPS | p95 ms | Worst ms | Draws per present | Draw change |
|---|---:|---:|---:|---:|---:|---:|---:|
| Control | 311 | 22.35 | 18.20 | 50.273 | 56.634 | 8,434.62 | - |
| Handwritten | 307 | 22.72 | 19.20 | 48.740 | 54.616 | 8,355.84 | -0.93% |
| AMD placement | 325 | 22.83 | 17.42 | 49.894 | 64.487 | 8,287.89 | -1.74% |
| Constants | 318 | 22.33 | 17.27 | 50.239 | 58.329 | 7,919.46 | -6.11% |
| All three | 319 | 23.63 | 20.03 | 46.713 | 50.151 | 8,439.00 | +0.05% |
| Probe specialisation only | 312 | 23.27 | 19.78 | 47.778 | 50.984 | 8,249.42 | -2.20% |
| All three repeat | 318 | 23.49 | 20.46 | 46.776 | 49.547 | 8,385.86 | -0.58% |
| Control repeat | 305 | 22.22 | 19.15 | 49.334 | 54.107 | 8,437.44 | +0.03% |

The initial and reversed pairs each screened 5.71% higher with all three enabled. Draws changed by +0.05% and -0.61% relative to their respective controls. One repeat control failed to align from the sofa and produced no score. Its fresh retry completed. The seed and save sources were unchanged. All eight screens had zero flagged rows, cap warnings, rejected blobs and pipelines made without a blob. Placement loaded 5,785 blobs and the others 5,783.

Both combined processes recorded the three kernels 1,234 and 1,254 times each. The constants-only process reused 464,652 table fills and zero root fills, saving 50,908,016 scheduled bytes. Its different draw population and flat FPS do not establish a gain. AMD placement screened 1.88% below specialisation alone with 0.47% more draws. These runs do not attribute the combined result to a particular optimisation.

A separate unscored profile enabled all three and `VINT_LIGHTING_PROFILE=2`. Across 252 measured presents, the [split counters](rt-lighting.md) showed 252 complete pairs, zero discarded parts and zero unpaired dispatches. Both minimum and maximum were 259,200 groups per pair. All 252 direct activations had 8,160 groups. The process recorded 1,462 of each logical dispatch. Two reference images showed lit rooms and 4K Native AA with frame generation off. These checks cannot establish a pixel match in motion or detect lost work before clamping.

## Settled 4K comparison

The same release, settings and hardware ran four separate [settled walks](walking.md) on 27 December. Only Handwritten, AMD expression placement and Constant buffer cache changed. The [reversed comparison](../../tools/house_match.py) accepted the control, trial, trial, control sequence. All four runs recorded the configured 60 FPS cap, with frame generation off. All loaded 5,783 regular blobs with zero refusals or new builds, zero flagged rows and no startup or cap warnings. Every attempt completed and verified the source saves and seed.

| Settled walk | Presents | FPS | 1% low FPS | Mean ms | p95 ms | p99 ms | Draws per present |
|---|---:|---:|---:|---:|---:|---:|---:|
| Control 1 | 324 | 22.63 | 18.96 | 44.197 | 48.696 | 52.213 | 8,295.01 |
| All three 1 | 328 | 23.72 | 20.68 | 42.164 | 46.344 | 47.659 | 8,349.96 |
| All three 2 | 337 | 23.47 | 20.04 | 42.605 | 47.211 | 49.489 | 8,249.41 |
| Control 2 | 322 | 22.80 | 17.38 | 43.861 | 48.391 | 55.472 | 7,959.69 |

Across the two walks per setting, mean FPS rose from 22.71 to 23.59 (+3.88%). The 1% low rose from 18.17 to 20.36 FPS and p95 fell from 48.54 to 46.78 ms. Average draws increased 2.12%. Both trials beat both controls. Matched-section FPS went from 22.78 to 23.63, with all eight sections faster. The trial saved 1.64 ms on average. At 42.38 ms per frame the remaining gap to 60 FPS is 25.72 ms. Every measured interval exceeded budget.

The combined processes recorded 1,804 and 1,781 dispatches of each kernel. They reused 682,234 and 781,550 table fills and zero root fills. The eight reference views showed lit interiors, shadows and reflections. Different camera angles and the small sample leave material and temporal parity open. Keep all three off by default. Next compare Handwritten plus ordinary Native lighting with and without placement and cache, checking GPU timing separately. See [other native candidates](native-comparison.md#other-measured-lighting-candidates) and the [4K critical path](indoor.md#27-december-2026-shader-work-across-variants-at-4k).

## 4K lighting checks

On 27 December 2026 the RX 9070 XT ran an unscored indoor walk with both new switches, `VINT_NATIVE_AUDIT=1`, `VINT_LIGHTING_PROFILE=2`, `--preset 4k-native-pro` and frame generation off. The iterate bench SHA-256 was `667d3100d2e1617fe005883234eb9740c7ca501bc81024900cbf3c5939dfef23`. Each new kernel recorded 1,393 times across the process. The audit compared 4,113,249 eligible root blocks with zero differences. Across 257 measured presents the [lighting counters](rt-lighting.md) recorded 257 complete activations and 256 complete gather pairs with no unmatched batches. Every pair totalled 259,200 groups. The two reference views showed lit interiors and the expected Native AA settings. They do not establish temporal or pixel equivalence.

After the translator rebuild the first control precompile here took 143 seconds. The first enabled precompile completed all 93,566 jobs in 115 seconds, including one job still outstanding at the 60-second warning. The runner used `--set VINT_PRECOMPILE_IDLE_SECONDS=480` for offline precompilation. The next launch finished its queue in about six seconds. The three companions are created directly with the matching root during ordinary compute pipeline preparation. The driver can reuse its own cache. VINT's blob counters cover the regular pipelines and exclude those companion creations.

## Lighting first-circuit screens

Release bench SHA-256 `7ea28edcbc0c266c2f034f15ced0827753166f0881a2ec27c01d3b054b3f37f9` ran on the same RX 9070 XT and Ryzen 9 5950X with `--preset 4k-native-pro`, Native AA, frame generation off and adaptive retained mips fixed. The release precompiles took six seconds with both features off and five seconds with both on after warming. Each screen loaded 5,783 regular blobs with no refusals, new builds, flagged rows or cap warnings. The source saves and seed were unchanged.

| Switches | Presents | FPS | 1% low FPS | p95 ms | Draws per present | Draw change |
|---|---:|---:|---:|---:|---:|---:|
| Control | 311 | 22.67 | 19.68 | 48.049 | 8,355.95 | — |
| Both | 311 | 22.76 | 19.46 | 49.295 | 8,433.29 | +0.93% |
| Lighting only | 321 | 22.96 | 19.62 | 47.479 | 8,254.08 | -1.22% |
| Gather only | 314 | 22.23 | 19.16 | 49.359 | 8,185.68 | -2.04% |

In table order the process counts for activation, gather 0 and gather 1 were `—`, `1270 / 1270 / 1270`, `1240 / 0 / 0`, `0 / 1253 / 1253`. A dash means the switches and diagnostics were off. The screen JSON SHA-256 values in the same order were `50c2c784d293443197134bfa5e04b399a7baeff05baa9541ec60d25333f9b318`, `e13ad0d85fabb20e3961a8d53e712e73247d46506abd8da98ea1ea4fdc44caca`, `5a9d4f99e653a01c6306b34b5bf9a60b292856f4b12fca411165f08cbb57c0dc`, `3eaf362bba9f501e5c920c1db2efe9a3aacf38817063158e91b3b23211f4e7e5`.

Lighting alone changed FPS by +1.29% with fewer draws. Gather alone changed FPS by -1.92% despite fewer draws. The isolation run below separates those effects. The combined screen changed FPS by +0.41% with 0.93% more draws and 1.246 ms higher p95. These single circuits include different work populations and give no evidence of a sustained improvement. Keep both switches off. Next compare whole phase 1 with timing-only markers against the tuned lighting control, then verify consecutive pre-upscale history before any broader substitution. The target remains 16.67 ms at 4K Native AA with frame generation off.

## Isolating final gather

In a bench build `--set VINT_NATIVE_GATHER=4` enables the comparison only. The [selector](../../crates/vint-gpu/src/native_pass/lighting.rs) changes routes by frame, then reverses each four-frame block. All four paths use one [timing interval per logical dispatch](../../crates/vint-gpu/src/draw.rs) covering all eight parts, including PSO changes and base resets. Shader only retains the original eight calls. Batch only submits a single call with the original shader. Changing the mode never changes the split or the group limit. The launcher exposes only fixed routes. Unknown settings use the original.

Use the [4K indoor runner](walking.md) with `--preset 4k-native-pro --mode profile --set VINT_NATIVE_GATHER=4 --set VINT_LIGHTING_PROFILE=1`. Repeat with profile level 2 for invocation counters. Use `python -B tools/lighting_profile.py <private-walk>` and inspect [gather_comparison](rt-lighting.md). Do not combine timing and counter data. Watch for missing routes, unmatched calls, clipped spans or fallback to ordinary part markers.

On 27 December 2026, iterate bench SHA-256 `3e9ad5c1fbf64007682f6e6c6f7878e959ea995c64f93f1c2614b7fa352a8a97` ran on an RX 9070 XT and Ryzen 9 5950X at 4K Native AA without FG. These are graphics queue times in milliseconds for the two gather variants together. Setup includes their adjacent clamps, waits, tails and binds. It excludes other stages. Development builds were running during profiling. Treat the numbers as diagnostic.

| Route | Pairs | Mean ms | Median ms | p95 ms | Mean with setup ms |
|---|---:|---:|---:|---:|---:|
| Original | 76 | 1.979 | 1.937 | 2.181 | 1.984 |
| Shader only | 76 | 1.832 | 1.790 | 2.098 | 1.837 |
| Batch only | 75 | 1.976 | 1.938 | 2.244 | 1.981 |
| Both | 75 | 1.834 | 1.792 | 2.146 | 1.839 |

The wider `gather_spans` measure also covered all 302 pairs. It sums consecutive complete phase 1 markers from the list start through the last lighting tail before a phase change. In table order the means were 2.972, 2.823, 2.968 and 2.830 ms. That wider interval retains the shader saving. It covers only the contiguous lighting work containing the pair.

All 302 timing pairs included setup. In the separate hardware counter capture the original, shader, batch and combined routes had 64, 64, 64 and 66 pairs. Every pair totalled 259,200 groups. Neither capture had an unmatched variant. The shader saved about 0.145 ms of observed GPU execution in either submission mode. Batching changed the mean by less than 0.003 ms in both directions. This does not reproduce the older full-frame slowdown inside the GPU commands. The comparison cannot isolate CPU submission, whole-frame waits, or changes in work outside the gather.

## Gather isolation screens

On the same hardware, release bench SHA-256 `fa31caa5ab0a141ff63b0182577ea0f263c5a00d028ca92012a986805ad0ae15` ran the [first circuit](walking.md#screen-real-gameplay-fps-on-the-first-circuit) with `--preset 4k-native-pro`, FSR 4.1 Native AA, FG off and adaptive retained mips fixed. Native lighting stayed off. Each successful run loaded 5,783 regular blobs with no refusals, new builds, flagged rows or cap warnings. The runner verified the original saves and seed after every attempt. Draw changes use the first control.

| Mode | Presents | FPS | 1% low FPS | p95 ms | Worst ms | Draws per present | Draw change |
|---|---:|---:|---:|---:|---:|---:|---:|
| Control | 313 | 22.71 | 18.75 | 47.611 | 54.338 | 8,326.66 | - |
| Shader only | 313 | 22.69 | 19.58 | 48.579 | 51.397 | 8,470.15 | +1.72% |
| Batch only | 307 | 22.15 | 12.06 | 49.555 | 159.227 | 8,196.86 | -1.56% |
| Shader and batch | 305 | 22.09 | 19.31 | 49.617 | 52.865 | 8,498.08 | +2.06% |
| Buffer reuse only | 310 | 22.50 | 19.33 | 49.575 | 53.488 | 7,986.84 | -4.08% |
| Batch repeat | 302 | 22.15 | 18.81 | 49.625 | 55.086 | 8,377.00 | +0.60% |
| Control repeat | 311 | 22.18 | 18.56 | 49.689 | 55.713 | 8,250.19 | -0.92% |

The first Shader only launch ended with `DXGI_ERROR_DEVICE_HUNG` (0x887A0006) after 642 pairs and supplied no breadcrumbs. It has no score. The retry, Batch only, Shader and batch, and Batch repeat recorded 1,198, 1,178, 1,247 and 1,171 dispatches per variant over their full processes. A separate unscored Shader only profile with `VINT_D3D12_DRED=1` completed 1,602 pairs without reproducing the device failure. The faulting command is unknown. Keep the experiment off pending repeated stability checks with device diagnostics.

Combined gather was 2.71% below the initial control. The second control itself fell 2.34%. In reversed order the batch screen was within 0.2% of the adjacent control. The 159 ms frame did not recur. The shader timing result did not translate into a demonstrable FPS gain. No route here establishes a sustained regression or improvement. For attribution, inspect queue gaps and CPU submission around the same lighting work in matched profiles. Use settled walks before making a performance decision.

This first [buffer reuse](memory.md#native-ownership-experiment) build saw zero eligible mirror refreshes and zero fallback decisions. Its screen cannot measure reuse. That observation prompted the separate upload bounds experiment.

## Buffer reuse upload screen

Release bench SHA-256 `ef68cd8339063f582d4f4be681f39a53743af7353362daf519258967c2807cc1` included the [upload bounds path](memory.md#native-ownership-experiment). Only `VINT_NATIVE_OWNER` changed. This new pair used the same hardware, preset and cache policy as the gather isolation screens. Both attempts completed on the first try with unchanged saves and seed, 5,783 regular blobs loaded, no refusals or rebuilds, no flagged rows and no cap warnings.

| 4K Native AA, FG off | Presents | FPS | 1% low FPS | p95 ms | Draws per present | Draw change |
|---|---:|---:|---:|---:|---:|---:|
| Control | 306 | 22.46 | 19.20 | 49.405 | 8,111.30 | - |
| Native buffer reuse | 305 | 21.98 | 16.87 | 50.658 | 8,421.67 | +3.83% |

Across the process, the upload path computed 7,760 bounds while sampling fresh writes and fell back 15,960 times. No registered mirrors were eligible. The screen changed FPS by -2.12% with more draws and a slower tail. The counters demonstrate execution only. Keep reuse disabled. Next compare journal search time against generation lookup cost for the same number and size of uploads and include alias resets.

## Independent probe activation replay

The [HLSL kernel](../../crates/vint-gpu/src/native_pass/probes.hlsl) runs offscreen. Native lighting in the launcher still selects the verified DXIL specialisation. The full original also generates ray payloads and updates probe records. Running the independent subset in its place would omit those writes.

One 32-thread group clears 128 elements per layer even for an inactive probe. Negative and NaN depth skip further activation. The kernel decodes 13-bit pixel coordinates, applies seeded 24-bit jitter, reduces supplied history and edge terms, selects the 88 or 96 ray cap and stores the packed bin and ray count. The atomic adds the count to a histogram. It does not return an allocation index to the program. No append order or indirect argument write is inferred.

The [replay](../../crates/vint-gpu/src/native_pass/probes.rs) checks a CPU reference against all synthetic GPU outputs. Inputs include sparse and full workloads of 8,160 probes, single-bin contention and the 4,096 layer clamp. A separate [device comparison](../../crates/vint-gpu/src/native_pass/probes/device.rs) uses the original ordinary shader and root from a private precompile with `--set VINT_ANALYSE_COMPUTE=39f0e9aeb156a61c`. Set `VINT_NATIVE_PROBE_DIR` to that private compute directory and run the following command.

```powershell
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- native_pass::probes --include-ignored --test-threads=1
```

On the RX 9070 XT the original and independent kernels matched all storage for 33 inactive probes at zero, one and three layers. With 32 active probes, one layer, a forced maximum floor, offsets of −1, −0.5 and 0 and divisors 1, 2 and 3, the packed words and complete histogram matched. In separate sparse and full 8,160-group cases with invalid history depths, one layer, zero floor, a supplied history score of 1 and a negative quarter offset, the packed words and histogram also matched. The fixture deliberately controls the input score. It cannot validate scene visibility, disocclusion, ray directions or temporal updates. Reconstruct and compare those before enabling live independent activation.

## What the depth shader changes

The [4K workload](indoor.md#what-reaches-the-pixel-stage) identified a pair of blur kernels. Their output depends on dynamically selected inputs and filtering rules. Establish the filter's complete resource contract before attempting a replacement. The first [native kernel](../../crates/vint-gpu/src/native_pass/depth_tile.hlsl) instead reads one depth component and writes one maximum per 16×16 tile. Four 64-lane waves each reduce an 8×8 quadrant. A group barrier precedes the final reduction. The [build script](../../crates/vint-gpu/build.rs) compiles the shader with DXC and embeds it in vint.

The [host pipeline](../../crates/vint-gpu/src/pipeline/host.rs) keeps the original PSO. The optional [companion PSO](../../crates/vint-gpu/src/native_pass.rs) requires matching full shader container, signed translated code and root signature digests and the recorded user-data layout. Replaced stages are excluded. The device creates the helper with the same root signature when preparing the host pipeline. It has no separate title key or cached title blob. A new translation or incompatible driver can leave the feature inactive. Never update the pins solely to get a hit.

[Recording](../../crates/vint-gpu/src/draw.rs) retains ordinary resource preparation, descriptor placement and visibility. Only a direct 240×135×1 group grid with separate resolved slots is eligible. Converted thread counts, indirect work, missing lists and split dispatches stay on the regular path. The list retains the helper and restores the original PSO around one dispatch. No roots, targets, barriers, resource lifetimes or history ownership change. Two heap slots do not establish distinct backing allocations. This same-interface shader makes no assumptions about a particular camera, producer or following consumer. Never use these checks alone to redirect an intermediate or suppress a subsequent command.

## What a binding hit means

The [layout](../../crates/vint-gpu/src/draw/native_bind.rs) precomputes table positions and consecutive constant spans once per translated compute stage. Each bind reuses the ordinary table builder and resolves all sources again. Missing or reordered placements, short parameters, special resource-dependent words and oversized blocks fall back to the general loop. This path does not cache descriptor contents. The shader translation key remains unchanged.

The end-of-run root-block log reports filled blocks, live fallbacks, comparisons and mismatches for eligible layouts. It excludes unsupported layouts. A comparison mismatch invalidates the trial. The dispatch log samples up to 64 direct calls per candidate object. Each pair contains heap indices from the current prepared list. They do not establish a producer-consumer relationship across lists. Check the [pass recorder](picture-design.md#prove-the-bindings-before-writing-an-override) before making such a claim. Check the separate native depth count for actual execution. Zero native dispatches cannot establish performance.

## Depth and bindings diagnostic walk

On 27 December 2026 an RX 9070 XT ran the indoor profile with native compute bindings, depth tiles and diagnostics enabled, `--preset 4k-native-pro` and frame generation off. The iterate bench SHA-256 was `1e1e918a83eeed9c3a42916d165082995856cac18f1e726c8946724d7faa5e49`. The process reported 1,725 native depth dispatches, 5,147,402 eligible binding comparisons and zero differences. Both blur directions issued direct groups at 240×135, 120×68, 60×34, 30×17 and 15×9. Those observations identify candidates for a subsequent producer and consumer capture. They establish neither resource identity nor performance.

## Depth and bindings first-circuit screen

On the same RX 9070 XT and Ryzen 9 5950X, both arms used release bench SHA-256 `d2c199dff17141e9727e110574c43c5666cd30db766627f9a849c90ac2b5674a`. Toggle compute bindings and depth tiles together for this comparison. Both precompiles scheduled 93,566 jobs. Each accepted launch loaded 5,783 blobs with zero refusals or rebuilds. Both used adaptive retained mips. Neither reached the cap or flagged work.

| 4K Native AA, FG off | Presents | FPS | 1% low FPS | p95 ms | Draws per present |
|---|---:|---:|---:|---:|---:|
| Control | 313 | 22.43 | 17.73 | 49.562 | 7,875.92 |
| Both rendering switches | 310 | 22.40 | 18.91 | 49.461 | 8,268.08 |

Two earlier controls failed during automatic setup. One could not align from the sofa and one did not reach the turn. Each attempt verified the original saves and seed were unchanged. The accepted screen JSON SHA-256 values were `5c6c80e8c0397717641432f8c1ced33f8b38deb6eab1e2e4467fbc219b47bbf3` and `4bf6feaf380fa303f103b3f1d6f5e55abfd6630a64c9d163cdfedbb2de0a5d79` in table order.

Across the entire trial process the runtime filled 3,704,873 eligible root blocks and used 1,185 native depth dispatches. The direct dispatch counts cover prepared candidates. With diagnostics off, rejected signatures and PSO creation failures log at preparation and are outside those counts. The separate diagnostic walk showed the expected room, character and 3840×2160 Native AA overlay. Its two camera positions do not prove pixel equivalence.

The screen changed FPS by −0.14% with 4.98% more draws per present. This is an execution check with different work populations. No settled comparison or sustained gain is claimed. Keep both paths off by default. Next, isolate binding preparation against table records and root spans and compare depth dispatch GPU time separately before attempting broader pass ownership.

## Reproduce the checks

Run from the repository root on Windows. [Offscreen tests](../../crates/vint-gpu/src/native_pass/replay.rs) generate depth inputs, sweep maxima and check signed-zero ties, repeated extrema and untouched guard pixels. The synthetic GPU test needs a compatible adapter and no title files.

```powershell
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- native_
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- native_pass::replay::synthetic_depth_tile --ignored --exact
python -B tools/workload.py --gpu
```

For a private comparison collect the depth pipeline with `--set VINT_ANALYSE_COMPUTE=5c6224a6bc3a4066` during [bench precompile](walking.md). Point `VINT_NATIVE_REPLAY_DIR` at the resulting private compute directory with the matching DXIL and root file. Run the following command.

```powershell
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- native_pass::replay::reference_twice --ignored --exact --nocapture
```

The control runs twice on fresh resources at 259×293 and 3840×2160. Compare it against the mathematical result and the embedded kernel bit for bit. Synthetic R32 float input and four-channel float output do not verify actual gameplay pixels. Keep all fixtures and logs outside the checkout.

Use [matched release screens](walking.md#screen-real-gameplay-fps-on-the-first-circuit) with `--preset 4k-native-pro` on every invocation. For depth and bindings toggle only `VINT_NATIVE_DEPTH_TILES` and `VINT_NATIVE_BIND`. For the new lighting and cache trials follow the [switch combinations](hybrid.md#handwritten-gather-first-circuit-screens) above with the same prewarmed build. Keep diagnostics off. Check the seed, route, work counts, cap warnings and pipeline misses. Require separate settled walks and visual validation before changing defaults.

## Hustler-AMD

Reviewed at `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes. [Macko beta 8](https://git.gtahub.st/Macko/hustler-amd/src/commit/651340dcab2c67a33c0b85dea4d6223256a3bc31) is the source reference. See the [comparison](native-comparison.md#hustler-amd) for the original authors and differences from stock Hustler. All six switches default to off. Experiments → Hustler-AMD has a group action independent of the hybrid preset. Use the 4K core first to reproduce the native comparison. Display mode, rate cap, FSR and frame generation remain separate settings.

| Switch set to 1 | Behaviour |
|---|---|
| `VINT_HUSTLER_PROFILES` | [AMD per-program tuning](../../crates/vint-shader/src/emit/bitcode/opt/hustler.rs) adapts 53 Whiskey profiles. Seven Standard and three NoHoist entries already match VINT and keep their keys. With dead-code removal and reuse enabled, applicable profiles change expression sharing, coalesce proven neighbouring dwords, move constant descriptor pairs out of loops or recompute cheap integers and casts near use. Four material and checker programs retain early sharing to protect native view proofs. |
| `VINT_HUSTLER_PROBE` | The [probe split](../../crates/vint-shader/src/emit/by_hash/hustler_probe.rs) checks the exact program length, code key and far destination. A wave with no remaining samples runs a private copy of the clearing loop, preserving the original final exit and writes. An ordinary probe companion with an unrecognised translation cannot override it. |
| `VINT_HUSTLER_CONSTANTS` | [Per-list constant reuse](../../crates/vint-gpu/src/draw/native_constants/hustler.rs) includes existing deferred fills, a second table for displaced fills, and 256-byte-aligned raw descriptors up to 64 KiB. Refresh and ordering checks still run. Recording identity, retained heap and resource, offset and size protect reuse. The memo retires before slots return to the allocator. Collision hits are included in native fill totals. |
| `VINT_HUSTLER_COUNTERS` | [Ray shader companions](../../crates/vint-gpu/src/shader_replace/quiet.rs) omit 66 position-count calls across six VBuffer programs in non-diagnostic builds. [Compilation](../../crates/vint-gpu/ray_build.rs) checks the removed function. Runtime requires the matching control digest and identical validation metadata except for u252. The original root signature and all rendering atomics remain. |
| `VINT_HUSTLER_GI` | [Temporal GI](../../crates/vint-gpu/src/native_pass/gather/temporal.hlsl) checks eight opposing pairs against surface depth during the first eight frames of history. New diffuse and rough specular estimates include accepted neighbours. This can soften fine detail and costs extra reads. |
| `VINT_HUSTLER_REFLECTIONS` | [Reflection history](../../crates/vint-shader/src/emit/by_hash/hustler.rs) changes sparse-ray variance and young history for `7188` and `4031`. [Mask noise](../../crates/vint-gpu/src/native_pass/gather/masks.hlsl) cycles over 256 frames instead of eight. |

With native temporal or masks enabled the [native variants](../../crates/vint-gpu/src/native_pass/hustler.rs) preserve the original translated fallback. Without them the corresponding quality rules apply during translation. Compare these options using [separate picture sequences](walking.md#capture-gi-and-reflection-comparisons). They intentionally change the reference image.

The Windows SDK validated 53 of 53 profile pairs with unchanged bindings. Twenty-five emitted different code. Material tests covered `48e7`, `21e7` and `e3bc` including both render targets and depth/stencil. The checkerboard replay compared six UAVs across eight fixtures and 64 grouped views. Two additional material variants (`a944` and `1cd9`) have SDK checks only. The ten ordinary temporal and mask builds retained their hashes. D3D12 checked five layouts each for young GI and noise wrap. The gfx1201 offline probe compilation used 448 → 528 scratch bytes, 87 → 99 scalar registers and 256 vector registers in both cases. These numbers alone do not predict gameplay performance.
