# Native Rendering Passes Implementation Plan

> **For agentic workers** — Use superpowers:executing-plans or superpowers:subagent-driven-development to implement the plan task by task. Check off each step as it is verified.

**Goal** — Replace a complete filter and then selected lighting, material and post-processing passes while keeping the game playable after each step.

**Architecture** — Route individual, verified commands on the current list. Start with existing bindings, then let a pass own its shaders, pipeline state, resource views and scheduling within a proven boundary. The [runtime plan](2026-12-27-native-runtime.md) removes repeat work independently.

**Tech stack** — Rust, D3D12, HLSL, DXC, Python and the existing diagnostics and bench builds.

**Spec** — [A native rendering path for VINT](../specs/2026-12-27-native-renderer.md), reviewed at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes.

## Global constraints

- Windows x64, existing Rust workspace and D3D12. Keep the existing path as default. All new switches and files below are proposals.
- Sustain 60 rendered FPS (16.67 ms) at 3840×2160 with FSR 4.1 Native AA and frame generation off. Hold the existing cache policy constant. [Adaptive caching](2026-12-27-native-runtime.md#c1--adaptive-caching) is a separate secondary experiment.
- Apply the [shared correctness and privacy rules](../specs/2026-12-27-native-renderer.md#global-constraints). Use synthetic fixtures in source. Keep derived materials and saves private outside the checkout.
- Paths starting with `gpu/` mean `crates/vint-gpu/src/`. Extend existing modules unless marked new. Test in the owning module unless a separate test file is named. Run commands from the repository root.
- For each task, run its named test before implementation and confirm it fails for the missing behaviour. Rerun after the change and verify the expected test actually ran. Review and commit each proven change separately, excluding unrelated edits.

## Review focus

- A matching shader in a mirror or another eye must not select the main-view pass (R1).
- A filter edge, packed alpha or non-finite value must not leak into adjacent pixels (R2).
- A failed allocation or unready PSO must leave exactly one ordinary dispatch (R3).
- A new reader between filters must see the original intermediate, even after a mid-frame change (R3b).
- A cut, resize or history reset must not mix views or temporal generations (R4, R5).

---

## First playable increment

- [x] Identify both alpha-transmission blur directions and observe their five dispatch sizes at 4K. Keep them on the ordinary renderer while intermediate ownership remains unresolved.
- [x] Select the simpler alpha-transmission depth reduction as the first single-shader pilot. Replay the original twice and compare the embedded candidate on synthetic 4K and odd-sized textures.
- [x] Gate the compatible PSO behind Native depth tiles in Experiments. Confirm direct use in a 4K diagnostic walk. See [the implementation and checks](../../engineering/hybrid.md).

The remaining R1–R3 work below covers the broader contract for moving resources and combining commands. The depth reduction keeps the original bindings and all intermediate writes.

## R1 · Find a closed pass and build its reference

**Files** — [passrec.rs](../../../crates/vint-gpu/src/passrec.rs), [draw.rs](../../../crates/vint-gpu/src/draw.rs#L5588), `gpu/lib.rs`, `gpu/native_pass.rs`, `gpu/native_pass/replay.rs` and new `gpu/native_pass/tests.rs`.

- [ ] Write `native_pass::tests::rejects_ambiguous_view`. From one valid synthetic record, independently change view, digest suffix, allocation generation, subresource, format, active rect, access or queue dependency. Each change must refuse selection. A missing field also refuses. Run the CPU test command below.
- [ ] Add `match_dispatch(expected: &Contract, live: &DispatchFacts) -> Result<(), Reject>`. The immutable contract describes the stage, layout, view role, allowed extents, input and output slots and side effects. Facts include current resource identities and producer tokens. Compare relationships within the frame. Never persist GPU addresses or require the same generation across launches.
- [ ] Use the [pass recorder procedure](../../engineering/picture-design.md#prove-the-bindings-before-writing-an-override) to identify both alpha-transmission blur directions and the first subsequent reader. Capture full inputs, output before and after, authored constants, actual descriptors, thread groups, barriers and relevant copies for consecutive frames. Supplement the recorder for dynamically selected slots and buffers. Resolve names to full identities privately.
- [ ] Prove both kernels occur at 4K Native AA and share an intermediate by actual read/write evidence. Record frequency and whole-chain GPU time. Capture a second view, an edge case and an effect-disabled negative. If this pair is indirect, open-ended or absent, choose the highest-cost direct, single-output filter with complete evidence. Do not infer a pair from adjacency.
- [ ] Add an ignored hardware test `native_pass::replay::reference_twice`. Load a versioned private fixture from `VINT_NATIVE_REPLAY_DIR` using the output guard. Recreate identical inputs and initial outputs for each run. Execute the current PSO twice offscreen, read back after fence completion, strip row padding and compare all touched subresources against the recorded result. Missing data must fail explicitly. Keep a synthetic odd-size fixture executable without title files.
- [ ] Run both test commands. Require positive matches for the intended view, zero replacements in diagnostics and a reproducible reference. Store aggregate evidence and the rejection reasons. Commit the recorder and reference test.

## R2 · Replace one shader on the existing interface

**Files** — [shader_replace.rs](../../../crates/vint-gpu/src/shader_replace.rs), [shader audit](../../../crates/vint-gpu/src/pipeline/created/audit.rs), `gpu/native_pass/replay.rs`, new `gpu/native_pass/blur.hlsl`. Use the existing [replacement build convention](../../../shaders/replace/README.md) in an isolated private folder.

- [ ] Add `native_pass::replay::blur_matches_reference`. Test constant colour, impulses at centre and corners, alternating alpha, odd extents, padding sentinels and a captured frame. Check all channels and unchanged regions. Require the candidate digest to differ from the control so accidental fallback fails.
- [ ] Derive weights, indexing, formats, precision, coordinate transforms, masks and boundary rules from R1. Implement one direction in original HLSL, entry `main`, profile `cs_6_6`. Preserve thread layout, declared reads and every write. Compile using DXC and validate the signed output. Stage the candidate under its observed ID only in the private trial, preserving the other replacements.
- [ ] Compare binding digests with [the compute audit](../../engineering/shader-translation.md). Verify the runtime selected the intended binary, then compare replay output and isolated dispatch time. A valid DXIL file alone is insufficient. If hand-written math loses, carry the best verified implementation into R3 when the layout experiment still has a measured target.
- [ ] Run the replay and integration checks. Commit the reusable test and only a validated kernel. Record whether the opportunity is shader code, binding cost or intermediate traffic.

## R3 · Own one complete dispatch

**Files** — `gpu/native_pass.rs`, new `gpu/native_pass/blur.rs`, `gpu/native_pass/blur.hlsl`, `gpu/draw.rs`, `gpu/workload.rs`, `gpu/pipeline/make.rs`. Follow [the existing device setup example](../../../crates/vint-gpu/src/ray_regeneration/gpu.rs).

- [ ] Add `native_pass::tests::commit_once`. Inject disabled mode, missing PSO, failed descriptor reservation, overlapping input and output, stale mapping, indirect command, zero groups, split dispatch and a successful command. Assert ordinary/native counts of (1,0) or (0,1) with one logical command and no speculative output writes.
- [ ] Introduce `VINT_NATIVE_BLUR=0|1` with absent, invalid and 0 selecting the ordinary path. Prepare an independent root signature, PSO and compact SRV/UAV table for the first direction during warmup. Build a different variant key only for different code or bindings. Retain the original pipeline and make cold or unsupported candidates fall back without waiting.
- [ ] Implement `blur::prepare(list: &HostList, facts: &DispatchFacts) -> Result<PreparedBlur, Reject>` and consuming `PreparedBlur::record(self, list: &HostList)`. Reserve every resource before recording. Initially accept only direct group-count dispatches on a verified queue. Reject thread-count conversions, split groups, unknown aliasing, unsupported settings and overlapping effect overrides.
- [ ] In [State::dispatch](../../../crates/vint-gpu/src/draw.rs#L5588) keep the existing readiness, bind, visibility and capture hooks. Branch only at physical dispatch. Record barriers, bindings and work, restore outgoing layouts and call `after_foreign` on success. Retain resources on the list through retirement. Preserve probes, reflection handling, dropped-work accounting and the single logical counter.
- [ ] Add `native_pass::replay::foreign_then_original` with an ordinary draw and dispatch immediately following the native operation. Check the next outputs, descriptor heap, constants and resource states. Run the debug layer separately and demand zero new validation errors. Check default-off output and unchanged counts.
- [ ] Run validation below for both modes. Commit the first playable pass with a per-reason fallback summary. No active hits means an untested trial.

## R3b · Own the whole two-direction filter

**Files** — `gpu/native_pass/blur.rs`, `gpu/native_pass/blur.hlsl`, `gpu/native_pass/tests.rs`, `gpu/native_pass/replay.rs`, `gpu/barriers.rs`, `gpu/list.rs`.

- [ ] Add `native_pass::tests::intermediate_escape`. Insert an intervening copy, unrelated reader, alias barrier, list close, reset, query or queue handoff. Require the first output to remain readable and the next command to run exactly once. Reject partial or reordered sequences for any combined path.
- [ ] Implement the second direction with its own exact contract. At each site read and write the game-visible resources, independent of which path ran first. Validate all four ordinary/native combinations offscreen, including a mid-pair refusal. Compare the intermediate and final result plus the first downstream reader.
- [ ] Investigate private scratch or a tiled combined kernel only when **all** commands are already available at a bounded recording site and the intermediate has no external observer. Check filter halo, cross-group dependencies, UAV ordering, timestamps, clears and first/last layouts. Preserve both dispatches if the existing streaming interface cannot supply that proof. Never delay an unbounded command stream to discover a match.
- [ ] Run `native_pass::replay::blur_chain` for mixed routes, odd sizes and multiple frames. Compare total chain time including transitions and binding work, bytes moved and peak live memory. Keep the independent path if fusion fails. Commit the tested chain and close the pilot with a measured decision.

## R4 · Take ownership of lighting in stages

**Files** — `gpu/native_pass.rs`, new `gpu/native_pass/lighting.rs`, `gpu/native_pass/probes.hlsl` and `gpu/native_pass/gather/*.hlsl`, `gpu/native_pass/replay.rs`, [rt.rs](../../../crates/vint-gpu/src/rt.rs), [lighting_profile.py](../../../tools/lighting_profile.py).

- [x] Add an [intermediate same-interface path](../../engineering/hybrid.md#lighting-and-final-gather) for one direct activation and both observed gathers. Preserve their algorithms and root bindings. Check both probe layouts and run the synthetic GPU gather consumer across split boundaries. The launcher uses `VINT_NATIVE_LIGHTING` and `VINT_NATIVE_GATHER` independently. Full pass ownership below remains open.
- [x] [Separate shader and command batching](../../engineering/hybrid.md#isolating-final-gather) with fixed launcher routes, a reversible timing sequence and separate invocation checks for both variants. Verify the 4K group total for each route.
- [x] Adapt the [two handwritten gathers](../../engineering/hybrid.md#handwritten-final-gather) to VINT's original bindings. Check synthetic masks, split group offsets and all six textures against private controls. Keep temporal and mixed-material comparisons open.
- [x] Gate [AMD expression placement](../../engineering/hybrid.md#amd-expression-placement) on the direct activation companion. Verify both SDK layouts and compare the full sparse output with ordinary table reads and with promoted entries.
- [x] Replay the [independent activation subset](../../engineering/hybrid.md#independent-probe-activation-replay) offscreen. Check inactive clears, packed counts and the atomic histogram against the original with controlled inputs. Leave live activation on its existing path.
- [x] Adapt [temporal GI and material-mask generation](../../engineering/hybrid.md#temporal-gi-and-material-masks) to the original compute tables and command order. Check eleven temporal textures, chained feedback and seven material outputs against the three captured translations. Keep scene-level history validation separate.
- [x] Add separate launcher experiments and direct-dispatch GPU timing labels. Keep independent lighting ownership and cross-dispatch scheduling open.

- [ ] Map probe activation (logged ID `39f0e9aeb156a61c`), both final-gather variants and their actual consumers using R1. Determine whether the stages even form a closed chain. Record active tiles, indirect arguments, visibility, depth and normal inputs, exposure, motion, history, acceleration structure dependencies and UAV side effects. Only include resources proven to participate.
- [ ] Add `native_pass::replay::probe_worklist` for empty, sparse and full activation. Compare counters, masks, queue capacity, argument buffers, ordering where consumed, and later lighting. Implement the activation operation behind the existing `VINT_NATIVE_LIGHTING=1` using R3. Keep accelerations and existing hardware ray queries intact. Compare with the tuned control, then commit the independent result.
- [ ] Add `native_pass::replay::gather_history` for each variant. Include camera cuts, disocclusion, changing exposure, resolution changes and moving lights. Test the 65,535-group boundary and actual [split dispatch workload](../../../crates/vint-gpu/src/workload.rs). Keep indirect and split work on the existing path until group bases, counts, resets and output coverage pass. Do not suppress a producer because a downstream variant was recognised.
- [ ] Implement a separate `VINT_NATIVE_GATHER=1` route for a proven variant. Rebuild bindings from current inputs and preserve all history outputs, masks and disocclusion decisions. Test against both probe paths. Compare consecutive rendered frames before and after temporal upscaling. Commit one proven variant at a time.
- [ ] Compare each stage alone and then the combined path. Share intermediates or move scheduling only under R3b conditions. Require a lower **whole lighting** interval and settled improvement before proposing a performance default. If a stage is already faster translated, keep it in the chain.

## R5 · Extend to materials and post-processing

**Files** — `gpu/draw.rs`, `gpu/native_pass/replay.rs`, new `gpu/native_pass/material.rs` and `gpu/native_pass/post.rs`, [mesh_link.rs](../../../crates/vint-gpu/src/pipeline/mesh_link.rs), [fsr.rs](../../../crates/vint-gpu/src/fsr.rs).

- [x] Verify [bounded material inputs](../../engineering/hybrid.md#resolve-shader-views-and-light-records) in six draws with original MRTs and depth and stencil. Compare grouped reads and the direct constant ABI. Measure the [expanded preset](../../engineering/indoor.md#settled-comparison-of-the-expanded-selection) in both orders.
- [x] Implement [single-level water shading](../../engineering/hybrid.md#deferred-water-lighting) and prove all three live SRVs. Test narrowed mip ranges and profile the selection separately.
- [ ] For one measured TransformD and DeferredTextured pair, add `native_pass::replay::material_outputs` with opaque, alpha-tested, depth-only, occluded and stencil-writing cases. Include moving geometry. Compare every target, depth, motion, coverage, sample mask, stencil and UAV side effect. Zero pixel invocations can still produce depth.
- [ ] Replace one exact mesh/pixel pair with a shared output layout behind `VINT_NATIVE_MATERIAL=1`. Retain topology, interpolation, first-lane selection, culling and fixed-function state. Reject unproven variants. Compare producer and pixel invocation counts and the entire material pass. Commit only after a downstream lighting comparison.
- [ ] Separately add `native_pass::replay::post_handoff` for one profiled non-temporal filter with known input and output. Cover HDR and SDR, active rectangle, jitter, exposure, scene history, UI exclusion and resolution changes. Establish the original upscaler input and reset count.
- [ ] Implement that filter behind `VINT_NATIVE_POST=1` with an independent contract. Preserve the game's history and the existing FSR handoff. Reject interactions with picture overrides until tested together. Check exactly one expected upscaler evaluation per original frame where enabled. Commit and score separately.

## Validation and promotion

Run focused checks by name as they are added. The first command runs the non-ignored suite. Run ignored tests by exact name in fresh processes with the private fixture directory configured. A missing fixture or adapter is an explicit coverage gap.

```powershell
cargo test --locked -p vint-gpu --lib --features bench,diagnostics -- native_pass::
cargo test --locked -p vint-gpu --lib --features bench,diagnostics -- native_pass::replay::reference_twice --ignored --exact --test-threads=1 --nocapture
cargo build --locked --profile iterate -p vint --features bench
python -B tools/workload.py --gpu
```

For a CPU-only machine omit `--gpu` and record the missing GPU checks. Report [matched release workload](../../engineering/workload.md) phase times in milliseconds only. Record failed hardware and gameplay attempts. Keep diagnostics, replay and scoring separate.

For the first enabled dispatch use the [indoor runner's private inputs](../../engineering/walking.md) and a matched release bench executable. Set `$lab` to a fresh private comparison root and supply the absolute paths from the guide. Substitute the switch under test after R3. Precompile each arm with its own settings and confirm no cache thrashing between runs.

```powershell
$common = @('--exe', $exe, '--history', $history, '--cache', "$lab\walk-cache", '--preset', '4k-native-pro')
$walk = $common + @('--game', $gameExe, '--seed', $seed, '--saves', $saves)
$a = @('--set', 'VINT_NATIVE_BLUR=0')
$b = @('--set', 'VINT_NATIVE_BLUR=1')
python -B tools/house_run.py "$lab\warm-a" @common --mode precompile @a
python -B tools/house_run.py "$lab\warm-b" @common --mode precompile @b
python -B tools/house_run.py "$lab\screen-a" @walk --mode screen @a
python -B tools/house_run.py "$lab\screen-b" @walk --mode screen @b --compare "$lab\screen-a"
```

Review first-circuit FPS, 1% low, p95, draw change, misses, cap warnings and path hits. In a separate diagnostic run verify one FSR Native AA evaluation per original frame, 3840×2160 input and output, no dynamic downscaling and zero generated frames. If eligible, run a separate clean confirmation. Always use fresh folders for retries.

```powershell
python -B tools/house_run.py "$lab\a1" @walk --mode score @a
python -B tools/house_run.py "$lab\b1" @walk --mode score @b
python -B tools/house_run.py "$lab\b2" @walk --mode score @b
python -B tools/house_run.py "$lab\a2" @walk --mode score @a
python -B tools/house_match.py --abba "$lab\a1" "$lab\b1" "$lab\b2" "$lab\a2"
```

Report matched frame time, FPS, lows, p95/p99, draw and dispatch changes, coverage, fallback reasons, VRAM, failed attempts and remaining gap. For sustained 60 FPS, inspect each settled section and the share of original frame intervals over 16.67 ms and 33.33 ms. A capped average alone cannot establish consistent delivery or spare capacity. Check visuals separately with identical-input replay and settled references. Include streaming, scene changes, device restart and memory pressure before promotion. Exclude corrupted controls and explain any change in work.

Keep the compatibility control selectable. Disable the affected path on a mismatch and retain a private reproducer. Promote only after the spec's gates pass. Update affected engineering articles with the reviewed build, evidence and remaining uncertainty. Regenerate the index when required and run `python -B tools/kb.py --check`.
