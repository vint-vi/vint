---
id: "adaptive"
title: "Adaptive retained textures and descriptor costs"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["streaming","texture","descriptor","VRAM","flight","throughput","cache","profiling"]
symbols: ["VINT_KEPT_MIPS_ADAPTIVE","VINT_KEPT_MIPS_MB","AdaptiveLimit","Store::trim","HostHeap::make_from","desc_total","kept_hits"]
---

# Adaptive retained textures and descriptor costs

## Choosing a policy

Set `VINT_KEPT_MIPS_ADAPTIVE=1` on the child process and leave `VINT_KEPT_MIPS_MB` unset. Remove both variables and restart for the original target/24 limit (128–512 MiB). An explicit numeric MiB setting wins, including zero for unlimited size subject to the existing memory pressure checks. These switches govern the store of released mip textures available for reuse. They leave texture detail, live resources, submission order and descriptor visibility unchanged.

The [policy](../../crates/vint-gpu/src/mips.rs#L3314) starts at the original limit and uses the same cached [local memory figures](../../crates/vint-gpu/src/cardmem.rs#L253) as [Store::trim](../../crates/vint-gpu/src/mips.rs#L1988). All sizes below are MiB. Use the effective process budget, which can change as other applications consume VRAM.

- Subtract the [margin](../../crates/vint-gpu/src/cardmem.rs#L122) (greater of 256 or 1/16 of budget) from budget to get target. Subtract usage and [reserve](../../crates/vint-gpu/src/cardmem.rs#L131) (1/16 of budget clamped to 256–512) from target to get remaining room.
- The upper bound is 1/6 of target rounded down in steps of 64, capped at 2,048 and floored at the original limit. Clamp to new bounds as the budget changes.
- With ≥768 room and ≤64 of unused capacity, grow 64 at most every 15 frames. Below 256 room, cut 128 at most every eight frames and postpone growth for 90 frames. Between those thresholds hold steady. The ordinary heap pressure check can evict sooner. Without figures, drain kept textures and reset the adaptive state.

## Repeating the comparison

Use the [single-lap flight](flight.md) and [compute profile recipe](tuning.md). Reuse one optimized `bench` executable, the same isolated cache with restored text metadata, and a fresh copy of the same seed for each process. Keep `VINT_STREAM_TRACE=1`, `VINT_MIP_READ_COMBINED=0` and default copy routing. The previous 63-key set plus the confirmed miss from G gave 64 keys. The profile SHA256 was `f4fe409fb0a67805814fdb3f53e14eda6b0d74694db212970c9fec62d5eba1dd`. Binary SHA256 was `94d4275deba0384384bb763bba3b4dd0431615fca9df06de44e2f378f1100de4`.

Run `python -B tools/texture_profile.py <capture-folder>` after the post-roll. The [reader](../../tools/texture_profile.py) uses span ends between lap markers. It joins kept samples by frame, excludes partial groups and separates nested timings. Check `no_budget_events`, frame counts, dropped draws, lost events and [flight gaps](trace.md) for each run. Compare whole-lap FPS, FPS calculated over intervals under 100 ms, and matched sectors. Filtering alone can hide regressions.

## Five flights on the RX 9070 XT

December 13, 2026. Same 5950X machine and driver as the [flight baseline](flight.md). Series X mode, borderless 2560×1440, FSR 4.1 with maximum internal 1712×960, target 60, frame generation and mods off. Each fresh process settled 35 seconds before the same 4,698.6 m lap at 45 m/s with the clock frozen at noon. The restored ordinary history held 3,635 keys outside the profile. Pipeline binaries and the driver cache could evolve.

| Order and policy | Presents | Full FPS | FPS below 100 ms | p95 / p99 ms | Worst ms | ≥100 ms | Texture ms | Upload regions per present | Reuse | Peak used MiB | Min free MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 Default 512 | 2,569 | 24.609 | 24.765 | 63.14 / 83.14 | 193.84 | 8 | 6.93 | 499 | 38.66% | 10,531 | 2,769 |
| 2 Adaptive | 2,820 | 27.007 | 27.007 | 52.69 / 62.68 | 89.77 | 0 | 5.14 | 282 | 63.88% | 11,667 | 1,744 |
| 3 Fixed 1,536 | 2,732 | 26.164 | 26.234 | 54.83 / 70.40 | 192.79 | 3 | 5.59 | 325 | 59.55% | 11,339 | 2,062 |
| 4 Adaptive | 2,701 | 25.867 | 25.885 | 55.85 / 70.31 | 111.91 | 1 | 5.57 | 293 | 64.36% | 11,752 | 1,690 |
| 5 Default 512 | 2,570 | 24.614 | 24.677 | 60.70 / 79.32 | 111.90 | 4 | 6.89 | 495 | 39.07% | 10,484 | 2,899 |

Full and filtered FPS are reciprocal mean present intervals for the indicated population. Reuse is released-entry hits divided by requests at cache sample boundaries. All live-hit counts were zero. The sampling clock can differ from presents by one frame. Peak used is from one-second perf rows and minimum free uses per-frame effective budget less usage.

- Equal-weight run means for adaptive versus default were 26.44 versus 24.61 FPS overall (+7.4%) and 26.45 versus 24.72 FPS below 100 ms (+7.0%). Mean per-lap p95 fell from 61.92 to 54.27 ms. Upload regions per present fell 42.1% and texture CPU elapsed time fell 22.5% from 6.91 to 5.36 ms. Mean reported usage rose 1,414 MiB.
- In the first default/adaptive pair, adaptive improved 8 of 9 matched sectors with median −3.52 ms. In the reverse pair it improved 8 of 8 with median −1.98 ms. Use 20 equal wall-clock sectors, reject any interval ≥100 ms including spanning gaps, any dropped draw or indirect miss bucket, or draws differing by more than 15% of the lower value. Do not require equal upload counts, which change with cache size.
- Adaptive reached the start at 1,408 and 1,664 MiB and reached 2,048 MiB after 5.33 and 3.57 s. Minimum room after margin and reserve was 394 and 338 MiB. Neither lap triggered contraction. Pressure response was unit-tested only. The two adaptive laps straddle the single fixed result. A repeatable FPS advantage over fixed 1,536 remains unproven. Retain the opt-in for further tests.

## Where submission time went

On adaptive flights, [immediate mirrors](../../crates/vint-gpu/src/host.rs#L9200) took 2.72 and 3.03 ms per present, about 53–54% of the raw texture envelope. They processed 418 and 442 handles per present. Recording mip regions took 0.94 and 0.98 ms. Delayed flips took 0.15 ms each flight. Scanning lingering slots and unmaking expired ones together took 0.10–0.11 ms. Scratch clearing, unbind enqueue and event upload retirement together took under 0.004 ms. The first nonempty trim including its telemetry took about 0.012 ms per present. The outer stage residual was 0.14–0.15 ms including initial drains, uninstrumented work, rounding and tracing.

Across all instrumented drain paths, [descriptor creation and updates](../../crates/vint-gpu/src/descriptor/host.rs#L1889) consumed 3.07 and 3.39 ms for 449 and 474 calls per present. These aggregates overlap the above stages. The biggest measured substage was [hold](../../crates/vint-gpu/src/texevents.rs#L2316) at 1.12 and 1.22 ms, followed by made-slot lock acquisition at 0.58 and 0.66 ms and event creation with bookkeeping at 0.56 and 0.60 ms. Record lookup and backing-resource updates were each about 0.11–0.13 ms. Lock acquisition includes uncontended calls and scheduling. Hold includes registry access and decisions.

Under 100 ms with ≥500 publications, adaptive flights had 123 and 140 intervals. Mirrors averaged 7.92 and 10.51 ms in these bursts, lock acquisition alone 2.64 and 3.62 ms across drain calls, and copy recording 5.39 and 5.56 ms. Per-present attribution uses completion timestamps. The intervals can include work for other frames.

## Next experiment

See the follow-up [descriptor comparison](descriptors.md) for the implementation and measured effect.

Split the registry lock wait from the body of `hold` and count repeated [queued mirrors](../../crates/vint-gpu/src/texevents.rs#L1732) per handle **and record generation**. Test reducing redundant registry work first. Key equality alone cannot establish that a slot still refers to the right resource across releases, remakes or deferred flips. Verify against existing descriptor and kept-texture diagnostics, draws and images. Maintain submission and lifetime ordering. No descriptor behaviour was changed here.

## Validation limits

All 64 selected compute pipelines were created before input on every run. There were no waits recorded for them, other compute waits ≥250 ms, lost events, missed GPU marks, device removal or respawns. No multi-second freeze occurred. The count of one-second buckets with dropped draws or indirect misses in run order was 6/102, 2/103, 2/102, 3/102 and 2/102. Parts of the start scene were occluded during the two warm-up spot checks. The visible road, foliage and building textures looked consistent. In-motion image equivalence, longer runs under pressure and other hardware remain unverified.

Draws and GPU load varied. Median graphics queue report time was 25.73 and 28.44 ms for adaptive. The timing probes include scheduling and measurement overhead. Results describe this instrumented build and route. The private lab holds the five captures, analysis and 107-file digest list with SHA256 `ce0c9b5bcf57df0e8bb03fc958d9270add52df0d368b88ed2f34c059e16909ed`.
