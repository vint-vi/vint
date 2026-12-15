---
id: "rt-lighting"
title: "Lighting and hardware ray intersections on the RX 9070 XT"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["lighting","rdna4","gpuperfapi","dxr","ray-query","screen-probes","shader","rx-9070-xt"]
symbols: ["RayTriTests","RayBoxTests","TraceRayInline","Proceed","ScreenProbes_ActivateRays","39f0e9aeb156a61c"]
---

# Lighting and hardware ray intersections on the RX 9070 XT

The 15 December 2026 [pre-QA indoor capture](quality.md) shows **hardware intersections are active**. Neither the render timestamps nor the exposed discrete counters establish the fraction of the ray accelerators' peak throughput in use.

## Evidence and timing boundaries

1. A release bench run used the RX 9070 XT with DXR tier 1.1. Trace [structure builds](../../crates/vint-gpu/src/rt.rs#L3443), [known ray programs](../../crates/vint-gpu/src/bvh.rs#L288) and [replacement selection](../../crates/vint-gpu/src/pipeline.rs#L187) separately. VINT can translate non-ray work in an otherwise ray-traced pass.
2. In a separate 493-present walk the marked graphics intervals averaged 20.934 ms per present. Phase 1 lighting accounted for 6.806 ms. Phase 78 structure builds accounted for another 0.802 ms. A group of 13 phase-1 program labels with inline ray queries spanned 0.368 ms. The water phase added 0.146 ms in query-containing labels. These are whole dispatch stretches. They include other instructions and waiting. The [queue overlaps](queues.md) and [marker boundaries](gpupasses.md) prevent treating them as additive critical-path savings.
3. SDK disassembly of the selected replacements identified `TraceRayInline` and `Proceed` in all 64 programs with structure views, out of 86 overrides. Historical gfx1201 compiler output matched three active DXIL files by digest. Their ISA includes `image_bvh8_intersect_ray`. The [RDNA 4 ISA](https://gpuopen.com/download/rdna4-instruction-set-architecture.pdf#page=140) describes hardware intersection and shader-controlled traversal. A shader loop does not by itself imply software intersection.
4. A separate stationary, warm, isolated run used GPUPerfAPI 4.4.3.1 and the same settings. Program and phase sweeps ran separately. No captured list was replayed, the camera did not move and clock mode was left unchanged. Each sweep used one hardware pass and excluded its boundary frames. Compare against the [AMD counter definitions](https://gpuopen.com/manuals/gpu_performance_api_manual/counters/). One ray can trigger many intersection tests.

| Phase | Mean triangle tests per frame | Mean box tests per frame |
|---|---:|---:|
| Lighting | 1,067,031 | 12,218,623 |
| Scene and water | 16,287 | 149,042 |

Each coarse measurement covered eight full frames. The program sweeps covered three full frames per counter group. The two columns were collected over different frames. Of the 106 discrete counters exposed on this installation, four covered ray test counts or rates per wave. None provided a direct ray-accelerator utilization percentage. Render scale, temporal filtering and ray counts remained unchanged.

## Where to look next

The largest individual label was `39f0e9aeb156a61c`, preparing screen probes at 0.625 ms per present. It executed 1,620 compute waves per frame in the stationary sample. Both intersection counts were zero. The median memory unit busy counter approached 94%. A high busy counter alone does not distinguish useful traffic from register spills. The installed compiler reported 256 vector registers and 3,264 scratch bytes for this translation.

The [shader](../../crates/vint-gpu/src/pipeline.rs#L148) holds its translated metadata as well as DXIL. Test a specialized translation after ordinary cache lookup and explicit replacements, guard the input and output, and keep all host binding metadata. A change in DXIL must affect the corresponding PSO identity. Replacing a file in the override directory can broaden the descriptor set. Use the same executable and same overrides in both arms. Preserve native sampling, wave semantics, memory ordering and the complete warm history.

Other disjoint lighting groups include indirect diffuse work outside the activation shader (1.223 ms), tiled PBR draws (0.941 ms), probe caching and shading (0.764 ms), material resolve (0.633 ms), and the shadow mask and filtering (0.504 ms). These totals describe coverage. Measure actual recoverable time per optimization. Avoid enabling a global [control-flow change](../../crates/vint-shader/src/emit/shader.rs#L1230) that caused long stalls in earlier tests.
