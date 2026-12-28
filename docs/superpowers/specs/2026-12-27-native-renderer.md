# A native rendering path for VINT

**Proposed design · 27 December 2026**

Reviewed the working tree at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local edits. The switches, modules and tests proposed below do not exist yet.

**Primary goal** — Sustain 60 rendered FPS at 3840×2160 with FSR Native AA and frame generation off. The hybrid native renderer is the main development path. Each original frame has a 16.67 ms budget.

**Secondary goal** — Investigate whether adaptive texture caching improves frame pacing and streaming under 4K memory pressure. Evaluate it independently of native pass development.

Start with the [rendering implementation plan](../plans/2026-12-27-native-renderer.md). The [runtime and compiler plan](../plans/2026-12-27-native-runtime.md) can proceed independently once a representative capture is available.

## What changes for the player

Keep the original executable, simulation, assets, saves and presentation chain. Let VINT own selected rendering operations all the way from a known set of inputs to the result the game consumes. Keep existing graphics translation available throughout the frame. Initially the player sees the same settings, picture and defaults. A successful change reduces sustained frame time, first-use stalls or startup work with the same scene and effects.

Today [D3D12.X calls enter VINT](../../../crates/vint-gpu/src/lib.rs), [shader replacements](../../../shaders/replace/README.md) normally inherit the translated interface and the [host](../../../crates/vint-gpu/src/pipeline/host.rs) creates real D3D12 pipelines. The larger opportunity is to choose our own data layout, shader algorithm, intermediate resources and command sequence where the game's observable behaviour is known. The first version stays on the existing queue and device.

## Budget and order of work

