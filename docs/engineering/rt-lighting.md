---
id: "rt-lighting"
title: "Lighting and hardware ray intersections on the RX 9070 XT"
kind: "observation"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["lighting","rdna4","gpuperfapi","dxr","ray-query","screen-probes","shader","rx-9070-xt"]
symbols: ["RayTriTests","RayBoxTests","TraceRayInline","Proceed","ScreenProbes_ActivateRays","39f0e9aeb156a61c","VINT_RT_RECORD_BATCH","instance_addresses","VINT_LIGHTING_PROFILE","SHARE_OFFSETS","lighting_profile"]
---

# Lighting and hardware ray intersections on the RX 9070 XT

The 15 December 2026 [pre-QA indoor capture](quality.md) shows **hardware intersections are active**. Neither the render timestamps nor the exposed discrete counters establish the fraction of the ray accelerators' peak throughput in use.

## Evidence and timing boundaries

1. A release bench run used the RX 9070 XT with DXR tier 1.1. Trace [structure builds](../../crates/vint-gpu/src/rt.rs#L4038), [known ray programs](../../crates/vint-gpu/src/bvh.rs#L280) and [replacement selection](../../crates/vint-gpu/src/pipeline.rs#L189) separately. VINT can translate non-ray work in an otherwise ray-traced pass.
2. In a separate 493-present walk the marked graphics intervals averaged 20.934 ms per present. Phase 1 lighting accounted for 6.806 ms. Phase 78 structure builds accounted for another 0.802 ms. A group of 13 phase-1 program labels with inline ray queries spanned 0.368 ms. The water phase added 0.146 ms in query-containing labels. These are whole dispatch stretches. They include other instructions and waiting. The [queue overlaps](queues.md) and [marker boundaries](gpupasses.md) prevent treating them as additive critical-path savings.
3. SDK disassembly of the selected replacements identified `TraceRayInline` and `Proceed` in all 64 programs with structure views, out of 86 overrides. Historical gfx1201 compiler output matched three active DXIL files by digest. Their ISA includes `image_bvh8_intersect_ray`. The [RDNA 4 ISA](https://gpuopen.com/download/rdna4-instruction-set-architecture.pdf#page=140) describes hardware intersection and shader-controlled traversal. A shader loop does not by itself imply software intersection.
4. A separate stationary, warm, isolated run used GPUPerfAPI 4.4.3.1 and the same settings. Program and phase sweeps ran separately. No captured list was replayed, the camera did not move and clock mode was left unchanged. Each sweep used one hardware pass and excluded its boundary frames. Compare against the [AMD counter definitions](https://gpuopen.com/manuals/gpu_performance_api_manual/counters/). One ray can trigger many intersection tests.

| Phase | Mean triangle tests per frame | Mean box tests per frame |
|---|---:|---:|
| Lighting | 1,067,031 | 12,218,623 |
| Scene and water | 16,287 | 149,042 |

Each coarse measurement covered eight full frames. The program sweeps covered three full frames per counter group. The two columns were collected over different frames. Of the 106 discrete counters exposed on this installation, four covered ray test counts or rates per wave. None provided a direct ray-accelerator utilization percentage. Render scale, temporal filtering and ray counts remained unchanged.

## Profiling individual lighting commands

Use the [indoor runner](walking.md) in a bench build with `--mode profile --set VINT_LIGHTING_PROFILE=1` to bracket commands inside phase 1 on the graphics queue. Use `2` for additional [D3D12 pipeline statistics](../../crates/vint-gpu/src/cardzones/draw_work.rs) per command. Use `3` for statistics on draws only, retaining the timestamps on dispatches. Leave these modes off in screens and scores. Run sampled non-lighting statistics separately. The lighting shaders keep their usual sampling rates.

For a within-walk [four-way comparison](hybrid.md#isolating-final-gather), the bench build accepts `--set VINT_NATIVE_GATHER=4`. Use `--set VINT_LIGHTING_PROFILE=1` and a separate `2` walk. The [recorder](../../crates/vint-gpu/src/draw.rs) marks both original and specialised variants once per logical command. The marker shape records shader selection, batch selection and number of parts. The [reader](../../tools/lighting_profile.py) pairs only complete adjacent variant 0 and 1 records on the same route, leaving unmatched edges in `unpaired`. It reports `with_setup_ms` only for pairs with the complete immediately preceding clamp, tail, wait, tail and matching bind sequence. Report that sample count separately if smaller. The reader also reports `gather_spans` for consecutive lighting markers from list start through a trailing tail and a phase change. It requires exactly one matching pair, ordered and unclipped. This wider interval excludes other lighting lists and gaps between submissions.

For the standard eight-part path, including [Handwritten](hybrid.md#handwritten-final-gather), mode 2 reports `gather_parts`. Each logical dispatch requires complete ordered parts 0 through 7 of the same variant, including empty parts. Inspect `discarded_parts` for clipped or malformed sequences and `unpaired` for complete logical dispatches without a partner. Phase boundaries interrupt matching. The group totals measure executed work after clamping. They cannot reveal requests lost before execution.

With [native final gather](hybrid.md#lighting-and-final-gather), mode 2 also reports `gather_batches` when it sees complete batches. The [reader](../../tools/lighting_profile.py) pairs adjacent variant 0 and 1 batches in graphics queue order. It divides each invocation count by 32 threads per group. The range is the minimum and maximum total groups across complete pairs. Check unpaired counts and the shape at the actual render size. A complete 3840x2160 indoor pair should cover 259,200 groups. This measures the amount of work. The [offscreen test](workload.md) separately checks group identities and the base reset.

The [markers](../../crates/vint-gpu/src/cardzones/lighting.rs) split repeated calls even with identical bindings, including parts of split dispatches. The [reader](../../tools/lighting_profile.py) reports milliseconds per present for draws, dispatches, argument clamping, barriers and the remaining intervals. A bind interval includes setup before the next mark. A tail includes work until the following mark. Barrier durations include exposed dependencies. GPU timestamps can include overlap and query overhead. Acceleration structure builds in phase 78 stay separate.

Run `python -B tools/lighting_profile.py <profile> --names <hash-name.tsv> --output <report.json>` outside scoring windows. Names are optional. Add `--compare <control-profile>` for a matched shader selection comparison. The ordinary profile provides coarser pipeline stretches only. The reader rejects mixed modes, lost records and mismatched inputs. Partial calls at the timing boundaries contribute elapsed time only. Each complete command in mode 2 carries compute, pixel, vertex and mesh invocation counts and input primitives, keyed by submission, list start and mark in extension `Z L`. An indirect maximum is a limit. Hardware counts indicate shader work, including calls with zero invocations. They cannot tell how many rays each lane issued.

Add `--dxc <SDK-dxc.exe> --replacements <frozen-shader-replace-directory>` to inspect the [logged replacements](../../crates/vint-gpu/src/shader_replace.rs). Match each container to the runtime FNV-1 value before counting actual calls to `TraceRayInline` and `Proceed` in the disassembly. The reported sum covers the **whole commands** containing verified queries. It includes shader-side candidate handling, memory traffic and unrelated instructions. Other code remains unclassified. A per-wave intersection count, wave occupancy or share of elapsed time cannot establish ray accelerator saturation. [Radeon GPU Profiler](https://gpuopen.com/manuals/rgp_manual/events_windows/) can correlate box and triangle counts with wave occupancy and instruction stalls.

For counter captures with matching DXIL the reader also checks the declared wave size and thread-group dimensions. For whole wave32 groups the compute invocation count divided by 32 gives launched waves. Fewer than 64 such waves cannot supply one per compute unit on the [64-CU RX 9070 XT](https://www.amd.com/en/products/graphics/desktops/radeon/9000-series/amd-radeon-rx-9070XT.html). Larger launches can still encounter divergence, dependent memory reads and poor occupancy. Other commands may run concurrently. Counts are per host command, including separate split calls. The median excludes empty launches.

With a bench build, set `VINT_NATIVE_TEMPORAL=2` or `VINT_NATIVE_MASKS=2` alongside `VINT_LIGHTING_PROFILE=1` or `2` to alternate the [direct shaders](hybrid.md#temporal-gi-and-material-masks) over four frames. The sequence is control, native, native, control. The [reader](../../tools/lighting_profile.py) groups `lit/native-dispatch` and `lit/dispatch` as dispatches but keeps the two operations separate in `detail`. Compare `mean_mark_ms`, which counts complete intervals for that operation. Each route runs on about half the frames, so its time per present includes frames on the other route. Use hardware counts separately to check coverage. The `direct_comparison` section separates the matched grid for each program and reports native minus control time only if both have complete samples. It includes the luminance grid under `direct/` outside phase 1, timestamped without hardware counts. That entry stays out of lighting totals. A fallback appears as an ordinary dispatch. Cross-check the runtime totals before interpreting timings.

### 27 December 2026 indoor control

At 3840×2160 Native Pro, Smooth 60, frame generation off, the [shared selection](indoor.md) with RT recording batches, two recorder siblings, table records and root spans produced 313 measured presents with command boundaries. The graphics queue averaged 42.459 ms of marked intervals. Phase 78 was 0.816 ms. Lighting was 19.596 ms, comprising 13.791 ms of dispatches, 4.691 ms of draws, 0.495 ms of barrier calls and 0.619 ms in other intervals. These are diagnostic measurements with query overhead.

Fourteen programs with verified inline queries accounted for 1.004 ms in lighting, including 0.495 ms for screen probe tracing. The replacement check includes `b0f711280e298008`, absent from the historical 13-program list. The standard tiled material draw alone occupied 2.225 ms. Final gather variant `2dc364df5d3278b8` took 1.602 ms, checkerboard mask generation `5cf00dc39042edaf` took 1.402 ms and probe activation `39f0e9aeb156a61c` took 1.187 ms. Split indirect parts 4 through 7 together occupied 0.009 ms per present across lighting.

Two mode 2 attempts failed before measurement, one on the seated sample and one on the first turn. The second yielded 741 presents of **setup telemetry only**, excluded from comparisons. Among its complete wave32 dispatches, alpha gather `36f04a4ed0ad1d9b` had 584 nonempty calls with a median of four waves and maximum of 37. Probe tracing `f22a76fcb967ee59` had 740 nonempty calls with a median of 16,083 waves. The contrast identifies a shortage of parallel work in some individual calls. It does not quantify accelerator utilization.

## Screen probe preparation

The largest individual label was `39f0e9aeb156a61c`, preparing screen probes at 0.625 ms per present. It executed 1,620 compute waves per frame in the stationary sample. Both intersection counts were zero. The median memory unit busy counter approached 94%. A high busy counter alone does not distinguish useful traffic from register spills. The installed compiler reported 256 vector registers and 3,264 scratch bytes for this translation.

The [shader](../../crates/vint-gpu/src/pipeline.rs#L150) holds its translated metadata as well as DXIL. Test a specialized translation after ordinary cache lookup and explicit replacements, guard the input and output, and keep all host binding metadata. A change in DXIL must affect the corresponding PSO identity. Replacing a file in the override directory can broaden the descriptor set. Use the same executable and same overrides in both arms. Preserve native sampling, wave semantics, memory ordering and the complete warm history.

Other disjoint lighting groups include indirect diffuse work outside the activation shader (1.223 ms), tiled PBR draws (0.941 ms), probe caching and shading (0.764 ms), material resolve (0.633 ms), and the shadow mask and filtering (0.504 ms). These totals describe coverage. Measure actual recoverable time per optimization. Avoid enabling a global [control-flow change](../../crates/vint-shader/src/emit/shader.rs#L1264) that caused long stalls in earlier tests.

## 4K lighting trial

Release bench `61be61258a9c18bca0a8b5aa73076cee266034fe585a017d4894123e3e60555f`, with the same settings as the December 27 control. In the eight-program selection change `39f0e9aeb156a61c` from 295698432 to 2443182080 for [sharing probe coordinates](shader-translation.md#sharing-screen-probe-coordinates). OR 0x40a00000 into the masks of the following programs, starting from zero for new entries. These use [wide scalar loads and shared bias](shader-translation.md#shared-address-bounds-for-scalar-reads).

```text
48e74d16cbfa45e3 21e71a8255a23fba e3bcc5316b65b7b0 2dc364df5d3278b8
5cf00dc39042edaf 34fb51b8a0312e82 8cb27ccf2d50c606 f0c91b4d2578f5bf
117143a278e9a631 940c2635dc1312f4 0a5ecfee6b79e13b
```

The twelve changed programs validated with matching binding digests. Probe DXIL shrank from 130,400 to 115,972 bytes with the same root signature. The offline gfx1201 compiler reported 256 VGPRs in both cases and a scratch allocation of 1,936 versus 448 bytes. For the 13 historical ray programs compiled with captured roots, it reported 41–107 VGPRs, zero scratch bytes and hardware BVH intersection instructions in every program. Offline allocation cannot establish runtime occupancy.

The trial deferred one pipeline twice at the normal precompile timeout. With an [extended offline wait](walking.md) the driver took 79.8 seconds for that compute pipeline. The frozen release then precompiled all 93,566 jobs in five seconds. One trial profile went off course in setup and was excluded. Both completed timing walks verified the original saves and seed remained unchanged, with matching settings and history. The earlier profile manifest predates recording the seed digest. Each present had one native 4K upscaler evaluation, with zero missed commands or temporal resets. Reference images showed the room lighting intact at different camera angles. They do not establish pixel equivalence.

| GPU ms per present | Control (313) | Trial (323) |
|---|---:|---:|
| Marked graphics | 42.459 | 40.988 |
| Lighting | 19.596 | 18.237 |
| Probe activation, 8,160 groups | 1.187 | 0.345 |
| Final gather, two variants | 2.008 | 1.836 |
| Standard tiled material | 2.225 | 2.243 |
| Commands with verified inline queries | 1.004 | 0.961 |
| Separate phase 78 | 0.816 | 0.887 |

Probe activation p95 per call fell from 1.291 to 0.471 ms. This is the strongest individual result. Some programs appeared in only one walk, including distant LOD shadows at 0.026 ms in the control. Keep the aggregate difference separate from the effect of any single compiler pass.

Unprofiled first-circuit screens measured 22.839 versus 23.595 FPS (+3.31%), 1% lows of 19.65 versus 18.43 FPS, p95 of 48.352 versus 46.540 ms and 8,419 versus 8,409 draws (−0.12%). Neither was near the cap. These are indicative.

Settled [reversed pairs](walking.md) used the same release, settings, history and route with only `VINT_SHADER_TUNE` changed. Two trial setup attempts were excluded, one off course and one unable to align from the sofa. The accepted runs in order were 23.175, 23.839, 23.822 and 23.027 FPS. All eight matched sections were faster in the trial.

| Settled metric | Control | Trial |
|---|---:|---:|
| FPS | 23.101 | 23.831 |
| Mean frame time (ms) | 43.288 | 41.963 |
| 1% low (FPS) | 19.246 | 20.029 |
| p95 (ms) | 48.534 | 46.796 |
| p99 (ms) | 51.591 | 48.839 |
| Draws per frame | 8,295 | 8,245 |
| VRAM used (MB) | 11,882 | 11,947 |

The combined selection gained 3.16% FPS with 0.60% fewer draws and 65 MB more VRAM. Keep it available for the next combined performance test. The camera, draw and shader populations varied. Isolate the probe flag against the same eight-program selection before attributing a gameplay gain to that one pass. Leave global defaults unchanged.

## Tiled material shading

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. Supply `--names` to [lighting_profile.py](../../tools/lighting_profile.py) to group the named `TL_PS_` draws. Unidentified programs remain outside the group. In modes 2 and 3 the reader reports hardware pixel shader invocations and time per million invocations. Both inputs to that ratio come from complete draws with pixel work. It includes waits inside those draws. The reader accounts for draws with zero pixel invocations separately, even when they ran vertex work. A clipped draw contributes only to elapsed time. Inspect the individual rows for the distribution by program and workload. Compare command times within the same mode.

To inspect the translated code during bench precompile, pass `--set VINT_ANALYSE_PIXEL=<comma-separated-ids>` using up to 32 distinct lowercase 16-digit pixel program hashes. The [collector](../../crates/vint-gpu/src/pipeline/analysis.rs) saves private vertex and pixel DXIL, serialized root signature and state information for conventional vertex/pixel pipelines without a rectangle geometry shader. Check the input layout, topology and target formats before using an offline graphics compiler. Static instruction counts do not measure executed instructions, cache stalls or time.

The per-program [PIXEL_RECORDS](../../crates/vint-shader/src/emit/tuning.rs) bit 16384 enables [grouped scalar reads](../../crates/vint-shader/src/emit/lower.rs) for dynamically indexed pixel shader records. The [alignment proof](../../crates/vint-shader/src/emit/bitcode/opt.rs) ensures a two- or four-word group cannot wrap midway. Each group applies the original bias and carry policy. A component crossing the raw address cap repeats the previous word. Unknown alignment keeps independent reads. This changes the translator source fingerprint. Warm the cache before measuring either arm.

## Tracing before the scene exists

When a program traces rays and no structure is known for the address it names, [VINT binds a stand-in](../../crates/vint-gpu/src/rt.rs). On an RX 9070 XT with driver 32.0.32031, the first ray query against a top level of no instances hung the GPU, and so did one whose only instance had a mask of 0. The stand-in therefore holds one live triangle 1,000,000 km off on each axis. A run that starts straight in the world, without the menus, can meet it. On 29 December 2026 the same start hung three times out of three with the mask of 0 and completed twice out of twice with the live triangle, all with crash data (`VINT_D3D12_DRED=1`) on.

## Reading a hit only when there is one

A second hang stopped starts 2 to 3 seconds after the game made its last upscaler context, when it applies its graphics settings and frees the old shadow textures. Thirteen [replacement shaders](../../shaders/replace/README.md) and the [translator](../../crates/vint-shader/src/emit/rayquery.rs) read the committed hit's getters (instance, geometry, primitive, barycentrics, front face) before testing `CommittedStatus`, and dropped the values on a miss. D3D12 leaves those getters undefined on a miss. On an RX 9070 XT with driver 32.0.32031 the driver implements some of them as a load through the hit's address, which a miss never sets. A Radeon GPU Detective capture on 29 December 2026 showed the split dispatches of `3592426e3e9142d8` waiting on such loads, with the page fault inside a shadow texture freed moments before. A select after the read does not help, because the load has already run. The reads now sit in a branch on the hit. The status and `CommittedRayT` are defined on a miss and stay outside.

At 4K FSR Balanced the 2026.12.29.3 release hung in six starts out of six. With nine of the shaders guarded and nothing else changed, four starts out of four completed. Keeping every shadow texture alive also completed five out of five without the guard, which fits a stale address that is harmless until its memory is freed.

[A source check](../../tools/test_ray_hits.py) covers every HLSL file and a unit test covers the translator. The [optional ray variants](../../crates/vint-gpu/ray_build.rs) pin the source and compiled digests, so an edit to one of their shaders needs new pins or the variants drop out of the build.

## Recording structure builds

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. The [indoor experiment](indoor.md) uses `VINT_RT_RECORD_BATCH=1` to reduce host work. The [record reader](../../crates/vint-gpu/src/rt.rs#L2442) reads the contiguous bytes of a [geometry](../../crates/vint-gpu/src/rt.rs#L3207), [header](../../crates/vint-gpu/src/rt.rs#L3158) or post-build item once (56, 24 or 12 bytes respectively). An inaccessible span retries individual fields in the original order so an early refusal remains possible. Each call rereads the current fields.

The [instance pass](../../crates/vint-gpu/src/rt.rs#L4194) still resolves a live snapshot before every top-level build. The first use reads the two arrays from list scratch. A repeated use of that snapshot can [publish one immutable upload](../../crates/vint-gpu/src/rt.rs#L1247) for its addresses and offsets. Each consuming list retains the resource. Allocation failure stays on scratch and a changed snapshot cannot reuse the previous upload. The shutdown summary counts successful uploads and subsequent reuses separately. The build flags, barriers, instance data, geometry, lifetime of the bottom levels and submission order stay unchanged.
