---
id: "tuning"
title: "Selective compute prewarming and texture submission results"
kind: "observation"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["streaming","compute","prewarm","profiling","mip","flight","sustained","throughput"]
symbols: ["VINT_COMPUTE_PREWARM","VINT_MIP_READ_COMBINED","mip_source_state","selected_compute","VINT_QUAD_PREWARM","ready_50ms"]
---

# Selective compute prewarming and texture submission results

The [adaptive sizing trials](adaptive.md) extend this work with a 64-key profile, a fresh default control and timings for cleanup and descriptor writes.

## Using a compute profile

The opt-in profile supplements the ordinary usage history. Existing usage and opening lists evolve locally and can be missing on a second machine. A transfer requires the same title, pipeline definitions, shaders, translation settings and a compatible cache. No title data goes into the checkout.

1. Record representative [bench streams](trace.md) on an isolated test cache. Keep training captures separate from evaluation. Check lost events, successful completion, device errors and [cache integrity](streaming.md). Use the post-capture usage list that includes the newly encountered keys.
2. Run `python tools/compute_profile.py <used-pipelines.txt> <stream-1.csv> <stream-2.csv> --output <profile.keys>`. The [generator](../../tools/compute_profile.py) scans complete streams, including setup. It selects compute waits ≥250 ms with at least 90% overlap with one creation of the same prefix, then resolves each prefix to one full usage key. The command refuses missing or ambiguous prefixes, recorded losses, empty results and existing output files. Change the threshold with `--min-ms` when a different target is intended.
3. Set `VINT_COMPUTE_PREWARM` to the absolute profile path on the child process. The [reader](../../crates/vint-gpu/src/pipeline/make.rs#L3412) accepts up to 1,024 distinct 32-digit hexadecimal keys, one per line, at most 64 KiB. Use UTF-8 without BOM. An unreadable or invalid file leaves normal selection in effect. Unset the variable to roll back. Keep `VINT_PRELOAD` enabled.
4. The [listed queue](../../crates/vint-gpu/src/pipeline/make.rs#L1581) prioritises exact matches with compute records. [Selected pipelines](../../crates/vint-gpu/src/pipeline/make.rs#L1392) pass the ordinary usage and lazy-opening filters, even on a machine that has never used them. The normal shader, skip and driver validation still apply. Existing dispatch waits remain for unknown pipelines. No synthetic entries are added to the history.
5. Check `selected_compute`, `matched_compute` and `selected_outside_history` in the listing message. Matching is distinct from successful creation. Confirm the menu hold completed normally, inspect same-key `compile` events before input is released, then check for later `pipeline_wait` events. Durations below 100 µs are filtered. Measure startup, full lap and ordinary intervals independently. Re-train on new scenes when the misses warrant the startup cost.

## Texture experiment

For a direct run, set switches on the child environment. For normal launcher play, use the [Extra field](../../launcher/LaunchPlan.cs). The launcher [clears inherited switches](../../launcher/ChildProcess.cs) before rebuilding the game environment. The fixed [benchmark preset](../../launcher/Benchmark.cs) replaces Extra on its private copy. Verify resolved settings in the log. Neither option requires a global environment change.

`VINT_MIP_READ_COMBINED=1` lets [streamed mip handles](../../crates/vint-gpu/src/texevents.rs#L603) rest in the same shader-read plus copy-source state as loaded handles. A previously populated source can [keep that state](../../crates/vint-gpu/src/host.rs#L9414) while supplying retained levels to a new texture. Writes still transition through COPY_DEST, and an earlier write in the batch still causes a flush. Copy regions, ordering, publication and descriptor remakes are preserved. Unset the flag to use the default state. See the [CPU span definitions](trace.md).

## Comparison protocol

On 13 December 2026 the local [flight](flight.md) configuration was unchanged at 45 m/s, 4,698.6 m, frozen noon, 35 s settle, maximum render 1712×960, direct feed, default copy routing, 60 target, frame generation off. Rust 1.100.0 release with bench instrumentation, executable SHA256 `a6b447eedbdf0523e577697abef97a41e68192735398f36d200d02f927299f96`. This measures the instrumented PC build.

The 56-key profile used earlier flights plus a training pass, SHA256 `b6bf8c725f9b45759975e3724cf4a3d1a911a7681f481e87a206e18fa70b95c2`. Each process used a fresh save copy. The dedicated cache copy began with 3,691 used keys. The test runner restored the same text metadata before each run, withholding just the 56 selected keys from ordinary usage to simulate another installation. The remaining 3,635 keys and the blobs were available. The driver and on-disk caches stay warm and can evolve. This tests prewarming coverage and cost on the same route. It cannot reproduce the original cold driver cost or predict coverage in other areas.

The first prewarm attempt slowed to roughly 12 FPS while stationary with long times inside ExecuteCommandLists. It was excluded and stopped. The launcher requested that the display remain awake only for the lifetime of subsequent trials. The cause of that slowdown is unknown. The two 56-key texture trials each revealed two additional slow compute keys in their streams. Adding them gave the 60-key profile, SHA256 `8c0af20523435cdbd9e0e687fa8adc6c594e4787c44158c68e60428d0c7548e6`. Its two test flights used the same 3,635-key history.

## Run results

| Trial | Keys | Texture change | Full FPS | FPS under 100 ms | p95 ms | p99 ms | Worst ms | Texture CPU ms/frame | Peak VRAM MiB |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| phase1A | 0 | Default | 26.90 | 26.90 | 54.26 | 66.20 | 79 | 5.05 | 9,984 |
| phase2B | 56 | Default | 25.45 | 25.49 | 57.63 | 70.84 | 129 | 5.94 | 10,071 |
| phase2C | 56 | Combined reads | 24.52 | 26.09 | 56.67 | 70.78 | 6,039 | 5.77 | 10,483 |
| phase2D | 56 | 1,536 MiB retained | 24.74 | 27.58 | 50.99 | 61.10 | 10,765 | 4.12 | 10,978 |
| phase3E | 60 | Default | 26.28 | 26.28 | 54.94 | 68.50 | 90 | 5.58 | 10,263 |
| phase3F | 60 | 1,536 MiB retained | 25.35 | 27.64 | 50.98 | 60.53 | 8,712 | 4.21 | 11,150 |
| phase4G | 63 | 1,536 MiB retained | 26.91 | 27.28 | 51.51 | 65.48 | 1,473 | 4.39 | 11,489 |

The diagnostic rate removes intervals ≥100 ms and their elapsed time. Include all intervals for the headline. Compare 20 equal route sectors, rejecting any with an interval ≥100 ms, reported dropped draws or indirect misses, or a difference in average draws greater than 15% of the lower value. The flight advances during stalls. In phase2D focus lag reached 425 m, so whole-lap workload dropped. The matched sectors and repeat matter more than that isolated FPS value.

**Prewarming.** The control made 50 of the 56 selected pipelines after startup and logged 66 wait spans on them during the route (multiple threads can wait together). The longest single wait on those keys was 20.87 ms with this warmed driver. Every 56-key run made all 56 before input and had zero measured waits on those keys. Two untrained keys in phase2C caused a 368 ms wait and a 5.99 s wait. Two more had 5.42 and 5.32 s waits in phase2D. The 60-key return run made all 60 before input and had no measured wait on them. Control launch to input was 20.40 s versus 9.89–16.84 s in B through E. Variable cache and host state prevent attributing startup speed or sustained FPS to the profile. The control itself had no multi-second hitch.

**Combined reads.** In C, transitions fell from 116.58 to 98.04 per frame versus B. Their CPU time changed from 0.120 to 0.098 ms. Six of eight matched sectors improved, median paired difference −0.73 ms (+0.43 FPS). This is within the variation between reference flights. Keep this switch experimental.

**Kept textures.** The [existing ceiling](../../crates/vint-gpu/src/mips.rs#L4154) is at most 512 MiB by default. `VINT_KEPT_MIPS_MB=1536` raises the ceiling and preserves [budget pressure trimming](../../crates/vint-gpu/src/mips.rs#L2908). From B to D, uploads fell from 482 to 284 regions per frame. Eight of nine matched sectors improved, with median paired changes −2.91 ms in mean interval, −6.17 ms in p95, +1.64 FPS and −0.86 ms in texture CPU time. Peak sampled VRAM increased 907 MiB. The larger cache aims to reduce the number of regions. Matching on that outcome would discard the effect under study.

The E/F repeat lowered uploaded regions from 457 to 289 per frame and copy-loop CPU time from 1.54 to 0.96 ms. Nine of twelve matched sectors improved. The paired median was −1.09 ms for mean frame time, −2.70 ms for p95, +0.62 FPS and −1.21 ms of texture CPU work. Frame p99 fell from 68.50 to 60.53 ms for the lap. Peak reported VRAM increased 887 MiB with a minimum of 2,230 MiB remaining in the reported budget. Larger-cache throttling or displacement on other cards is untested.

The profile prevented measured waits for all 60 selected keys in both runs, but F lost 8.71 s on an interval with 8.68 s of matching compute creation for three different keys. Whole-flight FPS fell in both larger-cache comparisons. The newly encountered keys cannot be attributed to the ceiling alone. Training and testing on the same route do not cover every future dispatch.

**Validation G.** The 63-key profile adds those three keys to the tested 60. SHA256 `1c4b0d8be376261c656a7ae657123cfabecd10e3034bdaa4d5ce110fe4814be9`. All 63 were created before input, with no later waits recorded for them. At line 6776 a previously unseen compute key starting `ea66594a0cc8d442` accounted for 1,423.19 ms of a 1,473.43 ms gap. Across 13 sectors matched to E, 12 improved with median paired difference −1.15 ms (+0.83 FPS). Both profile and ceiling changed from E. This is a validation of the combination only. Minimum reported budget headroom was 1,972 MiB.

## Where the CPU time goes

For E, the full texture envelope averaged 5.58 ms. The timed mip plan accounted for 1.95 ms. Inside it, 1.54 ms was spent recording 514 regions, 0.11 ms issuing barriers and 0.15 ms on lookups including creation. Outside the plan, setup took 0.05 ms, list close and execution 0.24 ms, publication 0.26 ms, clearing and retirement 0.04 ms and descriptor remakes 0.34 ms. Among its 132 intervals under 100 ms with at least 500 publications, the copy loop averaged 8.40 ms for 2,761 regions and the full envelope averaged 21.43 ms.

The remaining 2.71 ms includes 2.10 ms measured between the end of the last remake span and the end of its texture call, plus 0.55 ms in calls without a list. Trace [mirror processing](../../crates/vint-gpu/src/host.rs#L9713), clearing, deferred slot handling and time off CPU separately before changing ownership or visibility. The aggregate cannot assign that residual to any one call.

## Decision and limitations

Keep selective prewarming and the larger ceiling opt-in. The ceiling consistently reduced upload counts, CPU work and p95 interval in these comparisons, with a VRAM cost. The two single-variable pairs both ran default first. Confirmation needs reverse-order repetitions, independent scenes, long-run residency checks and image comparisons. Some buckets reported dropped draws or indirect misses in every scored flight except E. There were no trace losses, missed GPU marks or respawns in the scored flights. An initial visual spot check cannot establish image equivalence. Avoid extrapolating to other hardware. The local lab holds the per-frame traces, profiles and analysis. SHA256 of its 116-file digest manifest is `3db402c2f23b49941a4cd0978f931e4364971e584b6b588ec72b07b933e67ba3`.

## Narrow mesh and graphics prewarming

On a completed instrumented flight with `VINT_RENDER_AUDIT=1`, the [audit reader](../../tools/copy_profile.py) exports `pipeline.ready_50ms.compute` and `pipeline.ready_50ms.quad`. Each array contains distinct full pipeline keys from an in-lap wait of at least 50 ms that ended ready. Clipped intervals, zero keys, missing and unresolved states are excluded. These arrays use all events, independent of the top 20. Review them against frame stalls, the matching usage history and any driver exclusions. A slow ready call can include scheduling.

Save the selected compute and variant arrays separately as one key per line in private UTF-8 files. Merge only verified additions into any existing compute selection. Use `VINT_COMPUTE_PREWARM` and `VINT_QUAD_PREWARM` respectively. The [parser](../../crates/vint-gpu/src/pipeline/make.rs#L3431) limits each file to 65,536 bytes and 1,024 distinct 32-digit hexadecimal keys. Invalid input leaves the corresponding profile empty. The [variant lookup](../../crates/vint-gpu/src/pipeline/make.rs#L1532) matches the **mask variant** of an existing graphics record. The recorded parent or a shader hash cannot select that variant. There is no profile by default.

Check `selected_quads`, `matched_quads` and `quad_mask_variants`. The first two count selected and matching unique keys, the last counts queued variants across all enabled policies. For a selective trial set `VINT_PREWARM_SEEN_QUADS=0` and `VINT_QUAD_PREWARM_ALL=0`. Preserve identical [learned history](pipeline-counts.md) in both arms. Existing retention limits, shader availability, driver exclusions and waits still apply. Queued is distinct from ready. Preserve profile hashes, compare equivalent startup and flight populations, and unset the variables to restore the previous behaviour.