| Evidence | Decision |
|---|---|
| [Settled 4K Native AA walks](../../engineering/rt-lighting.md#4k-lighting-trial) on the RX 9070 XT measured 43.288 ms in the control and 41.963 ms (23.831 FPS) in the tuned trial. | The trial needs about 25.30 ms less per frame to reach 16.67 ms. Use this as historical context and measure each change against a matched control. |
| A [separate 4K profile](../../engineering/indoor.md#what-reaches-the-pixel-stage) measured 19.004 ms in phase 1 and 22.794 ms active outside it. | Work outside phase 1 alone exceeds the full budget. Profile lighting, materials and other compute passes across phase boundaries. |
| The same 4K workload found two alpha-transmission blur kernels spanning 0.554 ms together. | Use the pair to prove a whole pass. Halving that interval would save at most 0.277 ms there. Confirm its cost and coverage on the current build. |
| [4K lighting trials](../../engineering/rt-lighting.md) measured 19.596 ms lighting in one control, with probe activation at 1.187 ms and final gather at 2.008 ms. The tuned trial already reduced probe activation to 0.345 ms. | Target a **lighting subsystem** after the pilot. Compare against the best applicable tuned path. A fast existing shader may be the right one to keep. |
| [Warm starts](../../engineering/pipeline-counts.md) distinguish known keys, jobs and resident objects. | Evaluate offline work by cold build time, warm launch time, first-use waits and disk usage. No sustained FPS credit for a smaller queue. |

These experiments measure different workloads. Keep their timings separate. Recalculate the gap from matched 4K settled walks after each accepted change. Lower resolutions can help diagnose scaling but cannot establish success at 4K.

## Milestones and dependencies

| Order | Deliverable | Evidence required to advance |
|---|---|---|
| R1 | Diagnostics identify a closed pass and replay identical inputs. | Positive producer and consumer evidence, including side effects. Replay the reference twice. Explain every difference. |
| R2 | One handwritten HLSL kernel using today's bindings. | Same output, accepted DXIL, actual use and comparison against the existing tuned shader. This isolates code generation. |
| R3 | VINT-owned PSO, root signature and descriptors for one dispatch, followed by the full two-direction filter. | Commands accounted for exactly once, downstream views and state intact. A rejected candidate executes normally. Private intermediates require proof they cannot escape. |
| R4 | Independently replace probe preparation, then final gather, then connect eligible lighting stages. | Validate lighting, temporal history, material variants and queue boundaries separately. Combine only when intermediate visibility permits. |
| R5 | Extend to material shading and post-processing where profiles justify it. | Preserve depth, stencil, coverage, motion, exposure, history and the handoff to FSR. Keep unsupported variants on the existing renderer. |
| H1–H3 | GPU ownership, prepared binding plans and specialised command recording. | Begin with R1 captures or synthetic workloads. Expand when measured traffic or recording delays affect consumers. These are independent of R4. |
| H4–H5 | Local precompilation and optional higher-level bitcode recovery. | Persist only validated, reusable decisions. Bitcode research has an independent stop decision and never blocks a pass. |
| [C1](../plans/2026-12-27-native-runtime.md#c1--adaptive-caching) | Secondary investigation of adaptive texture retention. | Keep the renderer fixed and measure reuse, memory pressure, streaming stalls and frame tails. No dependency on C1 for R1–R5. |

The first reviewable result is a private capture and a repeatable test. The first playable result is one opt-in dispatch. The first architectural milestone is two cooperating dispatches with VINT-owned bindings and a tested exit back to the game. A second independent pass must reuse the same selection and state-restoration rules before extracting a broader framework.

## How routing works

```text
Original title command
    → current list state, existing readiness and resource checks
    → exact match and preflight
        unknown, disabled or unready → existing recording path
        eligible                     → owned D3D12 recording
    → common accounting, lifetime tracking and next title command
```

1. Identify by title build, full stage and binding digests, shader variant, actual work dimensions, view, format, subresource, samples and access pattern. A debug name, phase number, address or short hash is insufficient. Revalidate current descriptors, generation, aliasing, settings and dependencies at use.
2. Prepare resources, pipeline, descriptor space and output transitions before issuing any replacement command. No synchronous compilation in the dispatch hook. Initially retain the ordinary bind and its visibility work. Remove individual costs only when H1–H3 prove equivalent behaviour.
3. Commit exactly once. An ineligible operation takes the original path before any replacement mutation. Once emitted, never issue the original again. Treat device loss as an execution failure. Restore tracked resource states and invalidate cached command-list bindings using [State::after_foreign](../../../crates/vint-gpu/src/draw.rs#L3803) when replacing bindings. For a PSO-only switch, restore the original PSO before the next command. Retain allocations until the last consuming fence.
4. Preserve each intermediate visible to the game. Recognising the first command cannot predict the next one. Start with one-for-one substitution. Fusion requires an already bounded sequence with all commands and dependencies available before any are suppressed. Otherwise keep separate dispatches.
5. Count logical title draws and dispatches once. Track physical GPU commands, fallback reasons, bytes moved and pipeline jobs separately. Preserve current OSD semantics. Keep diagnostic copies and extra timing off during scoring.

## Global constraints

- Use Rust, Windows x64 and D3D12 in the existing workspace. Keep the original path the default. Add only the switches required by the current milestone.
- Use the [indoor runner](../../engineering/walking.md) with `--preset 4k-native-pro` throughout, including precompile. Verify 3840×2160 input and output, FSR 4.1 Native AA at 1.00× and zero generated frames. Keep detail, ray tracing, camera route, history, cache policy, driver and binary identity matched.
- Preserve all observable writes, ordering, cache identity for equivalent translations and visual fidelity. Require exact integer, mask and untouched-region results. Start with bitwise comparison for deterministic floats. Document any proposed tolerance per format and operation against repeated reference output before accepting it. Fail on new non-finite values, temporal divergence or unexplained residuals.
- Keep title files, derived binaries, mappings, caches, captures, logs and independent save copies outside the checkout under the [output policy](../../../crates/vint-core/src/policy.rs). Commit only original implementation, synthetic tests and aggregate evidence.
- Use the [validation procedure](../plans/2026-12-27-native-renderer.md#validation-and-promotion) for all tracks. No new default without repeatable gains outside control variation, preserved pacing, stability and equivalent work. Remove disproved experiments. Leave useful unconfirmed work opt-in with a specific next test.
