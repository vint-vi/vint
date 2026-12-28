---
id: "workload"
title: "Automated CPU and offscreen D3D12 workload"
kind: "runbook"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["benchmark","renderer","CPU","D3D12","replay","regression","CI"]
symbols: ["workload::cpu","workload::dispatch","workload::native_gather","synthetic_gathers","native_constants_device_replay","probe_worklist","native_owner_roundtrip","exercise_shapes","exercise_copy_runs","exercise_uploads","bound_split","Host::execute","VINT_WORKLOAD_SAMPLES","synthetic_temporal","synthetic_masks","synthetic_luminance","synthetic_radiance","synthetic_blur","native_compact_temporal","native_compact_masks","native_compact_gathers","synthetic_reconstruction","synthetic_bent_ao","synthetic_light_records","synthetic_disocclusion","native_tile_order_temporal","native_tile_order_masks","synthetic_products","synthetic_ray_classes","native_plane_pair_bitwise","native_panel_source_bitwise","native_panel_upload_bitwise"]
---

# Automated CPU and offscreen D3D12 workload

Run the [workload](../../tools/workload.py) from the repository root on a Windows build machine with Python 3.10+ and the [Rust and SDK prerequisites](runtime.md). Both commands generate their inputs locally. They need no game installation, save, trained cache, launcher or input device.

```powershell
python -B tools/workload.py
python -B tools/workload.py --gpu
```

The default runs CPU checks. Add `--gpu` for the complete suite on a hardware D3D12 adapter with enhanced barriers. It never opens a game window. [Windows CI](../../.github/workflows/windows.yml) runs a one-sample CPU check with its existing test binary. There is no timing threshold in CI.

The runner builds the locked `vint-gpu` library tests with the bench feature and the iterate profile. It locates the exact executable from Cargo's JSON output. Each case runs in a separate process with a fresh working directory, `VINT_CACHE_DIR`, `VINT_DATA_DIR` and temporary storage under a [checked](../../crates/vint-core/src/policy.rs) system temporary folder. Inherited `VINT_*` switches are removed. The runner sets `VINT_WORKLOAD_SAMPLES` and the listed case overrides. A failed check, missing test, missing sample, device failure or 60-second test timeout fails the command. The timeout excludes compilation. A requested GPU check cannot silently fall back to a CPU-only result.

## What a sample covers

The [test harness](../../crates/vint-gpu/src/workload.rs) runs one unscored warmup per phase and seven samples by default. The counts below describe one sample. They are synthetic workloads and do not model the proportions of an indoor frame.

