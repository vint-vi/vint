---
id: "shader-translation"
title: "Shader coverage, mesh linkage and GPU uploads"
kind: "source"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["DXIL","D3D12","RDNA","ReBAR","mesh","compilation","caching","validation"]
symbols: ["translate_for_host","live_edges","DescriptorUses","fits_unsigned","raw_scalar_load","OPT_WIDE_SMEM","validate_recorded_mesh_links","mesh_link","link_signature","rules_for","VINT_SHADER_TUNE","VINT_SHADER_OPT","VINT_PICK_DELTAS","VINT_FEED_DIRECT","GPUUploadHeapSupported","USER_TABLE_ENTRY","USER_TABLE_SHIFT","OPT_TABLE_SHIFTS","VINT_MESH_TRIM","OPT_UMAX_SHIFT","OPT_SELECTIVE_BROADCAST","broadcast_inputs","OPT_SHORT_EXITS","OPT_SINGLE_BROADCAST","audit_compute_variant","OPT_ZERO_PAIRS","combine_zero_pairs","VINT_MESH_PACK","BOUNDED_BIAS","VINT_SHADER_AUDIT_IDS","audit_mesh_variant"]
---

# Shader coverage, mesh linkage and GPU uploads

[Lighting companions](hybrid.md#lighting-and-final-gather) run a separate translation for verified compute programs. The [scoped options](../../crates/vint-shader/src/emit/tuning.rs) preserve existing table promotions and restore the worker's previous state on exit. Only direct probe activation can elide the group base addition. The ordinary translator retains the dynamic base for split work. Direct companion bytecode must never be returned from an ordinary translation cache hit.

The optional [AMD placement pass](hybrid.md#amd-expression-placement) runs only for the explicit probe companion. [Source key selection](../../crates/vint-shader/src/key_sources.rs) excludes the isolated pass and its exact wiring. Keep any changes to ordinary translation in the key. The two [handwritten gathers](hybrid.md#handwritten-final-gather) use build-time HLSL and bypass the ordinary translator only when binding the additional PSO.

## What counts as supported

VINT [chooses a vertex, pixel, mesh or compute program](../../crates/vint-shader/src/emit/mod.rs#L876) in the supplied shader container. The [translator](../../crates/vint-shader/src/emit/mod.rs#L789) decodes it and analyzes the register values, control flow, resources and I/O. It [emits Shader Model 6.6 DXIL](../../crates/vint-shader/src/emit/shader.rs#L896). D3D12 and the driver turn that into instructions for the host GPU during pipeline creation. Some emitted operations take multiple host instructions to preserve console semantics. VINT does not run a console instruction interpreter for each pixel.

Translation requires support for the forms the program actually uses, including wave operations and access to descriptor fields. A different wave lowering can rescue some programs. The [replacement path](../../crates/vint-gpu/src/pipeline.rs#L150) accepts a compatible local DXIL program, including [selected interfaces without a translation](../../crates/vint-gpu/src/shader_replace.rs#L879). If no viable stages remain, the pipeline cannot execute. Check for missing work. Successful emission, DXIL validation, driver acceptance and visual equivalence are separate tests.

### Offline coverage on 25 December 2026

The private trained history held 19,175 containers with 19,103 distinct logged shader IDs. These are the first eight bytes of BLAKE3. Counts describe this history only. Replayed with the indoor host settings, AMD RDNA, native 16-bit operations, maximum wave width 64, mesh wave32, exact mesh counts, heap first lane, and `VINT_SHADER_OPT=200959` (196863 effective on this adapter). Used the Windows SDK 10.0.28000 DXIL validator on copies of the generated containers. Kept the source, generated data and replacement files outside the project.

| Stage | IDs with emitted DXIL | Passing standalone validation |
|---|---:|---:|
| Vertex | 1,174 | 1,174 |
| Pixel | 8,545 | 8,545 |
| Mesh | 6,695 | 6,645 |
| Compute | 2,684 | 2,684 |
| Total | 19,098 | 19,048 |

Five further compute programs read a descriptor only as data. VINT could not reconstruct those reads. All five had a local DXIL binary, binding interface and view description in the active set of 86 replacements. None of the five IDs appeared in the 533-present GPU profile from [indoor launch 62](indoor.md). That trace included 27 labels with at least one stage in the replacement set, totalling 0.857 ms per present. Membership does not prove a particular override executed or isolate the cost of one stage of a draw. Disabling replacements changes the workload.

The earlier output passed 18,975 times. [Ordering packed signatures](../../crates/vint-shader/src/emit/container.rs#L68) by register with stable ties, matching [unused interpolation modes](../../crates/vint-shader/src/emit/container.rs#L124), and deriving native 16-bit feature flags from the remaining instructions fixed 73 failures. Exactly 34 pixel, 23 vertex and 16 mesh bytecodes changed in the standalone replay. No previous pass became a failure.

### Mesh outputs depend on the consumer

`VINT_MESH_TRIM=1` opts ordinary, in-budget mesh pairs into [component trimming](../../crates/vint-shader/src/emit/mesh_link.rs#L67). It considers whole unread attributes and unused trailing components. A consumer of x and z keeps xyz even if y is unread. Both regenerated signatures keep the physical positions of live values. The [link check](../../crates/vint-shader/src/emit/mesh_link.rs#L112) compares the consumer's mask and rejects unexpected reads, unknown columns and sample-frequency declarations on edited fields. Both stages must retain the original host bindings and reduce the declared group output in total. The ordinary fallback uses the unmodified stages. The switch is off by default and leaves the separate oversized repair unchanged.

The launch 62 signature screen found 270 eligible labels covering 4.188 ms per present. Whole-field and partial-field opportunities overlap. This measures the duration of associated draws before re-emission checks. Run the recorded-pair test below with the same switch to include ordinary pairs.

For a smaller rebuild, pass a [list of observed pairs](../../crates/vint-gpu/src/pipeline/mesh_link.rs#L26) instead of `1`. Join each mesh and pixel ID with a colon in producer-first order. Separate the pairs with commas. Use lowercase 16-digit hexadecimal IDs. Invalid or duplicate pairs disable the optional trial. Both regular and quad variants have to pass their own checks. Selecting by ID does not replace the full bytecode hashes in the cache. To reproduce the indoor list, match [draw labels](../../tools/shader_tune.py) with positive duration in queue 0 of the launch 62 report, keep mesh draws with a pixel stage, deduplicate the pairs and sort lexically.

At 128 vertices and 128 primitives, 65–69 scalar attributes exceed [the DX12 output budget](https://microsoft.github.io/DirectX-Specs/d3d/MeshShader.html#mesh-shader-output-size-limits) of 32,768 bytes. The 50 remaining standalone mesh programs have 85 recorded mesh/pixel pairings. Their independent translations retain the whole interface for other consumers.

For an oversized mesh at [pipeline creation](../../crates/vint-gpu/src/pipeline/host.rs#L925), [link the actual pair](../../crates/vint-gpu/src/pipeline/mesh_link.rs#L68). The [linker](../../crates/vint-shader/src/emit/mesh_link.rs#L200) drops a whole ordinary varying only when the translated consumer declares it unread and the producer matches its semantic, index, register, component range and type. The compiler checks that the regenerated pixel shader has no such input operation and [renumbers the remaining signature IDs](../../crates/vint-shader/src/emit/bitcode/opt.rs#L585). Keep system values, primitive attributes, sample-frequency behavior, original register positions, resource interfaces, mesh counts and command order. Any inconsistent mapping, replacement, missing consumer or failure to fit retains the existing path. The host keeps linked bytecodes separately, counts their retained space and includes both in the [pipeline blob identity](../../crates/vint-gpu/src/pipeline/blobs.rs#L410).

Both standard and quad-mask variants of all 85 pairs passed offline. All 340 stage checks passed, covering 171 distinct linked bytecodes. Per-group declarations went from 33,280–35,328 to 26,624–32,768 bytes. A standalone dump can still exceed the cap. To inspect the actual links, use `VINT_LOG=info,vint_gpu::pipeline::mesh_link=debug` on a diagnostic run. A reset of the earlier control during pipeline startup included two oversized mesh programs among four outstanding pipeline operations. This is correlation only.

To repeat the [recorded-pair replay](../../crates/vint-gpu/src/pipeline/mesh_link.rs#L151), use an isolated process and set `VINT_LIST_BENCH_DIR` to a private pipeline directory with both creation lists. Use the host options above. The test opens the source lists for reading only. It sets the host capabilities from this study and verifies each linked stage on a copy with the SDK validator. No device is required.

```powershell
cargo test --offline --locked -p vint-gpu --lib --features bench --config 'profile.test.package.vint-shader.opt-level=2' -- validate_recorded_mesh_links --ignored --test-threads=1 --nocapture
```

## Reproduce the coverage and select a trial

[Audit the listed containers](../../crates/vint-gpu/src/pipeline/created/audit.rs) offline in two fresh test processes. Set `$env:VINT_LIST_BENCH_DIR` to a private copy of the pipeline folder with the complete creation history. Use the Windows SDK validator. The example assumes the two output files do not exist, the same device options as the indoor walk, and a GPU profile from [the independent diagnostic](gpupasses.md). This test emulates the RX 9070 XT translator settings, without running a device, reading replacement code or creating PSOs. Save effective settings with the reports.

```powershell
$env:VINT_HEAP_FIRST_LANE = '1'
$env:VINT_MESH_COUNTS = 'exact'
$env:VINT_MESH_WAVE32 = '1'
$env:VINT_SHADER_TUNE = $null
foreach ($mask in 200959,10686719) {
    $env:VINT_SHADER_OPT = "$mask"
    $env:VINT_SHADER_AUDIT_PATH = Join-Path $private "shader-$mask.tsv"
    cargo test --locked --offline -p vint-gpu --lib --features bench --config 'profile.test.package.vint-shader.opt-level=2' -- audit_recorded_shaders --ignored --test-threads=1 --nocapture
    if ($LASTEXITCODE) { throw 'Shader replay failed' }
}
$env:VINT_SHADER_OPT = '200959'
$choice = python -B tools/shader_tune.py "$private/shader-200959.tsv" "$private/shader-10686719.tsv" "$private/gpu.json" --replacements $overrides --extra 10485760 --count 280
if ($LASTEXITCODE) { throw 'Review the two audits' }
$env:VINT_SHADER_TUNE = $choice
```

Use a fresh shell. Set `$private` to a folder outside the source tree and `$overrides` to the active shader-replace folder. Omit `--replacements` only for a run without overrides. Remove `VINT_SHADER_TUNE` before the control. The [selection tool](../../tools/shader_tune.py) expects the additive bits that differ between those audits. It rejects mismatched ID sets or lost validation passes. By default it considers only previously valid shaders with new DXIL and identical cached binding data. Draw time contributes to ranking both the producer and consumer. Coverage counts each draw once and includes work outside the shaders, so it is an upper bound on affected time. Review the private lists and run the paired validation separately for oversized meshes.

For a compute binding experiment, change the second audit mask to 16978175. In a clean shell, after setting the paths as above, select the hottest 46 changed layouts with the following command. This mode requires an active replacement directory and a single table pass (1048576 or 16777216). It rejects changes to other stages and skips unchanged layouts. Check `tables_per_present` in a separate [render audit](descriptors.md) before measuring.

```powershell
$choice = python -B tools/shader_tune.py "$private/shader-200959.tsv" "$private/shader-16978175.tsv" "$private/gpu.json" --tables --extra 16777216 --count 46 --replacements $overrides
if ($LASTEXITCODE) { throw 'Review compute binding changes' }
$env:VINT_SHADER_TUNE = $choice
```

## Cold translation time

[Join liveness](../../crates/vint-shader/src/emit/lower.rs#L16572) starts with every directly read value queued unconditionally. A conditional traversal into one of these values cannot add a live incoming edge. Keep the edge to it and let the queued visit cover the predecessors. This avoids an explosion of subsets when the hash iteration reaches the unrestricted visit late. Keep the condition history and loop handling for indirectly read values.

[Descriptor use lookup](../../crates/vint-shader/src/emit/lower.rs#L10061) now [indexes use sites](../../crates/vint-shader/src/emit/descriptor_uses.rs) lazily for the translation. For a given load choose its first non-scalar consumer if present, then its first scalar consumer. If the load has no consumer, choose the first used twin in scalar site order with the same opcode, root, byte offset and dynamic term. The actual access still uses the original operands.

The two long pixel translations `134379ec4e54d218` and `cbe258e224519eac` initially took 30.37 and 4.44 seconds in an instrumented standalone release replay. Times varied with visit order. One additional probe counted 1,421,344 visits on the former. Skipping redundant visits reduced that count to 2,642. With both changes, one instrumented run took 186 and 151 ms respectively. All 19,098 emitted shaders in the history kept their DXIL hashes and validation results. These are translation costs. They do not estimate steady-state frame time. See [startup progress](pipeline-counts.md).

## Trying a compiler change

Use the [selector](../../crates/vint-shader/src/emit/tuning.rs) to add a pass to specific shaders. For example, `VINT_SHADER_TUNE=39f0e9aeb156a61c=1048576,5cf00dc39042edaf=0x80000` selects two independent additions. Supply 16 hexadecimal digits per ID and decimal or `0x` masks. Duplicate keys, unknown bits and malformed entries reject the whole selection. Remove the setting and restart for the control. The [per-program digest](../../crates/vint-shader/src/emit/by_hash.rs#L470) includes effective extra bits. A global `VINT_SHADER_OPT` or [source change](../../crates/vint-shader/src/lib.rs#L51) can rebuild many translations. Warm that build first. Keep the executable filename and check the [startup driver probe](lighting.md).

| Additive bit | Experiment and guard |
|---:|---|
| 262144 | [Shorter exact arithmetic](../../crates/vint-shader/src/emit/compact.rs) for half conversion and selected RDNA operations. Preserve rounding, NaN handling, underflow and signed zero. Avoid the median shortcut for equal or subnormal bounds. |
| 524288 | Simplify and merge eligible compute reads before inserting [first-lane broadcasts](../../crates/vint-shader/src/emit/bitcode/uniform.rs#L531). Re-evaluate uniformity and preserve memory effects. |
| 1048576 | [Promote up to twelve named compute table entries](../../crates/vint-shader/src/emit/table_words.rs#L74) to root constants. Resolve [the exact staged words](../../crates/vint-gpu/src/draw.rs#L1768) after preparing all descriptors. If any entry is unavailable the entire group takes the ordinary list lookup. Re-emit without promotion if the root signature could exceed 64 DWORDs. |
| 2097152 | [Prove bounds on unsigned offsets](../../crates/vint-shader/src/emit/bitcode/opt.rs#L809) before omitting the outer host cap. Unknowns and potentially wrapping offsets retain it. |
| 4194304 | [Simplify empty control-flow edges](../../crates/vint-shader/src/emit/shader.rs#L1300) for a named compute program. Per-program only. A global request through `VINT_SHADER_OPT` cannot opt every program into this, and `VINT_JOIN_EDGES=0` disables it. |
| 8388608 | Group adjacent words of the same [scalar buffer load](../../crates/vint-shader/src/emit/lower.rs#L9930) into two- or four-word raw reads. Require a single SRV, the original guard and a fixed dword-aligned offset. The final word must fit even after the maximum heap base. |
| 16777216 | Also promote the [byte adjustments](../../crates/vint-shader/src/emit/table_words.rs) of raw descriptors to compute root constants. This includes 1048576. Request one extra DWORD only when the program needs the adjustment. The same fallback covers the whole group. |
| 33554432 | Use an unsigned maximum in the [raw buffer address calculation](../../crates/vint-shader/src/emit/lower.rs#L11207) across shader stages. A wrapping sum is below both unsigned inputs. Taking the larger of the original offset and the sum preserves the original out-of-range offset on overflow. The host cap and view bounds still apply. |

Each [raw SRV component](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/ld-raw--sm5---asm-) is independently zero beyond the view. The wide form never reads an extra word. Root views, computed offsets, possible wrapping and offsets near the host cap stay on the per-word path.

On the RX 9070 XT an independent Shader Model 6.6 compute check used a descriptor table with a raw SRV of 65,533 words, starting 16 bytes into a larger buffer filled with nonzero pseudorandom data. Dispatches at 65,536 word offsets used four scalar reads, two double-word reads, one four-word read and one four-float read reinterpreted as integers. The emitted DXIL had masks 1, 3 and 15 with alignment 4. All 1,048,576 words matched the CPU oracle, including the partial last vectors and zeros past the view. This tests the device behavior assumed by the pass. It does not establish whole-shader equivalence.

These experiments are off by default. Compare exact settings, workload and frame pacing on the [indoor walk](indoor.md). Inspect individual dispatch timings in a separate [GPU trace](gpupasses.md). Code size and register counts alone cannot predict frame rate.

### Table-offset replay

Repeating the standalone audit after adding the raw offset path produced the same default result file byte for byte. SHA-256 `b8f209299f8a1a80083ac8462ce7286440a5200addb1dd137ed03a08f2e0d226`. This file includes generated DXIL and binding digests. Rechecking all 85 oversized mesh and pixel pairs also passed all 340 stage validations across ordinary and quad variants.

A separate global mask of 16978175 (effective 16974079, the normal mask plus 16777216) changed DXIL and bindings for 2,357 compute programs. None of the 19,103 IDs changed validation status. The changed programs totalled 358,071,780 bytes before and 321,521,300 bytes after. SHA-256 of that audit `8bf5e1e73ff11f9c2c4772438f281849510d6efcf7db2563a8502ab2124ae3e8`. The [indoor control](indoor.md) in launch 62 included 759 matching compute labels worth 9.262 ms per present, including other resource work and any replacement programs. Comparing just table words against table words with offsets changed 42 of 46 hot programs in a smaller replay. Neither bytecode size nor the cost of a matching label establishes the time saved by this option.

## Comparing compiled forms on the host

Used local Radeon GPU Analyzer in D3D12 mode targeting `gfx1201`. The 46 heaviest compute labels in indoor launch 62 accounted for 5.923 ms of the instrumented graphics queue. The labels include the cost of resource access and may refer to programs with active overrides. For each label the offline compiler took VINT's DXIL and corresponding root signature for four forms. All 184 compilations completed. Five of those labels are outside the separate set of 46 eligible table trials selected by the audit tool.

| Compute ID | Original VGPRs | With wide scalar loads | With wide loads, proven bounds and table shifts |
|---|---:|---:|---:|
| `39f0e9aeb156a61c` | 256 | 256 | 256 |
| `87df99711607dd60` | 161 | 159 | 164 |
| `8cb27ccf2d50c606` | 120 | 120 | 144 |
| `f0c91b4d2578f5bf` | 96 | 72 | 84 |
| `a3d1a26ad0c8c2cd` | 167 | 144 | 144 |

The first program still used the maximum register count. Its reported scratch dropped from 3,264 to 1,952 bytes in the combined form and the ISA size fell from 547,484 to 487,984 bytes. The wide form alone used 3,216 bytes of scratch and 585,568 bytes of ISA. Check the installed driver and the actual scene separately. A register count does not measure occupancy, instruction counts do not measure runtime frequency and the compiler can choose different code in the application.

### Raw offset trial on 26 December 2026

The standalone comparison of 200959 and 33755391 gave the same validation status and binding digests for all 19,103 IDs. With the AMD mask the effective values were 196863 and 33751295. DXIL changed for 796 valid vertex, 7,080 pixel, 6,645 mesh and 2,204 compute programs. The [selection tool](../../tools/shader_tune.py) with `--count 120 --extra 33554432`, the active replacement directory and the launch 62 report returned 42 compute, 39 pixel, 37 mesh and two vertex programs covering 10.346 ms of labels per present.

Two [precompile captures](walking.md) retained the first 12 compute IDs in that ranking. All 12 had different DXIL and identical root signatures between arms. The [offline compiler](lighting.md) targeting gfx1201 used fewer VGPRs on eight, more on one and the same count on three. Nine ISA sizes fell, two rose and one was unchanged. The code for `fd46520032208bed` matched byte for byte. Selected examples follow.

| Compute ID | VGPRs, original → UMax | Scratch bytes | ISA bytes |
|---|---:|---:|---:|
| `39f0e9aeb156a61c` | 256 → 256 | 3264 → 3200 | 547484 → 571276 |
| `5cf00dc39042edaf` | 212 → 192 | 0 → 0 | 87008 → 83932 |
| `5a51983c7d66607b` | 162 → 144 | 0 → 0 | 249252 → 241720 |
| `f0c91b4d2578f5bf` | 96 → 72 | 0 → 0 | 41288 → 39376 |
| `2dc364df5d3278b8` | 70 → 72 | 0 → 0 | 34636 → 33412 |

For the [indoor comparison](indoor.md), keep the previous 27262976 mask on `39f0e9aeb156a61c`. Its 1,952 scratch bytes and 487,984 ISA bytes were both lower than either new capture. Use 33554432 for the other 119 programs. Static results alone do not predict frame time.

## Resizable BAR

The host [checks D3D12 options 16](../../crates/vint-gpu/src/host.rs#L18672). When supported, [GPU upload heaps](https://microsoft.github.io/DirectX-Specs/d3d/D3D12GPUUploadHeaps.html) allow CPU writes directly into GPU-local memory. This choice is independent of shader compilation. [Scratch storage](../../crates/vint-gpu/src/host.rs#L3726), [direct heap updates](../../crates/vint-gpu/src/heapfeed.rs#L1976) and [local staging](../../crates/vint-gpu/src/staging/local.rs#L35) have distinct paths and limits. Retain the fallback for unsupported adapters and failed allocations. Avoid CPU reads from write-combined GPU memory.

The RX 9070 XT indoor control reported support, a 174 MiB direct graphics heap with `VINT_FEED_DIRECT=1`, and 96 MiB of local staging allocated under `VINT_LOCAL_UPLOAD_MIB=128`. A requested limit does not imply that all arenas were allocated, that every upload used them, or that the PCIe link was saturated. Check the [copy measurements](copy.md) and actual logged placements.

The [guided control](indoor.md) also recorded placement for 527 presents. Every measured staging write for taken buffers and buffer objects went to GPU-local memory. This averaged 24.72 MB across 80.73 writes per present, with zero bytes of fallback for this path. These totals exclude other traffic such as textures and readbacks.

### GPU upload copy probe

On the same system, a synthetic D3D12 probe wrote 16 MiB of ordinary memory to a mapped `GPU_UPLOAD` buffer in 4 KiB to 4 MiB chunks. It rotated the copy order, issued a store fence per chunk, discarded two samples and took the median of thirteen. With 256 KiB chunks and aligned input the existing [REP MOVSB](../../crates/vint-gpu/src/safecopy.rs#L61) wrote 11.19 GB/s. REP MOVSQ, a library copy, 256-bit vector stores and streaming stores with and without prefetch ranged from 10.94 to 11.20 GB/s. A 12-byte source offset gave 11.14 to 11.21 GB/s for that size. The methods were checked on ordinary memory. The bandwidth measurement covered only CPU writes to mapped memory. It did not validate GPU reads or measure PCIe utilization during play. Retain the guarded copy and its normal fault handling.

## Selective uniform broadcasts

The optional [compute pass](../../crates/vint-shader/src/emit/bitcode/uniform.rs#L388) uses `OPT_SELECTIVE_BROADCAST` (67108864) with uniform loads. It walks SSA operands backwards through joins and loops from branch conditions, addresses, resource reads, handles and wave operations. Only contributing uniform extracts get the extra first-lane instruction. A loaded value used solely as arithmetic data or a store payload can stay in the original registers. Existing wave operations, memory reads and arithmetic precision stay intact. This may shorten some live ranges but can also increase vector pressure. Check generated ISA per program before timing a selection.

The [ranking tool](../../tools/shader_tune.py) accepts this bit. Replaying 19,175 recorded containers gave identical validation outcomes and bindings for all 19,103 unique programs against the ordinary mask. Of these, 19,048 passed standalone validation, 50 required the existing oversized link handling and five had private replacements. Only 1,936 valid compute bytecodes changed. A separate ten-program selection changed ten bytecodes with the same validation outcomes. Only `39f0e9aeb156a61c` changed bindings, as expected from its additional table shifts.

Of the ten programs compiled offline for gfx1201, nine retained the control root signature and all ten retained their LDS sizes. Compare the new forms to the best measured alternatives as well as the original compiler input.

| Program | Extra mask | VGPRs | Scratch bytes | ISA bytes |
|---|---:|---:|---:|---:|
| `87df99711607dd60` and `915ed81ea580a276`, each | 67108864 | 161 → 145 | 0 → 0 | 51736 → 51928 |
| `5cf00dc39042edaf` | 101187584 | 212 → 192 | 0 → 0 | 87008 → 83364 |
| `39f0e9aeb156a61c` | 94896128 | 256 → 256 | 3264 → 1984 | 547484 → 501424 |

The first two programs used 159 VGPRs with UMax alone. On `5cf0` the new combination of UMax, late broadcast and selective broadcast retained the UMax register count and removed 568 ISA bytes. On `39f0`, adding both broadcast passes to mask 27262976 increased scratch by 32 bytes and increased the number of static scratch load instructions from 7,964 to 8,074. The control had 11,348. These disassembly counts do not measure execution frequency. Keep 27262976 for this program in the [indoor trial](indoor.md).

Selective broadcast alone retained the same VGPR count and increased code size on `2dc3`, `34fb` and `8cb2`. The ISA matched the control byte for byte on `5a51`, `9938` and `f0c9`. Leave the pass disabled globally.

## Screen probe search branches and spill traffic

Use the [single compute replay](../../crates/vint-gpu/src/pipeline/created/audit.rs#L205) in an isolated test process. Set `VINT_LIST_BENCH_DIR` to a private pipeline history, `VINT_AUDIT_COMPUTE` to a 16-digit identifier and `VINT_AUDIT_DXIL` to a fresh private file. With the indoor shader settings and the desired `VINT_SHADER_TUNE`, run `cargo test --locked -p vint-gpu --lib --features bench -- audit_compute_variant --ignored --test-threads=1 --nocapture`. This validates and signs a detached translation. Compare its binding digest before using an existing root signature. Check the signed bytes and signature against the actual precompile capture.

* `OPT_SHORT_EXITS` (268435456) [bypasses empty forward jumps](../../crates/vint-shader/src/emit/bitcode/opt/exits.rs#L6) when doing so cannot change a phi input. A second single-predecessor test for the same exit can join the first with a select. Only short integer comparisons and bitwise expressions can move. The unselected result stays masked. Keep memory operations, wave instructions and loop backedges in place.
* `OPT_SINGLE_BROADCAST` (134217728) [removes redundant compiler hints](../../crates/vint-shader/src/emit/bitcode/uniform.rs#L495) after merging and dead code cleanup. Only consider newly inserted calls. The sole user must read the first active lane in the same block, directly or through one single-use bitcast. Count uses in phi nodes and conditions too. The title's original lane read stays in place.

For `39f0e9aeb156a61c` the earlier 27262976 selection reproduced the previous signed DXIL exactly. Each new candidate used the same binding digest, root signature, 512 bytes of group memory and 256 vector registers. The AMD offline compiler targeting gfx1201 gave these results. The scratch counts are static instructions. The load widths column sums their operand sizes once each, independent of branches, lanes and iteration counts.

| Mask | Scratch bytes | Scratch loads | Load widths in bytes | Scratch stores | ISA bytes |
|---|---:|---:|---:|---:|---:|
| 27262976 | 1952 | 7964 | 53904 | 557 | 487984 |
| 295698432 | 1936 | 1586 | 9052 | 472 | 575460 |
| 161480704 | 1968 | 7300 | 55668 | 567 | 477452 |
| 162004992 | 2000 | 7921 | 51232 | 553 | 536704 |
| 429916160 | 1968 | 1618 | 9660 | 474 | 541736 |

The [indoor experiment](indoor.md) selects 295698432. DXIL branch count fell from 4,065 to 2,097 and the same 363 typed float buffer loads remained. The increased ISA size and unchanged register ceiling make the runtime check important. Applying the single-broadcast pass alone after cleanup removed 335 first-lane calls, compared with 11 in a discarded earlier implementation before cleanup. The shorter ISA alone does not demonstrate less memory traffic. Both passes default off.

## Pro lighting and mesh experiments

The optional RDNA compute pass [OPT_ZERO_PAIRS](../../crates/vint-shader/src/emit/bitcode/opt.rs#L486), bit 536870912, combines two private same-block ordered f32 zero tests feeding one OR. It compares the minimum of the two magnitudes to zero using the existing RDNA min/max capability. It leaves the multiplication and selection intact. The [tests](../../crates/vint-shader/src/emit/bitcode/opt.rs#L2053) cover signed zero, NaNs, infinities and subnormals. The recorded audit changed four selected compute programs out of 19,103. Binding digests and validator outcomes were identical.

For ordinary mesh and pixel pairs, `VINT_MESH_PACK=1` extends `VINT_MESH_TRIM` to unread leading and interior columns. The [linker](../../crates/vint-shader/src/emit/mesh_link.rs#L200) uses one survivor mask for [stores and reads](../../crates/vint-shader/src/emit/bitcode/opt.rs#L585), keeps the semantic, register and interpolation, and rebuilds usage masks in column order. A dynamic column, incompatible declaration or non-shrinking result prevents optional linking. Oversized repairs keep their existing rules. The linked bytecodes identify the resulting pipeline. Standalone stages remain available to other consumers.

Use `python -B tools/gpu_profile.py <diagnostic-folder> --mesh-pairs 150` to generate the [selection](../../tools/gpu_profile.py#L324) by paired draw duration. The 150 highest-cost pairs from the initial 4K PS5 Pro profile covered 14.400 of 14.879 ms of paired draws. At these settings the recorded replay including oversized repairs passed 892 stage checks across 446 links and 544 distinct linked bytecodes. Coverage is the cost of the original draws. See [runtime measurements](indoor.md) for performance.

## Sharing screen probe coordinates

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. The per-program compute flag `SHARE_OFFSETS` (0x80000000) in `VINT_SHADER_TUNE` runs [after short exits](../../crates/vint-shader/src/emit/shader.rs#L943). The [pass](../../crates/vint-shader/src/emit/bitcode/opt/offsets.rs) moves identical wrapping 32-bit integer add, subtract, multiply and bitwise AND, OR and XOR operations to the nearest common dominator of the copies. It excludes heap handle indices, reads, shifts, floating point and wave operations. It can share empty forward exits carrying the same value to a single phi. This can extend live ranges, so measure each named shader separately.

For `39f0e9aeb156a61c`, retain the existing selection and change only its mask from 295698432 to 2443182080 to isolate this pass. Check binding digests, signed DXIL, root signature, offline scratch usage, [command timings](rt-lighting.md) and uninstrumented gameplay. Default settings are unchanged.

## Shared address bounds for scalar reads

Reviewed base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes, 27 December 2026. The [per-program selector](../../crates/vint-shader/src/emit/tuning.rs) accepts `BOUNDED_BIAS` (0x40000000) only via `VINT_SHADER_TUNE`. Combine it with `OPT_PROVEN_OFFSETS` for 0x40200000 or also include `OPT_WIDE_SMEM` for 0x40a00000. OR the chosen bits into each existing mask. Keep other programs' masks intact. Changing translator sources updates the translation fingerprint. Per-program changes on that build use the existing rules digest.

For [scalar SRV reads](../../crates/vint-shader/src/emit/lower.rs#L9930), a staged view starts up to 12 bytes early. A whole-heap offset instead fits within `CONSTANTS_REACH`. A [fixed, aligned read](../../crates/vint-shader/src/emit/lower.rs#L17034) of one, two, four, eight or sixteen dwords can share one unsigned minimum on that bias when the last guest word starts at or below 65,472. The ordinary unsigned proof sees the constant word offset plus that bounded bias. It can remove each subsequent cap without bypassing the host safeguard. The range proof also excludes addition overflow. Dynamic, negative-as-unsigned and unaligned offsets keep the ordinary path, as do views without a shift. No sampler, float precision, mesh export or branch changes are required.

Use [`VINT_SHADER_AUDIT_IDS`](../../crates/vint-gpu/src/pipeline/created/audit.rs#L148) for a focused replay of comma-separated 16-digit IDs. Missing and duplicate IDs fail. Unset it before a full coverage audit. For a single standalone mesh, use [`audit_mesh_variant`](../../crates/vint-gpu/src/pipeline/created/audit.rs#L211) with `VINT_AUDIT_MESH` and the same path, host and output precautions as the compute replay. Inspect both instruction counts and requested dwords in the validated DXIL. Wider operations can retain components the optimizer eliminated on the original path. A standalone replay cannot establish mesh linkage or runtime correctness. See the [indoor evidence](indoor.md) for the selection.

## Earlier mesh lane checks and shared attribute work

Reviewed on `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` plus local edits. Select [MESH_GUARDS](../../crates/vint-shader/src/emit/tuning.rs#L16) with `VINT_SHADER_TUNE=<16-digit mesh ID>=8192`. The bit is local to each selected program. [The mesh pass](../../crates/vint-shader/src/emit/shader.rs#L950) runs after ordinary cleanup. Other stages and unselected translations keep their existing code. The source fingerprint changes once for this build. Keep the ordinary control and the trial on the same executable.

* [Count lanes directly](../../crates/vint-shader/src/emit/lower.rs#L17053) for all-ones masks on mesh threads with a fixed logical lane and no lane exchange. The low count is the smaller of the lane number and 32. The high count is the rest. Return the lane itself only when the high instruction adds exactly that low count. Keep masked writes, arbitrary accumulators and partial masks intact.
* [Combine repeated tests](../../crates/vint-shader/src/emit/bitcode/opt/mesh_guards.rs#L147) only across two single-entry branch pairs with the identical predicate. Values at a join follow the matching incoming edge. Only pure calculations can move past the second fetch. Keep effects, barriers and dependencies on join calculations out of the transformation. Ordinary block-local reuse can now remove repeated lane reads and immutable descriptor loads.
* [Defer attribute work](../../crates/vint-shader/src/emit/bitcode/opt/mesh_guards.rs#L35) to the start of a single-predecessor arm only when that arm dominates every use, including incoming edges of phi nodes. Move scalar operations and fixed buffer reads only. A preceding read stays above an intervening write or barrier. Wave operations stay at their original lane coverage.

This uses existing shader predicates. It leaves rasterizer state, visible primitive counts, depth and stencil tests, discards, mesh output declarations and material bindings intact. Zero observed pixel invocations do not authorize skipping geometry. See the [4K indoor comparison](indoor.md).
