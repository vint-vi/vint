# Native Runtime and Shader Recovery Implementation Plan

> **For agentic workers** — Use superpowers:executing-plans or superpowers:subagent-driven-development to implement the plan task by task. Check off each step as it is verified.

**Goal** — Remove repeated memory, binding and recording work, move stable decisions into local precompilation and test whether retained bitcode improves generated code.

**Architecture** — Build on the existing ownership, binding and cache machinery. Each optimisation must work with ordinary rendering as well as [owned passes](2026-12-27-native-renderer.md). H5 is an independent offline investigation.

**Tech stack** — Rust, D3D12, existing shader container parser, Windows SDK validator and Python bench tools.

**Spec** — [A native rendering path for VINT](../specs/2026-12-27-native-renderer.md), reviewed at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes.

## Global constraints

- Windows x64, existing Rust workspace and D3D12. Keep the existing path as default. All new switches and files below are proposals.
- Target sustained 60 rendered FPS (16.67 ms) at 3840×2160 with FSR 4.1 Native AA and frame generation off. Use `--preset 4k-native-pro` from precompile through settled walks. Keep the cache policy fixed for H1–H5.
- Apply the [shared correctness and privacy rules](../specs/2026-12-27-native-renderer.md#global-constraints). Use synthetic fixtures in source. Keep derived materials and saves private outside the checkout.
- Paths starting with `gpu/` mean `crates/vint-gpu/src/`. Extend existing modules unless marked new. Test in the owning module unless a separate test file is named. Run commands from the repository root.
- For each task, run its named test before implementation and confirm it fails for the missing behaviour. Rerun after the change and verify the expected test actually ran. Review and commit each proven change separately, excluding unrelated edits.

## Review focus

- A CPU write through an alias must invalidate GPU reuse even at an unchanged address (H1).
- A filled descriptor at the same slot can refer to a new allocation (H2).
- A reset, query or foreign pass in a repeated sequence must break reuse without losing an operation (H3).
- Corrupt, interrupted or incompatible cache writes must preserve the ordinary launch path and its counts (H4).
- A bitcode header can survive even when the shader uses unsupported operations or metadata (H5).

---

## How to run the steps

Use `cargo test --locked -p vint-gpu --lib --features bench -- native_` for the named CPU tests. Use the [rendering plan's validation sequence](2026-12-27-native-renderer.md#validation-and-promotion) for every integrated runtime change with the relevant option under test. Record the actual switch values and whether each path ran. A faster isolated phase needs evidence that the frame was waiting for it.

For matched workload comparisons in an existing private directory, save the control before rebuilding. Use fresh output names for each comparison.

```powershell
python -B tools/workload.py --gpu --release --json | Set-Content -Encoding utf8 "$lab\control.json"
# After rebuilding the candidate
python -B tools/workload.py --gpu --release --compare "$lab\control.json" --json | Set-Content -Encoding utf8 "$lab\trial.json"
```

## H1 · Retain GPU-owned data through its last reader

**Files** — [bufobj.rs](../../../crates/vint-gpu/src/bufobj.rs), [shadow.rs](../../../crates/vint-gpu/src/shadow.rs), `gpu/host.rs`, `gpu/copyback.rs`, `gpu/workload.rs`, new `gpu/bufobj/native_owner.rs`.

- [x] Gate [mirror refresh reuse](../../engineering/memory.md#native-ownership-experiment) with `VINT_NATIVE_OWNER=1`. Require complete coverage and an unchanged write-watch generation on an eligible allocation. Preserve the normal waits, transfers and lifetime.
- [x] Reuse the per-copy upload generation to derive console-page bounds during the fresh kernel sample when prior alias writes are excluded. Preserve the original transfer and fence.
- [x] Check partial writes, pending work, copyback and same-address recreation with `native_owner_transitions` and `native_owner_roundtrip`. Keep pressure and overlapping queue tests open.
- [ ] Select a persistent buffer with repeated uploads or coherence scans and a measured delay to its first consumer. Trace the last writer, CPU visibility, byte ranges, alias set and fence edges using [the memory guide](../../engineering/memory.md). Evaluate private scratch from R3b separately. Reject a class that lacks reliable CPU-write observation.
- [ ] Write `native_owner_transitions` with a GPU write, ordered same-queue and cross-queue reads, partial CPU overwrite, overlapping alias, readback, object retirement, address reuse and pressure eviction. Assert bytes and ordering against the existing path after each event. A CPU read must see every earlier completed GPU write. A partial overwrite must preserve the other bytes.
- [ ] Implement `reuse_range(object: &Object, range: Range<u64>, next: &Consumer) -> Option<Reuse>` over existing ownership records. Require full coverage, one generation, a known writer and an ordered consumer. Pin the allocation and carry required waits. Missing evidence returns to the ordinary coherence path. Do not infer cleanliness from a CPU pointer, elapsed time or an old checksum.
- [ ] Gate reuse for that class with `VINT_NATIVE_OWNER=1`. Invalidate on tracked CPU writes, alias changes, trim, device loss and destruction. Reconcile any GPU-only data before exposing it to ordinary consumers. Retire retained backing only after all relevant queues signal. Reuse existing memory budgets and pressure recovery.
- [ ] Add an offscreen `native_owner_roundtrip` rotating writes across queues and generations. Run it with `cargo test --locked -p vint-gpu --lib --features bench -- native_owner_roundtrip --ignored --test-threads=1`. Require identical bytes, zero stale reads and bounded memory after pressure and reload. Compare uploaded bytes, first-consumer delay, VRAM and frame tails. Commit only a proven class.
- [ ] Extend one class at a time. Test immutable geometry and retained mip chains against streaming, GPU-generated buffers against real readback, render targets against alias transitions and ray structures against instance updates. Keep changing constants on the dynamic path. Use [the streaming route](../../engineering/flight.md) in addition to indoor scoring for residency changes.

## H2 · Prepare bindings once per pipeline

- [x] Share [eligible constant fills](../../engineering/hybrid.md#constant-buffer-cache) only within the same recording and read phase. Test stale keys, slot collisions, post-close edits and GPU writes. Preserve normal retirement and dynamic reads.
- [x] Implement the [first compute layout](../../engineering/hybrid.md#what-a-binding-hit-means) for table offsets, constants, memory and group bases. Check current placements at each bind and compare eligible blocks in the diagnostic walk. Leave conversions and other resource-dependent words on the existing path.

**Files** — [pipeline/host.rs](../../../crates/vint-gpu/src/pipeline/host.rs#L401), [tablefill.rs](../../../crates/vint-gpu/src/tablefill.rs), [root_spans.rs](../../../crates/vint-gpu/src/draw/root_spans.rs), `gpu/draw.rs`, new `gpu/draw/native_bind.rs`.

- [ ] Measure the existing [table records and root spans](../../engineering/descriptors.md#recording-repeated-table-fills-and-root-constants) together on a repeated, high-cost compute layout. Use that tuned path as the control. Identify remaining repeated layout walks or conversions before adding another representation.
- [ ] Write `native_bind_matches_general`. Assert equal root words, view classes, access flags, resource preparation and recorded bindings for changed constants, descriptor refill at the same address, a new generation, short input, a dynamic index and an unsupported view. Unknown shapes must decline before partial placement.
- [ ] Extend the existing `Plan` with optional immutable operations for constant spans, expected slot classes and conversions. Implement `prepare_bind(plan: &Plan, live: &LiveBindings) -> Option<PreparedBind>` in the new module. Read current constants, selected indices and generations at bind time. Reuse the existing staging, resource tracking and barrier logic.
- [ ] Enable one verified layout via `VINT_NATIVE_BIND=1`. Run differential tests on synthetic layouts and on a captured compute sequence. Compare emitted bindings, downstream output and late recording workers, then extend to graphics and mesh only where measured. Commit the reusable path or remove it if preparation merely moved cost.

## H3 · Specialise frequent command sequences

**Files** — [list.rs](../../../crates/vint-gpu/src/list.rs), [draw.rs](../../../crates/vint-gpu/src/draw.rs#L4233), `gpu/host.rs`, `gpu/indirect.rs`, new `gpu/draw/native_sequence.rs`.

- [ ] Use [recording traces](../../engineering/producers.md) to identify a repeated sequence on the last worker delaying a submission. Compare intercepted call count, CPU work and unsent GPU gaps. If the queue has no material wait, defer this path for that workload.
- [ ] Add `native_sequence_breaks_cleanly`. Insert a mismatch at every position, including a list reset, closed list, heap or PSO change, barrier, query, predication, indirect call and `after_foreign`. Compare the logical command stream and resource uses to the general path. Prior work must appear once and the mismatching command must execute normally.
- [ ] Implement `Cursor::advance(&mut self, event: &Event) -> Option<Step>` per recording list. Cache only immutable operations from H2. Revalidate each actual event and current state before using its step. Invalidate on every unsupported transition. Start with one compute sequence behind `VINT_NATIVE_SEQUENCE=1`. No predicted future command may be consumed.
- [ ] Measure list-close time, last-worker delay, queue starvation, draw counts and frame tails. Distinguish cheaper handling from fewer intercepted calls. Actual call elimination needs a verified higher-level entry that supplies a complete batch. If one exists, test whole-batch preflight, every exit and all-or-original recording there before reducing crossings. Otherwise keep the call boundary intact.
- [ ] Run offscreen and gameplay validation with and without an R3 pass inside the sequence. Commit only if both routes preserve work and the measured delay decreases.

## H4 · Move stable decisions to local precompilation

**Files** — [pipeline/created.rs](../../../crates/vint-gpu/src/pipeline/created.rs), [pipeline/make.rs](../../../crates/vint-gpu/src/pipeline/make.rs), `gpu/pipeline/blobs.rs`, [shader_cache/identity.rs](../../../crates/vint-gpu/src/shader_cache/identity.rs), new `gpu/pipeline/native_recipes.rs`.

- [ ] Profile loading and rebuilding the same decisions on two launches. Persist only an expensive verified recipe from R3 or H2. Skip a disk format if rebuilding is cheaper. Existing translation and PSO caches stay authoritative for their own entries.
- [ ] Add `native_recipe_roundtrip`. Test old history without the extension, empty, truncated, oversized, conflicting and stale records, interrupted replacement, changed code or layout, a driver upgrade and an equivalent translation. Require a safe miss, stable original keys and no duplicate known, scheduled, built or loaded counts.
- [ ] Implement `decode(bytes: &[u8], expected: &RecipeIdentity) -> Option<Recipe>`. Bound lengths before allocation and verify schema, checksum, title build, source and output digests, layout, effective options and required capabilities. Tie device-specific blobs to adapter and driver. Keep portable decisions independent of driver where valid. Never store pointers, descriptor handles, fences, live generations or inferred future resource states.
- [ ] Add private `native-recipes-v1.bin` beside existing history behind `VINT_NATIVE_RECIPES=1`. Use temporary writes and atomic publication. Keep the last valid file on failure. Precompile and normal startup must agree on selection. Rebuild device objects on launch, resolve dynamic fields on use and learn misses through the normal path.
- [ ] Extend the [device restart checks](../../engineering/pipeline-counts.md) with a native hit, cold miss, damaged entry and disabled launch. Measure initial conversion, second launch, time to input and world, resident memory, disk footprint and first-use waits separately. Commit only with a demonstrated benefit and unchanged ordinary cache behaviour.

## H5 · Evaluate a higher-level shader source

**Files** — [dxil.rs](../../../crates/vint-shader/src/dxil.rs), `crates/vint-shader/src/dxbc.rs`, [pipeline/created/audit.rs](../../../crates/vint-gpu/src/pipeline/created/audit.rs), new `crates/vint-shader/src/bitcode_audit.rs` registered in `crates/vint-shader/src/lib.rs` only if a separate reader is needed.

- [ ] Write `native_bitcode_classification` against synthetic standard, extended, truncated, empty, malformed and unknown-operation containers. Run `cargo test --locked -p vint-shader --lib -- native_bitcode_classification`. A magic number alone must never mark a program usable.
- [ ] Extend the existing offline shader audit with `classify_container(bytes: &[u8]) -> Coverage`. Parse the DXIL part and Xbox extras. Record presence, readable module, stage and entry point, resource metadata, unsupported intrinsics and validator outcome separately. Use a compatible offline reader for instruction inspection. Classify undecodable payloads as unknown. Make no changes to normal translation during the inventory.
- [ ] Add ignored `audit_native_bitcode` using the guarded paths and inventory reader from `audit_recorded_shaders`. Set `VINT_LIST_BENCH_DIR` to private history and `VINT_SHADER_AUDIT_PATH` to a fresh private file. Run `cargo test --locked -p vint-gpu --lib --features bench -- audit_native_bitcode --ignored --test-threads=1 --nocapture`. Deduplicate by full digest. Report coverage by stage and by measured dispatch time, separating replaced shaders and overlapping draw labels.
- [ ] Stop after the inventory if no expensive family has a readable module and a fully understood interface. Otherwise select one representative compute kernel. Translate only understood Xbox operations to equivalent PC DXIL, preserving wave behaviour, resource access, writes and signatures. Keep every unresolved operation on the existing GFX10 route.
- [ ] Validate, sign and replay the candidate against the ordinary shader and any HLSL replacement on identical R1 inputs. Compare actual GPU time, output, driver acceptance and compilation cost. Commit the audit independently. Only integrate recovery for a proven family, using a distinct key for changed translations and automatic fallback for incompatible containers.

## C1 · Adaptive caching

**Secondary objective** — Determine whether [adaptive texture retention](../../engineering/adaptive.md) reduces repeated uploads and streaming stalls without crowding out the hybrid renderer's live resources. Native passes can advance independently. Keep shader translation and PSO warmup identical throughout.

**Files** — [mips.rs](../../../crates/vint-gpu/src/mips.rs), [cardmem.rs](../../../crates/vint-gpu/src/cardmem.rs), [house_run.py](../../../tools/house_run.py), [route_report.py](../../../tools/route_report.py).

- [ ] Record the current policy, effective budget, retained MiB, reuse, evictions, upload bytes, local and nonlocal memory, pressure events and frame tails during the 4K walk and [streaming route](../../engineering/flight.md). The indoor runner enables adaptive retention for both renderer arms. It rejects overriding `VINT_KEPT_MIPS_ADAPTIVE` directly.
- [ ] Compare that policy with a documented fixed positive ceiling via `--set VINT_KEPT_MIPS_MB=<MiB>` on the fixed arm only. Choose the ceiling from the original limit at the measured budget and verify effective values in both logs. Zero means unlimited and is unsuitable as the fixed control. Match the executable, renderer, history, route, graphics and starting memory conditions.
- [ ] Use separate matched walks and repeated streaming runs. Compare 1% lows, p95/p99, missed frame budgets, texture detail, pop-in and memory recovery. Inspect reuse after a purge and under reduced headroom. Reject a policy that conceals stalls by lowering detail or leaves unbounded residency.
- [ ] If results warrant tuning, test growth, shrinkage and cooldown under changing budgets before changing policy. Repeat the comparison with the other renderer path to identify interactions. Report the cache effect separately and make its default decision independently.

## Exit review

For every path record a decision to enable, keep opt-in with a named next test, or remove. Check combined behaviour after separate successes, including low memory, stage replacement, unavailable native PSO, cache restart and a return to the original path. Never sum isolated savings across overlapping GPU and CPU work. Follow the [promotion and rollback rules](2026-12-27-native-renderer.md#validation-and-promotion).