| Phase | Fixed inputs and checks |
|---|---|
| descriptors | Round-trip 262,144 [placed views](../../crates/vint-gpu/src/descriptor.rs#L875) through the shape indexes. Compare the decoded kind, resource, normalized view and address. |
| copies | Plan 2,048 [overlapping batches](../../crates/vint-gpu/src/host.rs#L474) across one or nine destinations. Before timing, [check](../../crates/vint-gpu/src/host.rs#L19784) every page against the last writer in serial order and reject overlap inside a run. |
| uploads | Perform 768 [write-watch and staging passes](../../crates/vint-gpu/src/pgo.rs#L53) over 128 KiB, 512 KiB and 2 MiB objects. Compare the reconstructed bytes after full writes, sparse edits and unchanged closes. The timer includes the byte checks and allocation. |
| record | Time CPU recording of 32 batches of eight reused lists, each containing 32 [indirect dispatch clamps](../../crates/vint-gpu/src/indirect.rs#L499), barriers and a readback copy. Include reset and close. After each batch [execute and wait](../../crates/vint-gpu/src/host.rs#L11472) outside the timer and check every output word. |

The GPU case rotates eight inputs so reusing an earlier result changes the expected bytes. The 115,200-group case corresponds to eight groups per 16×16 tile at 2560×1440. VINT's clamp must emit 65,535 and 49,665 groups followed by six empty records. It runs the clamp shader itself. It does not execute the game's lighting shader.

Version 2 adds an untimed [native gather](../../crates/vint-gpu/src/indirect/gather.rs) check to `--gpu`. It runs a synthetic consumer through the real command signature. It checks both scratch layouts, an empty record, the 65,535 boundary, two complementary 4K counts, all 259,200 groups together and the 524,280 maximum. Every group must execute exactly once. A direct dispatch checks the reset and adjacent root constants. Version 3 adds two more untimed device checks. The [independent probe kernel](../../crates/vint-gpu/src/native_pass/probes.hlsl) needs Shader Model 6.6 with direct descriptor indexing. Its [synthetic replay](../../crates/vint-gpu/src/native_pass/probes.rs) checks clears, inactive probes, packed counts and collisions in the histogram. The [mirror replay](../../crates/vint-gpu/src/host/native_owner.rs) runs with `VINT_NATIVE_OWNER=1` and `VINT_ONE_QUEUE=0`. It verifies upload bounds, partial edits, alias observations, duplicate reads, GPU writes, copy-back and retirement across graphics and compute queues. Version 4 adds two untimed checks. [Handwritten gather](../../crates/vint-gpu/src/native_pass/gather_replay.rs) runs both kernels with synthetic views, checks write masks and compares split and whole dispatches. [Constant buffer replay](../../crates/vint-gpu/src/draw/native_constants.rs) runs with `VINT_NATIVE_CONSTANTS=1` and checks root and table reuse, invalidation on a deferred title copy and a post-close CPU edit. Version 5 adds three untimed D3D12 checks for [temporal GI](../../crates/vint-gpu/src/native_pass/temporal_replay.rs), [material masks](../../crates/vint-gpu/src/native_pass/masks_replay.rs) and the [luminance grid](../../crates/vint-gpu/src/native_pass/luminance_replay.rs). They exercise motion and feedback over five frames, mixed quad masks and wet surfaces, and the 32-slice grid including clipped tiles at 4K. These synthetic checks use no captured shaders. Run the [private comparisons](hybrid.md#temporal-gi-and-material-masks) separately for bitwise comparisons with the original PSOs.

The remaining GPU cases are correctness checks. [Copy routing](../../crates/vint-gpu/src/host/copy_route.rs#L149) checks contiguous staged prefixes across consecutive closes after returning unused reservation tails and compares 20 snapshots per arm with `VINT_UPLOAD_SPANS=1` and `VINT_GRAPHICS_UPLOAD_KIB` set to 0 and 16384. [Queue ordering](../../crates/vint-gpu/src/host.rs#L19602) checks writes and signals with `VINT_ONE_QUEUE` off and on. [Descriptor selection](../../crates/vint-gpu/src/draw/pick_worker.rs#L283) checks serial and worker results over 81,000 slots. [Readback](../../crates/vint-gpu/src/copyback/readbacks/tests.rs#L267) checks visibility of written ranges.

To check [identical large rewrites](copy.md), run the copy replay in a fresh process with `VINT_UPLOAD_SPANS=2`, `VINT_UPLOAD_MATCH=1` and the chosen graphics upload threshold. The replay forces a complete 4 MiB rewrite with the same bytes, verifies that the kernel reported the entire range, checks the resulting one-page copy and compares the GPU image against a CPU snapshot. The [overlapping mip test](../../crates/vint-gpu/src/mips.rs#L4219) needs `VINT_MIP_REUSE=1` and no `VINT_KEPT_CHECK`.

Version 6 adds untimed GPU replays for [transmission blur](../../crates/vint-gpu/src/native_pass/blur_replay.rs), [probe radiance](../../crates/vint-gpu/src/native_pass/radiance_replay.rs) and [compact bindings](hybrid.md#compact-resource-bindings) on temporal GI, masks and both gather variants. For the full suite use an adapter with Shader Model 6.6, native 16-bit shader operations and support for wave32 and wave64. The portable checks generate their own inputs. The private comparison tests require the original DXIL and signatures and run separately.

Version 7 extends `--gpu` with [classified reconstruction](../../crates/vint-gpu/src/native_pass/reconstruction_replay.rs), [bent occlusion](../../crates/vint-gpu/src/native_pass/bent_ao_replay.rs) and [light decoding](../../crates/vint-gpu/src/native_pass/light_records_replay.rs). The first two check synthetic histories and guards. Light decoding compares all words with a scalar GPU implementation, including 63, 64 and 65 records, leading padding, inline input and an overflow case. Use the same version on both sides of any [phase comparison](../../tools/workload.py). These tests do not include the private title shaders.

Version 9 also checks both [tiled passes](hybrid.md#temporal-gi-and-material-masks), the [legacy multiply and ray class probes](../../crates/vint-gpu/src/native_pass/products_replay.rs), [combined depth and stencil](../../crates/vint-gpu/src/resource/plane_pair_replay.rs) [direct panel input](../../crates/vint-gpu/src/overlay/copy/panel_replay.rs) and [GPU-local panel uploads](../../crates/vint-gpu/src/overlay/copy/panel_replay/upload_replay.rs). These seven correctness checks run in isolated processes and add no timed phases. The plane and panel cases allocate synthetic 4K resources. They require no trained shaders, screen or game files.

Version 8 adds a [disocclusion replay](../../crates/vint-gpu/src/native_pass/disocclusion_replay.rs) and compares both transmission blur implementations, including the fallback for exceptional values. The disocclusion case checks both output planes on 16 explicit fixtures, eight generated seeds and six linked masks. [Private comparisons](hybrid.md#history-rejection-and-wave-rounding) use a larger seeded set and the original translated programs. Choose the same workload version for both sides of a timing comparison.

For a separate rendering comparison see the [private material replay](../../crates/vint-gpu/src/native_pass/material_replay.rs). It uses deterministic inputs with the actual translated pixel programs, the original root signature, equivalent fixed-function state and a synthetic rectangle producer. Keep precompile captures, unsigned candidates and pipeline state in the private test directory. Check both colour targets and D24S8 after each draw. Deliberately redirecting the light data must change the selected pixels. This test cannot establish whole-scene equivalence on its own.

## Compare builds

Keep reports outside the checkout. Save the control before rebuilding the candidate. For example, in PowerShell with an existing private directory in `$lab` use the following commands on the two builds.

```powershell
python -B tools/workload.py --gpu --release --samples 15 --json | Set-Content -Encoding utf8 "$lab/control.json"
# After building from the candidate sources
python -B tools/workload.py --gpu --release --samples 15 --compare "$lab/control.json"
```

The report includes the test executable SHA-256, settings and raw nanoseconds. The [comparison](../../tools/workload.py) requires matching workload version, phases, sample count, compiler, profile, OS, CPU information and selected checks. Hardware runs also match the reported adapter and driver. Keep compiler flags, power mode and background load fixed and verify the driver separately if DXGI reports it as unknown. Run the control twice to establish variation before interpreting a change. [Runner tests](../../tools/test_workload.py) cover mismatches, process failures and missing samples.

The text summary shows median time and median absolute deviation (MAD) in milliseconds. Negative percentages mean less time for that phase. Suite seconds include process startup and correctness checks, excluding build and setup. Compare phase timings individually. Their sum has no frame-time interpretation. The workload does not cover scene streaming, title translation, full rendering or presentation.

For a first gameplay FPS measurement, use the [automated indoor screen](walking.md#screen-real-gameplay-fps-on-the-first-circuit). Its `--compare` argument takes a screen run directory. Keep the JSON control from this workflow for `tools/workload.py` only. Confirm performance gains, pacing, residency, visual fidelity and default changes with [settled indoor walks](walking.md).

Version 10 adds three untimed checks to `--gpu` for [Hustler-AMD](hybrid.md#hustler-amd). The [temporal](../../crates/vint-gpu/src/native_pass/temporal_replay.rs) and [mask](../../crates/vint-gpu/src/native_pass/masks_replay.rs) tests check history transitions, roughness and frame cycling on direct, compact, tiled and root-buffer variants. The [constant replay](../../crates/vint-gpu/src/draw/native_constants/hustler.rs) covers descriptor and fill reuse, collisions, deferred writes and list retirement with `VINT_HUSTLER_CONSTANTS=1`. Compare phase times within one workload version.
