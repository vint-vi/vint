---
id: "indoor"
title: "Indoor frame budget and performance trials"
kind: "observation"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["house","frame time","FPS","graphics","critical path","GPU","queue","idle","copy","lighting","indoor","1440p","4K"]
symbols: ["Host::copy_send","VINT_GRAPHICS_UPLOAD_KIB","VINT_LOCAL_UPLOAD_MIB","VINT_SPLIT_RECORDERS","VINT_PRIMARY_RECORDERS","VINT_HOUSE_WALK","VINT_HOUSE_REFERENCES","matched","profile_window","VINT_UPLOAD_SPANS","VINT_WAIT_SPIN_STARTUP_ONLY","VINT_SHADER_TUNE","VINT_RECORDER_SIBLINGS","VINT_TABLE_RECORDS","VINT_ROOT_SPANS","VINT_RT_RECORD_BATCH","VINT_FG_SCHEDULER","VINT_ALIAS_SHARE","VINT_ALIAS_PACK","VINT_MESH_PACK"]
---

# Indoor frame budget and performance trials

On 14 December 2026 we reset the comparison to the [indoor walk](walking.md). This campaign counted setup failures against its launch budget and profiled each promoted baseline. For current comparisons follow the linked runbook. Start with the raw score, then check the same metres and direction, the scene, work submitted, clocks and pacing. Never use a diagnostic capture as a clean speed result.

## Baseline 0

One warm Windows release build with the bench feature (8m, SHA-256 `789a552c74b39b873fa6e24fa404a85efa6dac6d5d4f2362a9d305c56eb9885a`) ran on an RX 9070 XT. A byte-identical `vint.exe` retained the driver cache identity. Each process used an independent copy of the same seed. The original and seed manifests were verified on both sides of the run. The input histories were reset before each launch. This is a trained, warm workload and driver caches can continue to learn.

- FSR 4.1.2 Quality at 1712×960 internal and 2560×1440 output, 2560×1440 display, 3840×2160 window swap chain. Frame generation off. No scaling or visual setting changes during comparisons.
- Eight recording workers, adaptive retained mips, fast descriptors, strict pipeline waits, asynchronous compute off. The [known catalog](pipeline-counts.md) contained 94,415 pipelines including 622 additional variants. All 69 selected compute keys matched. Both initial warm probes completed in under 1 ms per sample.
- Clean control of 479 intervals, 14.51 s, 14.84 m, 1.023 m/s. **32.98 FPS, 30.319 ms mean, 29.116 ms median, 34.092 ms p95, 49.056 ms p99, 318.021 ms maximum.** 6.47% over 33.33 ms. The mean needs to fall by **13.65 ms** for 60 FPS.
- The worst interval was near entry. There were 53 additional cached pipeline loads (20 graphics and 33 mesh) near the pause, no reported blob misses. Coincidence alone cannot establish a cause. Removing the single worst interval would give 33.65 FPS. The primary score retains it.
- The [matched sections](../../tools/house_match.py) divide 6.30 m each way into four equal lengths per direction, interpolating crossing times from tracking. The reference includes 378 intervals over those 12.60 m at 33.89 FPS (29.51 ms). This secondary measure excludes the entry and reversal by position in every run. It helps check sustained movement across slight differences in starting pose. It cannot remove a change in camera angle, clock speed or rendering load.

**Image settings.** All 17 scored runs through profile 4 had a byte-identical `settings.ini`. The initial VINT preset already disabled motion blur, used the composite shader replacement that suppresses vignette, and set sharpening to 0.2. Saved TAA was `default`. The reset briefly selected zero and restored the observed title value of 2. See [picture controls](effects.md). The environment forces frame generation off over the saved 2× preference. The logs confirmed the effective overrides, including the initial application of motion blur off. None of these settings changed for a speed trial. This is a comparison against the starting VINT image. Do not assume identical rendering to the Xbox or to an unmodified shader set. Investigate changes to effect controls separately from this study.

## Profile 0

The separate [GPU trace](gpupasses.md) covered 451 presents in 13.37 s (29.63 ms mean), 108,464 graphics lists and 3,040 copy lists. No missing sends or observed missed rendering commands. Clock calibration p99 was 14.5 µs on graphics and 12 µs on copy. The profiled walk started about 0.64 m farther down the room. It had 8,477 draws per frame versus 8,724 for the reference and a higher mean GPU clock. Use these non-overlapping graphics timeline intervals for ranking. Boundary effects account for a small difference from the present mean.

| Timeline interval | ms/present | Interpretation |
|---|---:|---|
| Graphics lists | 19.507 | Includes 0.079 for the timestamp readback probe. |
| Waiting for a submission | 4.434 | 4.142 followed a readback list. The preceding list label alone does not identify the cause. |
| Gaps associated with copy waits | 4.246 | 2.074 marked copy, 1.243 before, 0.923 after and 0.005 between. Part of the gap can be producer delay. |
| Between lists within a submission | 1.019 | Includes uninstrumented work and scheduling. |
| Other gaps | 0.437 | No confirmed dependency. |

The [calibrated idle measurement](idle.md) was 4.374 ms. Its overlap with the submission gaps includes 1.721 ms at a final recorder, 1.292 ms after the prefix, 1.101 ms elsewhere in the prefix and 0.261 ms outside those waits. Of the recorder time, 1.258 ms maps to phase 78 and 0.305 ms to phase 67. Fifteen milliseconds in worker joins coincide with other work. Only 1.983 ms of that intersects observed idle.

The 19.507 ms includes 8.695 ms of dispatches, 7.976 ms of draws and the remaining layer, title and probe work. By phase the largest are lighting (6.177 ms), post effects (1.590), water (1.537), phase 67 (0.997) and phase 78 (0.962). The largest individual compute group contributes 0.602 ms. Acceleration structure builds (0.833), FSR (0.626) and title barriers (0.496) are labels within the work above. Never add the program, phase, CPU and queue views together.

## Initial priorities by plausible return

1. **Queue handoffs.** The [copy timestamps](copy.md) show 2.167 ms of transfer execution with only 0.002 ms overlapping graphics. Up to 2.17 ms around the marked copies warrants investigation. Measure the net change, since a faster submit can also expose another wait. Keep all dependencies.
2. **Transfer cost.** The system upload arena received 25.47 MB per frame across 81.54 writes. Its CPU writes took 3.426 ms, with only about 0.52 ms in unsent gaps. Test staging locality independently of queue policy. Account for slower CPU writes, memory pressure and source lifetime.
3. **Graphics work.** Even perfect removal of gaps leaves more than 16.67 ms at the measured costs. Focus on common work across lighting programs, redundant transitions and overlap safe under the title's dependencies. A single 0.602 ms program cannot deliver a large gain. Keep precision, rays, draw count, shading and output quality.
4. **Recorder tail and submission readiness.** Determine why phase 78 finishes last, then reduce the work delaying it. The measured recorder contribution is an upper bound on recovery. Trace remaining post-prefix submission delay separately.
5. **Texture, descriptors and pipeline first use.** CPU texture work took 0.698 ms including 0.376 ms in descriptors. Lock time was 0.003 ms. Cache retention was about 93% with no evictions. Pipeline activity overlapped about 0.098 ms of idle. Investigate any repeated hitches separately from sustained throughput.

## Baseline 1 from routing eligible object uploads

The [whole-batch policy](../../crates/vint-gpu/src/host/copy_route.rs) used `VINT_GRAPHICS_UPLOAD_KIB=16384` only. The largest of 2,851 observed object batches was 12.89 MiB after pruning. The 16 MiB threshold uses original bytes. Geometry, heaps, mixed and pending work retain their previous ordering. The device replay checked 16 snapshots totalling 64 MiB against reference bytes, with 20 copy signals.

| Trial | Intervals | FPS | Matched FPS | p50 / p95 / p99 ms | Worst ms | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| Reference | 479 | 32.98 | 33.89 | 29.12 / 34.09 / 49.06 | 318.02 | 6.47% |
| Routing 1 | 469 | 34.55 | 34.56 | 28.70 / 32.10 / 34.31 | 46.20 | 2.13% |
| Routing 2 | — | — | — | — | — | Stuck at chair after start. Slot consumed. |
| Routing 3 | 481 | 34.38 | 34.39 | 28.76 / 32.30 / 36.36 | 86.24 | 3.12% |

Promote the two valid runs as the **working indoor baseline** (median run FPS 34.47, matched 34.47). Both improved full and matched means, medians and p95, with zero flagged telemetry buckets and intact room detail at both endpoints. This is a local choice. The estimate is limited by one control. The starting angle differed, particularly after manual alignment on trial 3. Mean draw counts were 8,454 and 8,542, with GPU clocks at 3,048 and 3,071 MHz versus 3,027 MHz in the reference. Outbound matched means went from 30.45 to 29.22 and 29.39 ms. The return went from 28.63 to 28.65 and 28.76 ms. The gain is concentrated on the outward leg. Keep the full 1.48 FPS difference separate from the more conservative 0.58 FPS matched difference.

## Profile 1

The new profile had 465 presents and 465 FSR calls at the same dimensions with zero generated frames and zero missed commands. It delivered 114,748 graphics lists with no missing sends. It diverted 2,742 batches. Relative to profile 0, gaps immediately following copy waits fell from 4.246 to 0.333 ms and direct copy lists took 1.923 ms. Graphics coverage rose to 21.775 ms. Gaps before the next send rose to 5.316 ms, within-submit gaps were 1.023 ms and other gaps were 1.685 ms. Calibrated idle rose to 5.214 ms. This explains why saving queue waits has a much smaller effect on FPS. The heavily instrumented walk averaged 30.14 ms against 29.63 in profile 0. Its timings do not establish a throughput gain.

- First test local staging for the 25.79 MB of system uploads per present. CPU staging took 3.544 ms, concurrent with other work. Direct copy cost provides a GPU opportunity, though faster DMA can expose additional waits.
- Check recorder readiness. Of the idle time, 2.306 ms falls at the final recorder (1.330 ms phase 78 and 0.715 ms phase 67). Another 1.404 ms is elsewhere in the prefix and 1.244 ms after it. Keep the 3.058 ms of worker joins during idle within these intervals.
- Lighting remained the largest rendering phase at 6.226 ms. Texture work measured 0.730 ms CPU. Check common operations across shaders before optimising individual kernels.

The [clock fit](../../tools/gpu_profile.py) now interpolates in elapsed microseconds before adding the epoch. Double rounding had inverted one four-tick list by 0.25 µs about 41 s before the measured walk. Replaying both original traces with the corrected reader resolved that inversion with less than 0.001 ms change per reported interval class. The original records and primary scores were unchanged.

## Baseline 2 from mapped upload sources

Keep routing unchanged. The only new variable is `VINT_LOCAL_UPLOAD_MIB=128`. On this card the [allocator](../../crates/vint-gpu/src/staging/local.rs) allocated 96 MiB in each trial. It falls back to system staging on unsupported hardware or under memory pressure. It still transfers into the original destinations under the same fences. The same replay verified all 64 MiB using a GPU upload source.

| Trial | Intervals | FPS | Matched FPS | p50 / p95 / p99 ms | Worst ms | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| Local 1 | 505 | 35.83 | 35.88 | 27.54 / 31.51 / 34.79 | 76.21 | 1.98% |
| Local 2 | 473 | 34.86 | 34.92 | 28.48 / 31.80 / 33.24 | 51.20 | 1.06% |
| Local 3 | 486 | 35.49 | 35.62 | 27.90 / 31.69 / 34.24 | 75.05 | 1.44% |

All three clean trials were faster than both valid routing runs over both populations. Draw counts were 8,539, 8,513 and 8,699, with lower mean GPU clocks of 3,004, 2,919 and 2,957 MHz. No flagged buckets or visible lost room features at either endpoint. **Promote 35.49 FPS, 28.175 ms per frame, matched 35.62 FPS.** Median FPS improved by 1.03 over baseline 1 and 2.51 over the original control. The matched deltas are 1.15 and 1.74 FPS. The 60 FPS target still requires 11.51 ms.

For regular play the launcher now accepts the two [approved variables](../../release/launch-variables.txt) through Extra. Use `VINT_COPY_ON_GRAPHICS=0;VINT_GRAPHICS_UPLOAD_KIB=16384;VINT_LOCAL_UPLOAD_MIB=128` to select these two changes on this host. The fixed launcher benchmark has its own Native AA preset. It does not reproduce this scripted Quality comparison. Since 2026.12.14.2 use explicit zeros for both VINT variables to restore the earlier routing and staging.

## Profile 2

A separate 468-present profile confirmed 468 FSR evaluations at the same quality, no generated frames, no missed commands and no missing graphics sends. All 25.48 MB of measured staging per frame used local memory. Writes took 3.467 ms CPU of which 0.780 overlapped unsent intervals. 2,708 object batches went through graphics. Their graphics operations fell from 1.923 ms to 0.067 ms. The total profile averaged 29.62 ms.

| Timeline interval | ms/present |
|---|---:|
| Graphics coverage | 20.300 |
| Before the next submission | 6.109 |
| Other gaps | 1.991 |
| Within a submission | 1.033 |
| Copy wait gaps | 0.179 |

The GPU clock estimated 6.015 ms idle. About 3.985 ms coincided with task joins, including 2.513 ms at site 7 and 1.005 ms at site 6. There were at least five open recorder windows during 3.796 ms of the join overlap. Site 7 reported no queued work with sleeping workers at entry. Simply waking sleepers has little direct support. The final recorder accounted for 2.327 ms, with phase 67 at 1.197 and phase 78 at 0.884 after exclusions. Another 1.955 ms fell elsewhere in the prefix, 1.405 after the prefix and 0.328 outside unsent intervals.

The next priorities are interference between job and recording workers, common CPU work across rendering callbacks, and repeated GPU work in lighting (6.508 ms), post effects (1.605 ms) and water (1.587 ms). Advancing just the final worker by 20% of its callback time with other milestones fixed covers at most about 0.825 ms of the observed gaps. Table construction costs alone cover 0.464 ms in the same model. Avoid extrapolating these estimates into an FPS promise.

## Baseline 3 from separating CPU workers

The Ryzen 9 5950X has two L3 groups each covering eight physical cores. The original placement left all 32 logical processors available to the scheduler. With `VINT_SPLIT_RECORDERS=1`, the [placement policy](../../crates/vint-hle/src/modules/placement/domains.rs) assigns title requests confined to virtual processors 0–7 to the first group, and those within 8–12 to the other group. This preserves the distinction between jobs and recording while giving eight recorders a complete eight-core group. Both mappings were confirmed on every launch. No process-wide mask, priority or global power policy changed.

The bench build changed to 8n (SHA-256 `368724404569089bff51d2be036acbd2f4e7cbd51aa07173b386255d3c0c64aa`). The only runtime source change was this placement experiment. One test-only change extended the copy replay. Both stages used identical support files including FSR DLLs. A different executable can still affect code placement or the driver. GPU clocks rose by roughly 150 MHz and this is an additional limitation on attribution.

| Trial | Intervals | FPS | Matched FPS | p50 / p95 / p99 ms | Worst ms | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| Split 1 | 532 | 37.13 | 37.11 | 26.63 / 30.41 / 33.21 | 44.17 | 0.94% |
| Split 2 | 507 | 36.68 | 36.89 | 27.00 / 30.75 / 33.73 | 45.71 | 1.38% |
| Split 3 | 519 | 37.24 | 37.28 | 26.64 / 30.12 / 32.77 | 49.34 | 0.77% |

All three beat every baseline 2 run. The 8,483–8,561 draw range was close to the earlier 8,513–8,699. No flagged buckets or obvious loss of endpoint detail. The median idle estimate fell from 5.69 to 4.55 ms. **Promote 37.13 FPS, 26.934 ms per frame, matched 37.11 FPS.** The difference versus baseline 0 is 4.15 FPS over the entire walk and 3.23 FPS over fixed sections. Remaining time to recover is 10.27 ms.

This trial used an opt-in policy for hosts with two equal, disjoint, unrestricted eight-core L3 groups, uniform core class and equal hardware threads per core. It defers to other placement policies and unsupported topologies. The launcher accepts `VINT_SPLIT_RECORDERS=1` through Extra. Use `VINT_SPLIT_RECORDERS=0` to restore baseline 2 scheduling. Keep the other two variables fixed.

## Profile 3

The isolated diagnostic walk began after correcting the approach to the chair with normal controller input and settling again. It covered 14.39 m at 1.05 m/s with 474 presents (28.905 ms per interval). The longer setup was excluded. All 475 audited FSR calls used Quality at the original dimensions, with consecutive frame IDs and generation off. These counters have different boundaries. The last FSR call fell 4.39 ms before the stop, after the last counted present. There were no missed commands or missing graphics submissions. The 116,971 graphics lists had a p99 calibration residual of 9.75 µs.

| Graphics timeline | ms/present |
|---|---:|
| Graphics coverage | 20.317 |
| Unsent | 5.086 |
| Between submissions with no marked wait | 2.291 |
| Within a submission | 1.043 |
| Associated with copy waits | 0.202 |

Clock idle was 5.021 ms, with 1.980 at a final recorder, 1.389 earlier in the submit path, 1.325 after the prefix and 0.326 outside unsent gaps. The 3.100 ms concurrent with worker joins is part of this. The remaining timeline gaps may include other GPU or driver work. A marker before the gap does not identify its cause. Graphics coverage alone exceeds 16.67 ms.

1. **Recording and readiness.** Cross-domain reset/close endpoint pairs in phases 67 and 78 fell from 155/460 and 111/468 to 0/467 and 0/474 among eligible peer windows. The last recorder's overlap with idle fell from 1.197 to 0.475 ms in phase 67 and rose from 0.884 to 1.357 ms in phase 78. The latter often opened late, with median 3.416 ms in that final window and only 0.513 ms measured callbacks. The [idle model](../../tools/idle_budget.py) puts a hypothetical 20% cut to all callback work at 0.455 ms of exposed savings. A narrower intervention can help less.
2. **Physical cores.** For full recording windows over 500 µs with matching endpoint CPU numbers, compare at least 25% overlapping a sibling's window against zero observed overlap. Median duration was 10.08 versus 7.98 ms for phase 67, 8.47 versus 6.44 for phase 76 and 4.29 versus 3.33 for phase 78. This is a proxy for resource sharing. Endpoint equality cannot prove continuous execution or equal workloads. Test a single hardware thread per recording core with `VINT_PRIMARY_RECORDERS=1` in bench build 8o. The existing split must be enabled. This retains the first set bit from each physical core mask without assuming adjacent processor numbers.
3. **Graphics work.** Dispatches took 8.886 ms and draws 8.322. Lighting covered 6.406, post effects 1.613, water 1.545. The largest individual compute group was 0.612. Investigate work shared between many programs, plus execution and waits between queue submissions. Preserve render order, draw count, ray tracing and shading precision.
4. **Other software.** CPU writes to local staging averaged 25.78 MB over 81.84 writes, 3.751 ms. Of 2.276 ms total updating the indexed buffer heap, only 0.003 ms directly intersected final-peer idle. Texture preparation cost 0.711 ms CPU including 0.380 ms descriptors. Keep load, overlap and net frame benefit separate.

## Baseline 4 for sustained throughput

The new variable was `VINT_PRIMARY_RECORDERS=1` on top of baseline 3. The [recording pool](../../crates/vint-hle/src/modules/placement/domains.rs) retained one logical processor per physical core, allowing the scheduler to balance within the pool. This only constrains the title's explicit requests on the recorder mask. It neither parks cores nor disables SMT globally. Eight workers could run on 16, 18, 20, 22, 24, 26, 28 and 30. Job requests still used 0–15. All six placement records across the three launches matched. The bench build was 8o, SHA-256 `04f6e9fe8c1e6f4b591c3285af4936c74b25db70819b20e950bc5de5128cca2b`. Only CPU placement source changed in the runtime between 8n and 8o. Support files were identical. The doorway needed controller corrections before some walks. Timing and path scoring were unchanged.

| Trial | Intervals | FPS | Matched FPS | p50 / p95 / p99 ms | Worst ms | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| One per core 1 | 542 | 39.18 | 39.57 | 25.17 / 28.97 / 35.25 | 83.72 | 1.11% |
| One per core 2 | 529 | 38.82 | 38.94 | 25.44 / 30.12 / 37.01 | 47.84 | 1.70% |
| One per core 3 | 529 | 39.21 | 39.22 | 25.31 / 29.04 / 33.39 | 42.57 | 1.13% |

**Promote the sustained FPS result of 39.18 FPS, 25.526 ms per interval and 39.22 FPS on matched positions.** Each full and matched rate beat the best of baseline 3 despite lower GPU clocks (3,036–3,083 MHz versus 3,109–3,138). The draw range was 8,454–8,595 versus 8,483–8,561. All checks for flagged buckets passed. Room geometry, highlights, shadows and HUD remained present at the endpoints. The median idle estimate fell from 4.55 to 4.14 ms. Compared with the original walk the gains are 6.19 FPS overall and 5.34 FPS matched. The remaining frame time above target is 8.86 ms.

**Pacing caveat.** Across the three runs in each set, frames over 30 ms fell from 103/1,558 (6.61%) to 68/1,600 (4.25%). Frames over 33.33 ms rose from 16/1,558 (1.03%) to 21/1,600 (1.31%). The pooled p99 rose from 33.44 to 34.97 ms, distinct from the median per-run p99. The 83.72 ms entry frame at 0.64 s in trial 1 did not recur. There were 98 additional cached pipeline loads between log samples around that section, with no rejected blobs. Their precise overlap is unknown. Each of the six walks in baselines 3–4 had one interval over 40 ms within the second outbound section at 2.80–3.41 s, with 4.26–7.90 ms in the CPU texture submission field. Investigate this shared event. The runtime now defaults to the throughput choice. Set `VINT_PRIMARY_RECORDERS=0` to restore baseline 3, which had tighter tails here.

## Profile 4

The 522-present indoor trace had 522 distinct FSR evaluations at the original dimensions. No generated frames, missed commands, missing graphics submissions or clock inversions above 50 µs. The GPU profile covered 128,296 graphics lists. Its timing of 26.94 ms per interval includes instrumentation.

| Graphics timeline | ms/present |
|---|---:|
| Graphics coverage | 20.105 |
| Unsent | 4.086 |
| Between submissions without a marked wait | 1.528 |
| Within a submission | 1.005 |
| Associated with copy waits | 0.222 |

There were 4.017 ms of idle, including 1.929 ms at the last recorder, 1.069 ms elsewhere in the prefix, 0.849 ms after it and 0.170 ms outside unsent intervals. Of the late recording time 0.855 ms was in phase 67, 0.425 in 78 and 0.421 in 76. The task join overlap was 2.115 ms. Direct staging accounted for 24.26 MB per interval over 80.73 writes taking 3.030 ms CPU. There were 2,627 graphics upload batches. Texture work averaged 0.653 ms. Retained mip hits were 93.57% without any evictions.

1. **Recorder scheduling.** All eight workers used all eight allowed logical processors over the capture. No overlapping sibling windows were observed for these workers. About 1.206 ms of idle coincided with a final recorder whose processor changed between reset and close. The median phase 67 peer window took 7.62 ms with stable endpoints and 11.19 ms when they differed, with 3,391 and 2,311 thread cycles per µs respectively. A scheduling interruption can cause both a longer window and migration. Test one placement per worker within the existing pool (`VINT_FIXED_RECORDERS=1` in 8p). Compare the tails as well as FPS.
2. **Queue boundaries.** Of 1.528 ms in graphics gaps without a marked wait, 1.025 ms occurred with the next send marked at least 1 ms before the gap began. About 0.520 ms of the total followed direct upload lists and 0.451 ms preceded them. Do not sum these labels. Check the effect of queue choice with mapped local staging now active. Upload costs and time left to mask the gap have both changed since the first experiment.
3. **Graphics work.** Dispatches cost 8.937 ms and draws 8.133 ms. Lighting took 6.292 ms, water 1.623 and post effects 1.618. The acceleration structure builds occupied 0.933 ms. The largest compute label took 0.615 ms. The 16.67 ms target requires a reduction across several areas. Retain full-quality shading.

### The second outbound section

All five diagnostic walks had a 43–56 ms interval in this section. Each coincided with 47.86–55.89 MB of reads entering [mip detiling](../../crates/vint-gpu/src/mips.rs#L2211). The enclosing scope also creates texture resources and obtains upload memory. Its union across threads intersected idle for 7.93–14.44 ms of those intervals. Only two of the five saw pipeline waits at the same time. The [frame counter](../../crates/vint-gpu/src/perflog.rs) measures completed CPU texture submission work, not the full stream. In profile 4 the slow interval was 52.365 ms with 18.160 ms idle. Detiling overlapped 10.514 ms of idle. Texture submission overlapped 3.355 ms, of which 2.974 ms was planning and placing mips. These intersections may coincide. Measure the separate workers, actual byte conversion, resource creation and lock waits before attributing the spike to one operation.

Across the entire fourth profile, the detile union was 0.250 ms per interval and intersected idle for only 0.042 ms. Decompression covered 3.930 ms across workers and intersected idle for 0.833 ms. Texture work intersected 0.141 ms and pipeline waits 0.00025 ms. The spike and sustained throughput call for different interventions.

## Fixed worker assignment

One CPU policy was tested over the three reserved launches. The first implementation (8p) saw 14 different threads asking for the recorder placement. Assigning cores by request order could not reliably select the eight actual recorders. The identity check failed before the first scored frame. No walk started. Count the launch, keep its reservation and log, and correct only the implementation. The repaired build (8q, SHA-256 `1f84b8daf674181417cc91a03bf289631f03a4a78d3df9f37cbde40de5d10f87`) required observing the thread resetting a graphics command list and verifying that it already used the exact recorder pool. Jobs retained all of 0–15. Select one distinct processor per worker for the lifetime of the process. No priority changes.

| Launch | Intervals | FPS | Matched FPS | p50 / p95 / p99 ms | Worst ms | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| Assignment 1 | — | — | — | — | — | Failed thread identity check before timing. |
| Assignment 2 | 533 | 38.73 | 38.78 | 25.46 / 30.01 / 36.04 | 53.16 | 2.44% |
| Assignment 3 | 528 | 38.46 | 38.53 | 25.62 / 31.86 / 39.28 | 69.68 | 3.98% |

**Reject fixed assignment.** Both scored runs had eight distinct recording assignments. Both missed baseline 4 on whole and matched throughput, median and p95. About 4.14 ms of idle remained. GPU clocks averaged 2,954 MHz and 2,930 MHz, so the difference cannot be attributed solely to CPU placement. The experiment was removed after archiving its source and results. Keep the shared eight-processor pool and the same baseline.

## Rechecking copy routing with local staging

Baseline 4 used a 16,384 KiB threshold for routing eligible objects to graphics. In build 8o, changing only `VINT_GRAPHICS_UPLOAD_KIB` to 0 restored the copy queue for these objects. Both walks used mapped staging, the split CPU groups, one recorder processor per physical core and `VINT_COPY_ON_GRAPHICS=0`. The normal copy recording and execution counters were active. No additional graphics override was present.

| Launch | Intervals | FPS | Matched FPS | p50 / p95 / p99 ms | Worst ms | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| Copy queue 1 | 537 | 39.09 | 39.17 | 25.32 / 28.75 / 33.25 | 51.74 | 0.93% |
| Copy queue 2 | 535 | 38.26 | 38.12 | 25.65 / 30.30 / 36.84 | 81.19 | 1.87% |

**Retain baseline 4.** The idle counter fell from a median 4.14 ms to 3.56 and 3.97 ms. Neither full nor matched throughput beat the baseline median on either launch, and the first p95 improvement did not repeat. GPU clocks averaged 3,067 and 3,094 MHz and draws averaged 8,481 and 8,596. The second camera entered a little farther left. Its matched result also fell. A third launch cannot establish two wins within budget. Keep the routing threshold when using the local arena on this system. An isolated idle counter can fall when waiting moves to another queue.

## Reproduce the measured performance options

Use a warm, isolated [indoor run](walking.md) on this two-domain CPU and mapped-upload capable GPU. For the four accepted changes, the [launcher extra variables](../../release/launch-variables.txt) accept this line. Since 2026.12.14.2 the [runner routing policy](../../crates/vint-gpu/src/host/copy_route.rs#L37), [staging cap](../../crates/vint-gpu/src/staging/local.rs#L15) and [CPU placement](../../crates/vint-hle/src/modules/placement/domains.rs#L185) default to these values. The [desktop plan](../../launcher/LaunchPlan.cs) applies them before advanced switches. Use explicit zeros for all four VINT controls to reconstruct baseline 0. Preserve the original image, texture, compute, cache and worker settings for comparisons. Earlier trials in this article describe defaults at measurement time.

```text
VINT_COPY_ON_GRAPHICS=0;VINT_GRAPHICS_UPLOAD_KIB=16384;VINT_LOCAL_UPLOAD_MIB=128;VINT_SPLIT_RECORDERS=1;VINT_PRIMARY_RECORDERS=1
```

Select 2560×1440, FSR 4.1 Quality, no frame generation and the same image settings as the original control. Check the output and render dimensions in the startup log. The [launcher benchmark preset](walking.md) and a new installed copy can have different settings or cold caches. Verify the log shows the two processor masks, 16,777,216-byte object threshold with the piece threshold at zero, supported local staging and actual arena allocations. Check adaptive retention, strict pipeline waits and eight recording workers. A different CPU layout or missing GPU upload support can leave a requested change inactive.

For a comparison with these measurements, the following additional controls were held constant across the study. Keep the starting shader set and warm history. This line describes the experiment, and has no effect on the save isolation needed to run it.

```text
VINT_FRAME_GENERATION=off;VINT_KEPT_MIPS_ADAPTIVE=1;VINT_SUBRENDER_WORKERS=8;VINT_ASYNC_COMPUTE=0;VINT_DESCRIPTOR_FAST=1;VINT_PIPELINE_SMOOTH=0;VINT_MIP_READ_COMBINED=0;VINT_RT_FAST_TRACE=1;VINT_FEED_DIRECT=1;VINT_SHADER_OPT=200959;VINT_TITLE_PRIO_CLAMP=1;VINT_ALIAS_SHARE=0;VINT_MESH_WAVE32=1;VINT_MEMORY_ORPHANS=1;VINT_WAIT_SPIN_US=50;VINT_JOIN_WAKE=1;VINT_DSTORAGE_WORKERS=8;VINT_LAZY_COMPUTE=0
```

When comparing a subsequent candidate, leave every other variable unchanged. The [bench feature](capture.md) supplies the measurement commands. No production launcher should point at benchmark outputs or the original save directory for an experiment.

## Matched sections from the original control to baseline 4

In each of the three retained runs, all eight [fixed-distance sections](../../tools/house_match.py#L29) had shorter mean intervals than their corresponding section in the original walk. Taking the median of the three results in each section, the reduction ranged from 3.04 to 6.50 ms. This comparison excludes the big entry hitch from the original control by position. The sections share a launch, so they are correlated observations.

Give each section the same weight, first within each run. The three runs saw 2.20%, 0.90% and 2.74% fewer draws than the original. Average GPU frequencies were 3.02%, 0.75% and 1.15% higher. Draws come from one-second reports weighted by estimated presents within the section. Clock samples come from half-second device polling. These differences, the camera and a single starting control limit causal attribution. No FPS was adjusted for these differences.

## Profile-guided compilation

Across 311 matched exposed recording windows the median delay relative to a comparable unexposed window was 1.275 ms. The median difference in callback count was two. The profile 4 [sensitivity calculation](../../tools/record_budget.py) intersects idle with a hypothetical 20% cut to one component at a time. It gives 0.669 ms per interval for all state callbacks, 0.413 for stage tables, 0.195 for table building and 0.017 for state locks. These nested estimates motivated a compiler experiment affecting the full CPU path.

Count one instrumented training launch (8r) and at most two scoring launches (8s) against the same limit. Use the exact 8o Rust sources, locked dependencies, the release bench feature, explicit `x86_64-pc-windows-msvc` and LLVM 23.1.5 for both phases. Add `-Cprofile-generate` through target Rust flags in a private source copy. Only in this training copy, reset counters when the [tracker](../../crates/vint-hle/src/benchfly.rs#L454) sees the start marker and write them at the after marker, before the second reference. This samples about 14.28 seconds including a short settle at the finish. The controller traversed 14.01 m with a maximum 0.22 m cross-track deviation. The training run is excluded from FPS scores.

Merge only that process's raw data with `llvm-profdata merge` and use `-Cprofile-use` after restoring the unmodified controller in the same source directory. The training file recorded activity in 2,774 of 21,012 instrumented functions. Profile counts measure execution frequency. Keep the model with private build evidence. Do not distribute it with a release.

The uninstrumented binary (8s, SHA-256 `4e1114a66cc81fab17c8c2ac63b7471c37b70026ad7f7e643ab9cc9c689122ea`) used exactly the archived 8o source files, external runtime and shader replacements. The compiler rejected changed control flow for the instrumented walking function after it was restored. This was the only reported profile mismatch. The scoring runs made no raw compiler profiles. Both used identical cache inputs.

| Slot | Intervals | FPS | Matched FPS | p50 / p95 / p99 ms | Worst ms | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| Training | — | — | — | — | — | Excluded |
| Guided 2 | 559 | 40.13 | 40.26 | 24.62 / 28.03 / 30.08 | 43.01 | 0.54% |
| Guided 3 | 537 | 39.67 | 39.68 | 24.68 / 29.93 / 35.04 | 41.63 | 1.49% |

**Repeatable throughput gain, no formal promotion.** The two clean results beat all three baseline 4 walks on whole and matched FPS. Medians were 39.90 FPS (25.065 ms) and 39.97 matched. Whole p95 improved from 29.038 to 28.981 ms. The two matched p95s were 27.964 and 29.960 ms. Their median was 28.962 ms against 28.941. That 0.021 ms difference is too small to establish a meaningful regression but misses the preselected strict requirement for both p95s. The full budget is spent. Keep the model as an experimental build and retain baseline 4 for subsequent comparisons.

Idle fell to 3.61 and 3.74 ms. The first loop was faster in seven of eight matched sections and the second in six. Compared to the median control per section, the respective mean clock differences were +1.50% and +0.69% and draw differences +0.28% and −0.45%. The slowest interval in each run coincided with the second outbound section. Further assessment of this build should use an independent holdout and a pacing tolerance chosen before collecting any new data.

## Offline check of half precision conversion

The [optional widening path](../../crates/vint-shader/src/emit/shader.rs#L446) lets the host compiler see native half values by using a floating point extension for the half-to-float conversion. An offline replay reproduced the measured DXIL exactly for 20 compute programs without replacements from an earlier capture. The [AMD mask](../../crates/vint-shader/src/emit/mod.rs#L350) cleared bit 4096 in both arms. Adding bit 32768 alone changed 13 containers while keeping translation metadata unchanged.

Compile those 13 with the installed driver through Radeon GPU Analyzer and compare the same root signatures. Associate costs from baseline 4 by the original program ID. Five produced identical ISA and covered 1.413 ms per profile interval, including the largest compute label. The other eight covered 0.880 ms combined, with one absent from the indoor profile. The largest changed label had 6,371 static instructions instead of 6,373 and the same hardware register allocation. None of the eight reduced the allocation or scratch requirement. One increased the reported allocation from 168 to 180 vector registers.

There is little evidence here for a broad improvement. Static instructions do not predict executed work. This sample excludes uncaptured programs, replacements and graphics shaders. Keep the setting unchanged and preserve the warm cache. No variant ran in the game and no score or visual conclusion follows from this check.

## What could close the remaining gap

The clean gap to 60 FPS is 8.86 ms. Separately, the instrumented profile has 20.105 ms of graphics coverage. Even removing every gap from that particular trace leaves 3.438 ms above 16.667 ms. These two measures have different overhead. This is a bound on queue-only changes at the recorded work cost, not a hardware limit.

Group the [GPU detail](../../tools/gpu_profile.py#L299) by program within phase, then sum across phases only for whole-stage totals. Ranges cover the original and each of the four promoted profiles. Draw groups include rasterisation and pixel work. Counts are labels and can include multiple stages or variants.

| Area | Profile 4 ms | Range across five profiles, ms | What a 10% cut in this area would save in profile 4, ms |
|---|---:|---:|---:|
| All compute dispatches | 8.937 | 8.695–9.095 | 0.894 |
| Lighting dispatches within that total | 4.841 | 4.733–5.011 | 0.484 |
| Draws using mesh pipelines | 6.223 | 6.082–6.376 | 0.622 |
| Draws using vertex pipelines | 1.910 | 1.894–1.961 | 0.191 |

These are sensitivity estimates before overlap changes. The ten heaviest of 871 compute labels accounted for 2.730 ms. Within lighting, the ten heaviest of 503 compute labels took 2.311 ms. The ten heaviest of 396 mesh draw labels took 1.908 ms. A common change covering many programs has more scope than a shader-specific rewrite. Never count the lighting row twice or attribute a draw's entire cost to the mesh stage.

1. Prioritise common translated compute work. Compare driver code and runtime counters on the same inputs for memory operations, register pressure, scratch traffic and occupancy. Require the same output, including edge cases. Measure with the normal compiler and a controlled shader cache before asking for another walk.
2. Separate mesh-stage cost from pixel shading and rasterisation on the 6.223 ms draw population. Use identical geometry, coverage and material work. Do not assume changing mesh wave size would affect all of it.
3. On the CPU side, prioritise final command readiness over lock tuning. Use the 0.669 ms callback sensitivity above alongside the observed 4.017 ms of idle. A command may execute earlier only with proof that the list is complete, descriptors are stable and every predecessor and visibility requirement is satisfied. Check the second outbound section independently of the throughput score.

## 25 December translator and binding trials

Reviewed at `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with working changes. Each release bench executable was named `vint.exe`. These builds also contained concurrent changes to the host and launcher. Use comparisons within the same build to attribute a difference to an option. The [shader coverage article](shader-translation.md) explains the translation, replacement and driver checks. The [worker notes](idle.md) describe the separate index experiment.

Used the [indoor walk](walking.md) with one isolated save copy per launch, the same eight history files and a shared private derived cache. The original save and seed digests were unchanged. Series X guest, RX 9070 XT, FSR 4.1 Quality (1712×960 into 2560×1440), adaptive mip caching on, frame generation off, 60 FPS cap, 86 local shader replacements. Eight recording workers with split domains and primary threads, pipelined picks, asynchronous compute off, mesh wave32 and exact counts, heap first lane on, shader mask 200959 unless stated. Graphics object upload limit 16,384 KiB, local upload staging limit 128 MiB. Separate diagnostic profiles enabled CPU, GPU, producer and submission timing. Scores used none of those four. Warm-ups could allow a 600 s render-phase hold.

### Builds and populations

| Build | SHA-256 of vint.exe | Purpose |
|---|---|---|
| Control | `af1422576c877414f3d65735252a60728608f10f2b6bda85bb9d0ed9f7c3fcce` | Starting tree |
| 1 | `cf6095682a8b3b23665c40b21a90b0097f30db6b3e2eaeb8907e2acd5aa48e95` | Global compute table experiment |
| 2 | `e31803c21f3b9b538e89d0efb2e688f2f03b0d28f9bbe4bb56ef62c047cb64d6` | Per-shader selection and index updates |
| 3 | `0c50fe2982fa776f8795c61f7e6249eb11194bafec2dfc888d6ff376b63896ff` | Oversized mesh and pixel pairs linked |
| 4 | `d2998745c6d4365a23014aa30d61e587d5d4884e7f5d2c4408b47a259472b5dc` | Faster cold translation, startup diagnosis |

Of the first 25 launches, 10 were scored, 3 were diagnostic walks, 4 were completed warm-ups and 8 did not complete a walk. The incomplete launches comprised one diagnostic setup, six warm-up or setup failures and the final build 2 control. The latter reported `DXGI_ERROR_DEVICE_RESET` at startup with both experimental switches off. Five blob refusals appeared by the end of that log. Its four outstanding operations included two mesh programs with oversized output. The later linker covered both. The cause of the reset remains unproven.

Every scored launch loaded 5,779 pipeline blobs with none made without a blob and none refused. The first 256 compute creations reported a warm driver. The table shows the walk's full present population. The draw and idle averages are over the separate reporting buckets. No scored row was flagged and none had a 100 ms frame.

| Build and arm, in order | Probe ms | Presents | FPS | p95 / p99 ms | >33.3 ms | Draws | Idle ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| Control 1 | 0.7 | 507 | 35.87 | 34.55 / 39.93 | 8.09% | 8460 | 4.45 |
| Control 2 | 0.4 | 537 | 39.20 | 29.51 / 32.05 | 0.74% | 8436 | 2.91 |
| 1, global table words | 0.3 | 563 | 38.40 | 29.97 / 32.29 | 0.53% | 8459 | 3.00 |
| 2, control | 0.4 | 554 | 39.51 | 29.39 / 31.24 | 0.54% | 8497 | 2.79 |
| 2, selected and deltas 1 | 0.4 | 543 | 39.09 | 29.98 / 32.93 | 0.92% | 8380 | 2.93 |
| 2, selected and deltas 2 | 0.3 | 565 | 39.66 | 28.59 / 30.60 | 0.18% | 8257 | 2.83 |
| 3, control 1 | 0.4 | 560 | 40.27 | 28.25 / 30.03 | 0% | 8429 | 2.26 |
| 3, single shader 1 | 0.4 | 569 | 40.79 | 27.47 / 28.94 | 0% | 8465 | 2.38 |
| 3, single shader 2 | 0.3 | 559 | 39.62 | 28.40 / 30.25 | 0% | 8395 | 2.84 |
| 3, control 2 | 0.4 | 557 | 39.81 | 28.39 / 30.48 | 0.18% | 8422 | 2.59 |

Build 1 asked for mask 1249535. Build 2 combined `VINT_PICK_DELTAS=1` with the following additions. Remove both for its control.

```text
VINT_SHADER_TUNE=39f0e9aeb156a61c=1048576,2dc364df5d3278b8=262144,f8425d3c03df62a0=262144,5cf00dc39042edaf=524288,f0c91b4d2578f5bf=262144,9938c251a313fe28=262144,f64bac83df2ea939=262144,26b8bbb2e7ae4dc6=262144,71883e40620a567a=262144,3d002bca51069e01=262144,f753697c1c03772b=262144,a64f464c720ebaed=262144,6bb493a39685ddcc=262144
```

Build 3 changed only `VINT_SHADER_TUNE=39f0e9aeb156a61c=1048576`. The same 12.6 m by direction scored 40.33, 40.75, 39.70 and 39.99 FPS respectively. Means across the untrimmed walks were 40.04 FPS for controls and 40.21 for the experiment. The difference fits inside control variation. The cameras differed slightly. One tuned run showed a light patch on the character's shirt that was absent in the other. The reference frames do not establish pixel equivalence. Keep all three performance experiments off by default.

### Interpreting the timings

The initial diagnostic recorded 20.29 ms active on the direct queue, including 9.46 ms of dispatches and 8.22 ms of draws. Of 5.89 ms in gaps, 2.80 ms was classified as unsent, including 2.03 ms at final list close. The later build 3 control profiled at 20.71 ms active, including 9.62 ms of dispatches and 8.38 ms of draws. Unsent gaps fell to 0.63 ms but 3.99 ms was unclassified by a wait. Active GPU work alone exceeded the 16.67 ms target in these instrumented runs.

With the build 2 selection on build 3, the screen-probe program `39f0e9aeb156a61c` fell from 0.632 to 0.374 ms per present in the diagnostic. The selected 13 labels together fell from 2.421 to 2.178 ms. Overall dispatch time rose to 9.86 ms. CPU translation probes overlapped part of the tuned diagnostic and the routes differed. Treat the timings as a lead for the single-program comparison above. AMD offline analysis had predicted a scratch reduction from 3,264 to 2,000 bytes on the screen-probe program. No conclusion about overall FPS follows from scratch alone.

Private raw evidence SHA-256 for these 25 launches is `29213541a6f35f23818ba561cfe40a89562ae2955d044077da9d054e04033321`. In launch order, hash the concatenated binary SHA-256 digests of each existing manifest, error log, walk JSON, track CSV, sorted frame CSVs and sorted TSVs. The raw inputs remain outside the repository.

## 25 December cold start and guided builds

Used the same indoor settings, save isolation, eight history files and 86 replacements as above. Built release bench with the explicit `x86_64-pc-windows-msvc` target, Rust 1.100.0 and LLVM 23.1.5. Every executable ran as `vint.exe`. See [how to train](walking.md) and [what resets the startup timer](pipeline-counts.md).

| Build | SHA-256 of vint.exe | Purpose |
|---|---|---|
| 5 | `3a403ec05e167a8265f25d09ea2e7c79bfcf469acadfa1e0f435511d8dca42b5` | Control, progress fix and additional opt-in passes |
| Training 1 | `1e2594102a92b93b0741e187f0db2dc99c7511ab1a61c7b94ef81be6945754c2` | Rejected in-memory snapshot |
| Training 2 | `435f00756a5c8132b6f9929d53481936fedd8985f1f69d7febdea5f8f67670b6` | Walk snapshot using LLVM's file writer |
| 5 guided | `5dbb9f812d1bb80aceb821c6e199bc1456dd525b155e044d41d05ff39eb75a6a` | Profile-use build without training code |

Four setup launches followed the first 25, in order. All four completed. None contributes a score. Their probes reported a warm driver at 0.4, 0.3, 0.4 and 0.3 ms respectively.

1. Build 5 warmed the translator from the fixed histories, linked 76 pairs and loaded all 5,779 pipeline blobs. The queue finished before releasing input, with an 84.122 s render-phase hold and no inactivity timeout.
2. The training walk finished but LLVM rejected its 6,757,920-byte memory snapshot as truncated. No model from it was used.
3. Build 5 warmed the 34-program experiment below. It loaded 5,745 pipelines from blobs and made 34 without, with no refusals. A single long compilation can still trigger the inactivity timer.
4. The second training walk restored the control settings. It loaded all 5,779 blobs and crossed twice in 13.853 s over 14.55 m. The profile covers the markers around this walk. LLVM merged 7,034,624 bytes with 20,750 instrumented functions. Only 2,610 had activity. The [new build helper](walking.md) reproduced the merged profile byte for byte and rejected an attempted second merge into that folder. The guided build discarded the `track_walk` counter because its control flow changed without the training hook. This was the only reported profile mismatch.

SHA-256 of the accepted raw file was `e77f80194d4efdf3248f03e55ac1317ef81d85197794ca55faadeccbf7c74c5d` and of the merged profile `19e6b7d3f1fded26f06573ad88197f241855d66363e509715347126d25d30edb`. The same raw evidence method as above for the four launches gave `35aa6c4e5e9e95fd5a292eb4f3526bffb39e09d37ae0ad80047ddb78cd410fe7`. Keep these profiles private.

### Guided CPU results

Seven launches in order. All loaded 5,779 pipeline blobs with none refused and no driver cold indication. The third launch missed the start beside the chair and did not record a circuit. The [setup correction](walking.md) applies only before the existing recorder and was available for the last three launches. None of those three needed the final sideways step. The six scores had zero flagged buckets, no 100 ms interval and no reported device removal. Both arms retained existing warnings about the view heap limit, an empty buffer and a misaligned view.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Control 1 | 0.3 | 548 | 39.47 / 39.51 | 31.08 | 28.52 / 30.72 / 34.69 | 0.18% | 8316 | 3.04 | 14.46 / 13.88 / 1.04 / 0.15 |
| Guided 1 | 0.4 | 593 | 42.02 / 41.81 | 33.52 | 27.19 / 28.41 / 31.61 | 0.00% | 8036 | 2.07 | 14.75 / 14.13 / 1.04 / 0.67 |
| Guided 2 | 0.4 | 0 | Setup failed | | | | | | |
| Control 2 | 0.4 | 542 | 39.33 / 39.37 | 28.95 | 29.47 / 32.95 / 40.13 | 0.55% | 8316 | 3.04 | 14.43 / 13.79 / 1.05 / 0.16 |
| Guided 3 | 0.3 | 576 | 41.32 / 41.53 | 29.83 | 28.07 / 30.77 / 39.79 | 0.35% | 8461 | 1.99 | 14.52 / 13.93 / 1.04 / 0.16 |
| Guided 4 | 0.4 | 571 | 41.38 / 41.49 | 33.69 | 27.77 / 28.63 / 30.74 | 0.00% | 8375 | 2.10 | 14.42 / 13.81 / 1.04 / 0.14 |
| Control 3 | 0.4 | 536 | 39.18 / 39.05 | 29.36 | 29.47 / 31.59 / 42.19 | 0.19% | 8295 | 3.23 | 14.38 / 13.69 / 1.05 / 0.15 |

The first guided view faced the couch at a different angle with fewer draws. Use the last four launches for an uninterrupted control, guided, guided, control comparison. All four stayed within 0.17 m of the line. Averaging the two runs per arm gave **39.25 to 41.35 FPS (+5.35%)**. Mean frame time fell from 25.477 to 24.182 ms, p95 from 29.468 to 27.923 ms and GPU idle from 3.134 to 2.048 ms. Draws increased from 8,305 to 8,418 per frame. Over the [matched 12.6 m](../../tools/house_match.py) throughput rose from 39.21 to 41.51 FPS. Mean interval improved in all eight sections. Including the earlier scored pair, every guided walk beat every control on both throughput measures. Three walks per build still leave workload, clocks and run order as sources of uncertainty.

Use the guided binary as the local CPU control for the next comparison. Training data remain private and specific to this workload. A regular release build does not require LLVM profile tools. The guided control is still 7.52 ms above the 60 FPS budget.

Private raw evidence SHA-256 for these seven launches is `0cc3a426f7e6f618181fe36cfd661a25fac8a5c21f62b7302de9c4fe0503d1ea` using the method above.

### The 34-program experiment

Use the following additions to the standard mask. Each selected program can omit a host address cap only when the offset is proven in range. Seven also simplify control flow. Only the screen-probe shader promotes table entries. Index deltas remain off.

```text
VINT_SHADER_TUNE=39f0e9aeb156a61c=3145728,87df99711607dd60=2097152,2dc364df5d3278b8=6291456,f8425d3c03df62a0=2097152,5cf00dc39042edaf=6291456,915ed81ea580a276=2097152,34fb51b8a0312e82=2097152,fd46520032208bed=2097152,764ca63daec9c616=2097152,8cb27ccf2d50c606=6291456,5a51983c7d66607b=2097152,f0c91b4d2578f5bf=2097152,a53a7977fe762268=2097152,9938c251a313fe28=6291456,d0130073bb6f7a7d=2097152,940c2635dc1312f4=2097152,89cc3adb9b3b587e=2097152,3b471c122be79b3e=2097152,6697dff15287e544=2097152,f64bac83df2ea939=2097152,5b6eed17c131f881=2097152,ba8d7e9186d13c60=2097152,0a5ecfee6b79e13b=6291456,2fe078146e7045ff=2097152,26b8bbb2e7ae4dc6=2097152,1f7d589e25ac7ae7=2097152,cf7a9d328289d2a8=6291456,71883e40620a567a=2097152,3d002bca51069e01=2097152,231d2daa66789312=2097152,a3d1a26ad0c8c2cd=6291456,f753697c1c03772b=2097152,a64f464c720ebaed=2097152,6bb493a39685ddcc=2097152
```

All 34 containers passed standalone validation. Compared to the control, offline analysis for gfx1201 covered 26, including the screen probe. The others exceeded the chosen input size for the fast sweep. The analyzer reported 1,984 scratch bytes on the probe, down from 3,264, still at 256 vector registers. These counters describe compiled code. Only matched walks can establish a frame-rate effect.

All eight launches used the same guided build 5, control settings and warm startup probe. Each scored walk loaded 5,779 blobs with none refused and none made without a blob. There were no flagged buckets or reported device removals. The [seated approach](walking.md) used fresh copies with the same single timed route. The start can vary along the sofa. Setup failure ends the launch before timed input.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Control 1 | 0.3 | 0 | Failed to align | | | | | | |
| Control 2 | 0.5 | 575 | 42.02 / 42.11 | 34.45 | 27.15 / 28.68 / 30.14 | 0.00% | 8427 | 1.75 | 14.36 / 13.70 / 1.05 / 0.15 |
| Tuned 1 | 1.0 | 592 | 41.62 / 41.64 | 34.68 | 26.63 / 28.08 / 29.28 | 0.00% | 8649 | 2.09 | 14.83 / 14.23 / 1.04 / 0.34 |
| Tuned 2 | 0.4 | 0 | Blocked by chair | | | | | | |
| Tuned 3 | 0.4 | 0 | Unrecognized seated pose | | | | | | |
| Tuned 4 | 0.5 | 0 | Failed to align | | | | | | |
| Tuned 5 | 0.4 | 591 | 42.42 / 42.35 | 35.24 | 26.72 / 27.82 / 30.52 | 0.00% | 8379 | 1.78 | 14.50 / 13.92 / 1.04 / 0.27 |
| Control 3 | 0.4 | 568 | 40.49 / 40.25 | 32.61 | 28.60 / 30.17 / 31.59 | 0.00% | 8077 | 2.59 | 14.66 / 14.03 / 1.04 / 0.49 |

The other four probes were also warm, including 5,780 blobs on tuned 3. The setup corrections changed only the approach before timing. The two controls averaged 41.26 FPS, 24.246 ms mean and 27.874 ms p95. The two tuned walks averaged 42.02 FPS, 23.801 ms mean and 26.676 ms p95. All eight matched sections favored tuning on average. The 0.76 FPS difference is smaller than the 1.53 FPS spread between controls. Draws differed by 3.2%. The opening camera in control 3 faced the couch, with more light on the character's shirt, and the two tuned cameras also differed. The return views were similar. Keep the selection experimental.

Private raw evidence SHA-256 for these eight launches is `d89ad6195336962240a2e56830a9254a59300cc96fcca9cbe670e3010f22214f`.

A separate replay using the earlier GPU diagnostic found 122 of 315 active mesh and pixel pairs with removable outputs under the existing whole-element check. Both ordinary stages validated for each successful link. The 122 covered 1.798 ms of the 5.336 ms for the inspected pairs. These times include pixel and raster work. Leave the extra linking off for meshes under the output cap.

### Repeating the capture and checking local uploads

Launch 45 used the guided build above with `GPU_PROFILE`, `CARD_TIMES`, `CPU_PROFILE`, `PRODUCER_PROFILE`, `RENDER_AUDIT`, `UPLOAD_PROFILE` and `COPY_TIMESTAMPS` set to 1 under the `VINT_` prefix. It had a warm 0.5 ms probe and stopped before the lap with an access violation. A VINT producer trace store needed a 16-byte aligned stack. The join completion callback arrived with the other alignment. The [callback regression](runtime.md) reproduced this in isolation.

The corrected release with `bench` and the same CPU training data used `vint.exe` SHA-256 `ae0c7609797bf9975cbb7605f51d645fbc0664a752ca3489826f3dedc140a303`. It also included the optional wider scalar loads. LLVM rejected five stale function profiles after the edits, including one hot walking routine with 706 counts. Keep this build separate from the earlier CPU comparison.

Launch 46 prewarmed the broader selection below with a longer startup budget and mesh link logging. The 0.5 ms probe was warm. The session queued 60,543 pipelines from 94,052 histories, drained in 146.33 s, linked 76 pairs and reported 5,161 loaded with blobs, 915 made without and zero refused. Exclude this run from scoring.

Launch 47 repeated the failed diagnostic configuration on the corrected control. It completed 527 presents in 14.021 s, all FSR Quality at 1712×960 to 2560×1440, no generated frames, missed commands or resets. The warm probe was 2.9 ms with 5,779 loaded and none made without a blob or refused. The graphics trace had 128,299 lists, 10.25 µs p99 clock error, no missing sends and no inversions above 50 µs. The following are diagnostic costs per present.

- Graphics covered 20.833 ms, including 0.084 ms of probes. Active work was 20.750 ms, including 9.670 ms of dispatches, 8.391 ms of draws, 1.834 ms of layer work and 0.846 ms of other title commands.
- Gaps totaled 5.772 ms. These included 0.707 ms awaiting submission, 0.316 ms assigned to copies, 1.003 ms within submissions and 3.747 ms without a named wait. The producer trace separately measured 2.801 ms idle, including 1.352 ms during joins. These measures overlap.
- The [upload measurements](copy.md) saw only GPU-local staging writes in the measured path. About 0.090 ms of 3.205 ms of CPU writes overlapped the measured pre-submission gaps. These timings alone cannot explain the cost of the frame.

Private raw evidence SHA-256 for launches 45–47 is `3f0d26b02af00c6ef0b2eb01b78d0c0cb3933f91b0c6cf0922346d8fae6be77d`.

### A broader compiler selection

Replayed the 19,103 recorded IDs with `VINT_SHADER_OPT=200959` and `10686719` (effective 196863 and 10682623). No stage, translation status, validation status or cached binding digest changed. The two audits with the original settings agreed on every emitted hash. The added offset bounds and wider scalar reads changed 18,715 bytecodes and removed 40,277,888 bytes in total. Private audit SHA-256 values were `b8f209299f8a1a80083ac8462ce7286440a5200addb1dd137ed03a08f2e0d226` and `548bee317ca39a138de71a65e93764c03d7a481289b01456cc9995730b17617f`.

Used the [selection recipe](shader-translation.md) with the earlier mesh link control trace and the 86 replacements excluded. The top 280 changed programs comprised 98 compute, 86 pixel, 80 mesh and 16 vertex stages. Their DXIL fell from 17,489,819 to 16,715,147 bytes. Their labels covered 13.991 ms per present in that trace, including rasterisation and companion stages. SHA-256 of the comma-separated selector alone was `937d87bca3837302c743861766bdd7ef1d20a9b0a4fb2d84364ec94f513d05c0`. The following launches used the corrected guided executable and the same settings as launch 47 with diagnostic switches off. Only the two tuned arms added the 10485760 mask to these 280 programs. The 34-program selection was absent.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 48 Control | 0.3 | 594 | 40.20 / 39.71 | 27.71 | 28.38 / 31.06 / 43.49 | 0.67% | 8439 | 2.57 | 15.30 / 14.77 / 1.04 / 0.70 |
| 49 Tuned | 0.3 | 602 | 42.32 / 41.97 | 29.61 | 27.39 / 29.97 / 42.20 | 0.50% | 8059 | 2.01 | 14.94 / 14.22 / 1.05 / 0.52 |
| 50 Tuned | 0.4 | 589 | 41.63 / 41.31 | 32.86 | 27.66 / 29.54 / 31.16 | 0.00% | 7985 | 2.27 | 14.84 / 14.15 / 1.05 / 0.48 |
| 51 Control | 0.3 | 582 | 41.42 / 41.43 | 30.27 | 27.16 / 29.19 / 43.65 | 0.17% | 8515 | 1.76 | 14.72 / 14.05 / 1.05 / 0.15 |

Every probe was warm. Controls loaded 5,779 pipelines with blobs, tuned runs 5,786, with none made without or refused. No flagged rows. Average whole FPS rose from 40.81 to 41.97 and p95 fell from 27.77 to 27.53 ms. Six of eight matched sections improved. But the two tuned opening views faced the couch. The controls faced the kitchen and the doorway. Average draws fell by 5.4% and the 1.16 FPS difference was within the spread between controls. The return views were similar. Keep this selection opt-in. Private raw evidence SHA-256 for these four launches is `60fba4c760230598deb7b2da2525e9b795a85535a4ec1f374c53434dc32145a0`.

Launch 52 repeated launch 47 with this selection. The warm probe was 0.3 ms with the same blob counts as 49. All 525 frames evaluated once at the same resolution with no misses, resets or frame generation. The opening and closing views faced the doorway. All 127,921 lists had send records with no starts over 50 µs early. The p99 clock error was 8.75 µs. Active work fell from 20.750 to 20.530 ms. The 342 labels containing selected IDs fell from 13.983 to 13.710 ms in total. Dispatches went from 9.670 to 9.506 ms, draws from 8.391 to 8.361 ms. Gaps grew to 5.930 ms. The diagnostic difference was 0.054 ms per present end to end. Private raw evidence SHA-256 is `d3d05aafa18f3141daa0f52858d9c7d117050dbf989e18b1401faea5db3fd162`.

### Finding redundant upload traffic

Launch 53 used the `iterate` bench build of `vint.exe` with SHA-256 `6d728b172416686716056f6ec10b674242ba9e23338163b3fbd535ea611b8049`. Used the diagnostic settings of launch 47, `VINT_UPLOAD_PROFILE=2` and one unscored indoor setup circuit before the reference. Its setup returned at the regular turn threshold. Both camera references faced the doorway. The driver probe was 0.4 ms warm, with the same 5,779 blob hits as 47. Startup waited 105.83 s while pipelines were made. This build accidentally included the offline audit helper in the translator source key. Moving it out of the keyed file restores the existing codec identity.

There were 445 presents and 446 FSR Quality evaluations at 1712×960 to 2560×1440 in the wall time window, with 446 unique evaluation IDs, zero misses, resets or generated frames. These event populations differ by one at the window boundaries. The comparison itself also adds CPU work. Exclude the diagnostic from FPS comparisons.

- 22,920,621 bytes of owned staging writes per present went to GPU-local memory. The [large-object comparison](copy.md) sampled 17.99 writes and 13,711,725 bytes per present. All had a prior sample and 10.92 writes were unchanged.
- Changed 4 KiB pages covered 969,500 bytes per present. One range from first to last changed page per object covered 1,030,922 bytes before retaining a minimum transfer for unchanged objects. This is a traffic estimate only. The next step is an exact partial upload with independent GPU readback tests.

Private raw evidence SHA-256 is `b71d3250cc37f3d0d5c74f12a85bbe24c8ddfd9229e4367bcd38bef3ba9202fb`.

### Spin during non-alertable single-object waits

Launches 54–59 used the corrected guided release of launch 47 with diagnostic switches off. Compared the launcher's `VINT_WAIT_SPIN_US=50` against `0`, keeping join wake enabled and all other settings fixed. The CPU training snapshot showed heavy activity in the polling loop. Use the [unscored hall approach](walking.md) for all scored walks below. Launch 54 coasted 5 cm outside the living-room start. Moved controller release 25 cm earlier only in the unscored setup. Launch 57 reached the world late, then stopped near the chair before the first reference. The menu of that run was inspected using VINT thread symbols. No timed trial had a debugger attached.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 54 Control | 0.3 | 0 | Overshot setup | | | | | | |
| 55 Control | 0.4 | 569 | 40.91 / 41.33 | 30.19 | 27.98 / 29.82 / 37.35 | 0.35% | 8417 | 2.09 | 14.51 / 13.92 / 1.04 / 0.15 |
| 56 Zero | 0.3 | 577 | 41.50 / 41.36 | 28.02 | 27.89 / 31.38 / 47.89 | 0.52% | 8521 | 1.75 | 14.54 / 13.89 / 1.05 / 0.20 |
| 57 Zero | 0.3 | 0 | Failed to align | | | | | | |
| 58 Zero | 0.3 | 594 | 43.02 / 42.99 | 34.72 | 26.20 / 27.89 / 30.98 | 0.00% | 8406 | 1.13 | 14.47 / 13.80 / 1.05 / 0.15 |
| 59 Control | 0.4 | 551 | 39.45 / 39.42 | 26.96 | 29.11 / 35.14 / 40.08 | 1.27% | 8501 | 2.69 | 14.54 / 13.95 / 1.04 / 0.15 |

All six probes were warm with 5,779 blob hits, no creations without blobs and no refusals. All four completed arms faced the doorway at both references and had no flagged rows. Averaged per walk, 40.18 FPS became 42.26 (+5.18%), mean frame time 24.895 became 23.670 ms, p95 28.545 became 27.042 ms and idle 2.389 became 1.443 ms. Draw counts were within 0.06%, six of eight sections improved. The first zero arm had the worst single frame. World entry took 34, 34 and 33 seconds on controls but 33, 178 and 186 seconds with zero. The last two zero runs reached their first frame update in 56 seconds despite a warm cache. Their cause is uncertain. Keep the startup window and test ending polling after [the first busy present](runtime.md). Private raw evidence SHA-256 for all six launches is `45df04ee9f5181cefd2b1a8145fdb9b230ab774722cff6053037fdb82b2e21f2`.

Launch 60 used `iterate` bench `vint.exe` SHA-256 `5e0276aad0b7c6e9e2277c5df7aa508f188af060c93321d31882bdfdf868b4a1` with the diagnostic flags of 53, `VINT_UPLOAD_SPANS=1` and the restored codec key. The warm probe measured 0.4 ms. All 5,779 blobs loaded without refusal, the pipeline queue drained before input at about nine seconds and world entry took 34 seconds. It stopped before timing at the chair. Adjusted the outside camera turn before the unscored approach based on exit heading. The raw evidence SHA-256 for this launch is `82fc76d138ca7c708a991dcbba1c7cb9245a844baee3717c75b089731bf527b4`.

### Staging traffic and wait policy

Launches 61–65 used release bench `vint.exe` SHA-256 `67ad72c14c1496257132a3d7e0d4195e07405adf0f8808f647f53fc8e35365a4`, built by the [walk build helper](walking.md) using the earlier indoor training snapshot. LLVM reported stale counts in changed functions including the copy and walk hooks. Retain the warm name, Quality, 2560×1440, adaptive caching, generation off and the same independent saves and trained history. The 50 µs spin window stayed on during startup. With `VINT_WAIT_SPIN_STARTUP_ONLY=1` it ended on the first present with 500 or more draws.

Two separate profiles used that setting with card and CPU timing, the producer profiler, GPU profile, copy timestamps and render audit. Both completed with 5,779 blob hits, zero refusals or creations without blobs, one FSR evaluation per frame at 1712×960 → 2560×1440, no missed commands, resets or generated frames. Both used GPU-local memory for every observed owned staging write. No other allocations or PCIe link utilisation can be inferred. The private raw SHA-256 for this pair is `6f761e78f9fd119dc8df1af8f73f70ae021876a219472f42f9eae811a21a4b12`.

| Launch | Probe ms | Frames | Staged MB / frame | CPU staging ms / frame |
|---|---:|---:|---:|---:|
| 61 Full comparison and partial sends | 0.4 | 528 | 10.282 | 5.298 |
| 62 Full sends | 0.5 | 533 | 25.055 | 3.260 |

61 used `VINT_UPLOAD_PROFILE=2` and `VINT_UPLOAD_SPANS=1` with the original CPU image implementation. 62 used level 1 and no partial sends. 61 sampled 15.157 MB across 18.84 objects per frame, including 11.80 identical writes. Only 0.970 MB of 4 KiB pages changed and the enclosing ranges totalled 1.013 MB. The extra inspection cost outweighed its savings on the sending threads. Their time includes overlapping work. Launch 62 measured 20.775 ms of marked graphics work per present. The largest single translated compute label was 0.618 ms. Treat these as profiles only.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 63 Control | 0.4 | 585 | 41.78 / 41.81 | 34.69 | 26.77 / 28.31 / 29.55 | 0.00% | 8444 | 1.74 | 14.67 / 14.00 / 1.05 / 0.15 |
| 64 Startup only | 0.4 | 0 | Chair | | | | | | |
| 65 Startup only | 0.3 | 0 | Chair | | | | | | |

All three clean attempts had warm probes and the same 5,779 hits without refusals or missing blobs. Launches 64–65 left the permitted sofa approach just before the passage. They failed before either reference. Kept them in the evidence and adjusted the [unscored sidestep](walking.md) to leave the chair more clearance before starting a fresh comparison. Raw SHA-256 `0bbd44c3681f413bd35e6baba7e48daf9611017d88a11de2800bbdefac4570d5`.

### Watch for changes before reading

Launch 66 used `iterate` bench `vint.exe`, SHA-256 `4a02c3b9ba2796d4b6dc95079be055cef8fa5fb87ef3ae9eff03c488612cd501`, with the same settings and separate flags as launch 61. The [kernel implementation](copy.md) proposed each interval. The independent image comparison checked all bytes outside it before sending and the control path retained the original queue decision. Warm 0.4 ms probe, 5,779 blob hits, zero creations without blobs or refusals. Normal opening and closing views.

- Exactly 4,101 of 8,667 transfers were shortened, with zero uncovered changes or failed reads. A single unavailable sample and the next fresh sample used full transfers. Per present, 14.993 MB of eligible writes became 8.740 MB. Total owned writes were 17.938 MB, all GPU-local. Repeated stores and 64 KiB page boundaries explain why this can still exceed the image-comparison envelope of 1.027 MB.
- The verification build still read full images and spent 6.182 ms per present on the sending threads. Never score this configuration. The timed window contained 453 presents and 452 FSR calls, with no skipped frame IDs at either edge, missed commands, resets or generated frames. The first present landed 3.34 ms after the window opened and the preceding FSR evaluation was 9.56 ms before it. All calls used 1712×960 → 2560×1440. The capture times calls and presents separately.

Private raw evidence SHA-256 `1aff97f6cb78bf6a2342fb536ac633e9da9819bd1c66b0915f48b453493d4076`.

### Repeating the startup-only comparison

Launches 67–71 used the executable and uninstrumented scoring settings of 63–65. The start and end views of every completed walk faced the doorway. The failed launch reached the end of the sofa approach well to one side. The [outside turn](walking.md) now also covers that corner when the heading is at least 66 degrees. No timed turn or validity limit changed.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 67 Control | 0.3 | 575 | 41.25 / 41.03 | 29.28 | 27.92 / 30.88 / 41.45 | 0.35% | 8437 | 1.96 | 14.52 / 13.93 / 1.04 / 0.15 |
| 68 Startup only | 0.4 | 582 | 41.83 / 41.73 | 29.71 | 27.17 / 29.71 / 44.15 | 0.34% | 8456 | 1.65 | 14.62 / 13.93 / 1.05 / 0.15 |
| 69 Startup only | 0.3 | 605 | 43.22 / 43.33 | 35.81 | 25.95 / 27.65 / 28.39 | 0.00% | 8311 | 0.93 | 14.64 / 13.99 / 1.05 / 0.15 |
| 70 Control | 0.3 | 0 | Failed to align | | | | | | |
| 71 Control | 0.4 | 583 | 41.59 / 41.71 | 29.03 | 27.65 / 30.42 / 40.44 | 0.51% | 8233 | 1.89 | 14.70 / 14.02 / 1.05 / 0.16 |

All five reached the world in 33 seconds with warm probes, 5,779 blob hits, no missing blobs or refusals. No flagged rows. Mean whole FPS increased from 41.419 to 42.523 (+2.66%). Frame time changed from 24.144 to 23.523 ms, p95 from 27.784 to 26.561 ms, p99 from 30.652 to 28.682 ms and idle from 1.927 to 1.288 ms. Workload increased by 48 draws per frame (+0.58%). Seven of eight matched sections improved on average. Launch 68 included one 44 ms frame. The control spread was 0.345 FPS and the trial spread was 1.387 FPS. Repeat on the refreshed build before selecting a default. Private raw evidence SHA-256 `d8d2ec60a356114b57010d334272a792669a05e9379070e0313d4d1df3321010`.

### Cost of the production upload path

Launches 72–73 used launch 66's `iterate` bench executable, `VINT_WAIT_SPIN_STARTUP_ONLY=1` and level 1 timing. Full CPU image checks were disabled in both profiles. The only difference was `VINT_UPLOAD_SPANS=1` on 73. Warm probes of 0.5 and 0.4 ms. Both loaded 5,779 blobs with none missing or refused. Both started and ended facing the doorway and recorded one Quality evaluation per present at 1712×960 → 2560×1440. No missed commands, resets or generated frames. All measured owned writes used GPU-local heaps.

| Launch | Frames | Owned writes per frame | Staged MB / frame | CPU staging ms / frame | CPU work overlapping unsent graphics ms / frame |
|---|---:|---:|---:|---:|---:|
| 72 Full | 455 | 81.52 | 24.274 | 3.045 | 0.080 |
| 73 Watch | 477 | 81.55 | 17.869 | 2.567 | 0.087 |

The reduction in transferred bytes was 26.4% and CPU time in the read and staging section fell 15.7%. The overlap with unsent graphics was small and went up slightly. Use release timings before attributing an FPS change. Private raw evidence SHA-256 `69b87200630718685eece1c89e07a73913b491ab660013a993798971a5d6dec3`.

## Refreshed builds and automatic indoor comparisons

The following runs keep the 25 December settings, use [automatic start detection and the unscored return](walking.md), and restore the same eight history files on every launch. All use separate fresh copies of the sofa seed. The application filename remains `vint.exe`. Control and candidate share the trained cache, runtime files and 86 replacements. No frame generation. All binaries here use the locked MSVC release bench profile unless noted.

### Training after the table and upload changes

Launches 74 and 75 used the [training build](walking.md), SHA-256 `db670fbab593c9be6dc7b005c726fcb9975d743ea9375680eb621532f4b0801c`, with `VINT_WAIT_SPIN_STARTUP_ONLY=1`, `VINT_UPLOAD_SPANS=1` and the default shader selection. Both had 0.3 ms warm driver probes. The shader source change still required translation. They loaded 1,639 and 5,779 pipeline blobs respectively, with none made without a blob or refused.

- The 120 s render hold ended on 74 with 93,452 jobs left. The world did not advance normally. Ended the attempt before the walk, with no training sample.
- On 75 the hold limit was 600 s and the driver allowed 900 s to reach the world. Queued work finished after 552.175 s of render hold. The controller reached the world at 618 s. After setup the 14.71 m walk took 14.01 s, with a maximum path deviation of 0.155 m. Both reference views faced the doorway. Only the counter snapshot taken at the end of the walk was merged. LLVM reported 20,768 functions and 279,168 blocks, including zero counts for the translator entry. The training build ran alongside offline shader analysis. Neither launch contributes an FPS score.

Merged profile SHA-256 `2faba55127cf99384026fb6983b695c70e5050d9a61d07485dc50e236cb0a399`. Private raw evidence SHA-256 for the two launches `1ecbedf1438b4fbc2471466c1d52af2234586dec27f345328c93fe0b25e5aa0f`.

### Wait policy on the refreshed compiler build

Release bench executables for this comparison used Rust 1.100.0 and LLVM 23.1.5. The ordinary executable SHA-256 was `8bcce8e74b7f0405da243440803a547fb644782cb235d22e6fb2f855dc97418c` and the guided one `8dd21d5b747385c0b1a878f08c3db785b744ee52f8296c67666ea1940c03a7e2`. The latter used launch 75's merged profile. LLVM discarded stale counts for `benchfly::track_walk`, where the training-only counter reset and snapshot are absent in the measured executable. No other profile mismatch was reported. Both used the same source snapshot and default translator, including no extra per-program bits. All scored runs used the normal 120 s maximum hold with the 256-creation probe, no detailed instrumentation and continuous 50 µs polling unless specifically changed.

Launches 76–79 used the guided binary. Only 77–78 added `VINT_WAIT_SPIN_STARTUP_ONLY=1`. Warm driver probes, 5,779 hits, none refused or made without blobs. Startup took 34, 34, 34 and 33 s to reach the world. All four views at either end faced the same doorway with some lateral drift. No flagged rows or device failures.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 76 Control | 0.4 | 582 | 41.95 / 41.93 | 33.82 | 26.88 / 28.00 / 30.10 | 0.00% | 8629 | 1.55 | 14.49 / 13.88 / 1.04 / 0.18 |
| 77 Startup only | 0.4 | 573 | 41.18 / 41.16 | 29.72 | 27.94 / 29.71 / 35.83 | 0.70% | 8301 | 2.19 | 14.57 / 13.91 / 1.05 / 0.16 |
| 78 Startup only | 0.3 | 563 | 40.44 / 40.26 | 27.78 | 29.04 / 32.43 / 42.95 | 0.53% | 8406 | 2.26 | 14.54 / 13.92 / 1.04 / 0.18 |
| 79 Control | 0.4 | 581 | 41.41 / 41.48 | 30.05 | 26.91 / 29.63 / 41.43 | 0.34% | 8493 | 1.75 | 14.67 / 14.03 / 1.05 / 0.18 |

The earlier improvement did not repeat. Whole FPS fell from 41.683 to 40.809 (−2.10%), with only one of eight matched sections faster. Mean frame time rose from 23.991 to 24.506 ms, p95 from 26.898 to 28.488 ms, p99 from 28.814 to 31.069 ms and idle from 1.647 to 2.226 ms. Draws fell by 2.42%. Keep the launcher's continuous polling. The option remains useful to distinguish startup and play when comparing wait policies on other CPU configurations. Private raw evidence SHA-256 `cbfd83c8d7e0045a1af326a23b3b7958453d792b2f62803ddaab9ef46f56a97f`.

### Preparing the guided and partial-upload comparisons

Same release executables, settings and 50 µs polling as launch 76. All three attempts started in 33–34 seconds with warm probes and 5,779 blob hits, no missing or refused blobs. The ordinary walk was clean and both views faced the passage. Both guided attempts turned away from the passage after stepping out from the near end of the sofa. They stopped before the first reference. Kept this series separate and [changed the unscored sidestep](walking.md) to stop at a measured crossing.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 80 Ordinary | 0.4 | 538 | 38.84 / 38.64 | 29.49 | 29.16 / 30.91 / 38.84 | 0.37% | 8407 | 3.25 | 14.53 / 13.85 / 1.05 / 0.15 |
| 81 Guided | 0.3 | 0 | Setup | | | | | | |
| 82 Guided | 0.3 | 0 | Setup | | | | | | |

Private raw evidence SHA-256 `e8ab9183a7f0b02c8ecad4a985e1826bf19025fafe23baf60599ea5b7029b3a4`.

### Reversing the compiler and upload comparisons

Used the ordinary and guided executables from the wait comparison. Only the two innermost walks use `VINT_UPLOAD_SPANS=1`. Continuous polling on all arms. All eight attempts reached the world in 33–35 s with warm driver probes and 5,779 pipeline blobs accepted, none made without or refused. Launch 84 left the sofa approach. Launch 88 went off course at the beginning of the unscored circuit. Both stopped before any reference or timed marker. These failures prompted changes to [camera steering after a sidestep](walking.md). None of the six scored runs took the sidestep branch. The timed controller stayed the same.

| Build and launch | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst ms | >33.33 ms | Draws | Idle ms | Distance m / s / m/s / max error m |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 83 Ordinary | 0.3 | 550 | 39.80 / 40.02 | 31.42 | 28.44 / 30.06 / 34.21 | 0.18% | 8383 | 2.92 | 14.50 / 13.81 / 1.05 / 0.17 |
| 84 Guided | 0.3 | 0 | Setup | | | | | | |
| 85 Guided | 0.3 | 580 | 42.02 / 42.42 | 32.19 | 27.40 / 30.19 / 31.50 | 0.00% | 8257 | 1.77 | 14.46 / 13.80 / 1.05 / 0.14 |
| 86 Guided partial | 0.4 | 566 | 40.84 / 40.62 | 32.36 | 28.97 / 30.54 / 31.58 | 0.00% | 8383 | 2.26 | 14.45 / 13.86 / 1.04 / 0.20 |
| 87 Guided partial | 0.4 | 588 | 42.54 / 42.48 | 32.05 | 27.21 / 30.47 / 31.88 | 0.00% | 8196 | 1.56 | 14.46 / 13.82 / 1.05 / 0.18 |
| 88 Guided | 0.5 | 0 | Setup | | | | | | |
| 89 Guided | 0.4 | 552 | 39.16 / 38.93 | 28.28 | 29.72 / 32.07 / 40.59 | 0.72% | 8523 | 2.89 | 14.70 / 14.12 / 1.04 / 0.20 |
| 90 Ordinary | 0.3 | 543 | 39.27 / 39.46 | 26.54 | 28.34 / 30.58 / 45.94 | 0.74% | 8357 | 3.04 | 14.48 / 13.81 / 1.05 / 0.17 |

Use the six scored walks as nested comparisons. Means are unweighted across launches in each arm. Clock frequency was unavailable. The six opening headings ranged from −6.6° to −5.6°. Both endpoints showed the doorway, furniture, reflections, shadows and HUD with small shifts in framing. Zero flagged buckets or device failures. Save and seed digests matched on all eight attempts.

| Selection | FPS whole / matched | Mean / p95 / p99 ms | 1% low | Over 33.33 ms | Draws | Idle ms |
|---|---:|---:|---:|---:|---:|---:|
| Ordinary 83, 90 | 39.53 / 39.74 | 25.297 / 28.386 / 30.323 | 28.98 | 0.459% | 8,370 | 2.983 |
| Guided 85, 89 | 40.59 / 40.68 | 24.667 / 28.559 / 31.132 | 30.24 | 0.362% | 8,390 | 2.328 |
| Guided partial 86, 87 | 41.69 / 41.55 | 23.998 / 28.090 / 30.505 | 32.21 | 0% | 8,289 | 1.910 |

The combined change was 5.45% faster over the whole walk. Both combined trials beat both ordinary controls and the mean interval improved in all eight matched sections. Mean p95 fell by 0.296 ms, mean p99 rose by 0.182 ms and mean draw count fell 0.96%. A further 7.33 ms is needed for 60 FPS. With the same whole uploads the compiler difference was +2.68%. Within the guided build the upload difference was +2.70%. Each individual comparison improved six sections. The 2.86 FPS spread between guided controls exceeds either individual gain. Idle rose 1.12 ms from launch 85 to 89, with 265 more draws per frame. Retain the guided build recipe and partial uploads as independent options. The reduction in staged bytes is firmer evidence for partial uploads than this isolated timing difference.

Private raw evidence SHA-256 `47a9daab9bb3c03aebb9f58582d5fde2259cdcfd65f31947bf9789dfc5fdbe0a`.

## 26 December CPU targets, submission and buffer retention

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes. The Ryzen 9 5950X and RX 9070 XT used the [indoor preset](../../tools/house_run.py#L54) and a fresh copy of the same indoor save for each scored walk. FSR 4.1.2 Quality, 1712×960 to 2560×1440, frame generation off, eight recording workers, continuous polling, adaptive mips, partial uploads and heap packing. Settings SHA-256 `c8ccfb6acf5597ec8658affc7cd41f7125483ed6ce479e77688ce10a84f1d70d`. The personal launcher settings were left alone.

Two private precompiles with the previous release `ec10b95e8abef960fc061912da1165013251d88e50acf312b6638c75870181b7` warmed the mixed and regular shaders. With release bench `53e119212a4e11f795850577a2a66db171aac38cb1f69814ed4eea5dbb539e59`, a first attempt spawned away from the house and stopped without a scored marker. Switched to the earlier indoor backup. The next control completed 573 intervals at 41.04 FPS with a 0.3 ms probe and 5,776 blob hits. The first mixed walk completed 537 at 38.50 FPS with a 0.4 ms probe, 5,780 hits and 294 creations without blobs. Exclude this pair from the warm comparison.

### Copy instruction check

The [in-place read](../../crates/vint-gpu/src/safecopy.rs#L61) uses `rep movsb`. An opt-in prototype copied aligned 128-byte blocks with four AVX loads and four non-temporal stores, fenced them before return and kept the original tail and fault fallback. The test ended reads exactly on a page boundary and checked faults in both the loop and tail. [GPU replay](../../crates/vint-gpu/src/host/copy_route.rs#L149) checked 80 MiB in 20 snapshots with 20 copy signals on each heap type, both during compilation and with compilation stopped.

On each 4 MiB mapping, timed both routines in forward and reverse order 12 times, excluding the first quartet. With compilation stopped the upper middle times of 22 observations for original / AVX were 371.7 / 370.6 and 371.2 / 371.2 µs on GPU-local memory, 155.3 / 155.2 and 154.8 / 155.5 µs on system memory. There was no useful advantage. Removed the prototype. It was disabled in all gameplay tests.

### Reversed indoor comparisons

Portable and Mixed used release bench SHA-256 `a420096eee8f7a5a2931d952f4aa91353ae4980ad9bda44f8abc481e2309a4d8`. Native used `b3498f6c385d82cd3ef7d480537abc5a5d7ac6820f288c0356c05784c12c372d` from the same sources with `-Ctarget-cpu=native` (znver3). Neither used PGO. Static disassembly found 3,118 instructions mentioning YMM registers in Portable and 53,769 in Native. This checks compiler output only. Both builds include the disabled copy prototype. The [native build notes](runtime.md) cover portability and runtime dispatch.

Mixed added [single-queue submission](queues.md), [incremental view indexes](idle.md) and the previously prepared 280-program selection. Set `VINT_ONE_QUEUE=1`, `VINT_PICK_DELTAS=1` and `VINT_SHADER_TUNE` with selector SHA-256 `44c65ce086992bb35da7a7668c04d86f57967c9951ca2943b6074d3d220a79ee`. Masks by count were 10485760 × 244, 27262976 × 19, 8388608 × 12, 524288 × 3 and 1048576 × 2. None overlapped the replacement files. The [passes](shader-translation.md) cover bounds, scalar reads, table access and first-lane broadcasts. The comparison measures these changes together.

The following table keeps the launch order. Times are milliseconds. The route columns give metres, seconds, metres per second and maximum cross-track error in metres. The CPU columns give observed card idle, indexed pass time and time joining its worker. The latter two overlap.

| Run | Probe ms | Presents | FPS whole / matched | 1% low | p95 / p99 / worst | Draws | Idle / pass / join | Route |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Portable 1 | 0.4 | 551 | 39.55 / 39.41 | 31.93 | 28.89 / 30.88 / 31.80 | 8643 | 2.551 / 1.570 / 0.594 | 14.57 / 13.93 / 1.05 / 0.19 |
| Native 1 | 0.3 | 537 | 38.53 / 38.43 | 26.31 | 31.50 / 35.25 / 50.25 | 8320 | 3.075 / 1.555 / 0.610 | 14.57 / 13.95 / 1.04 / 0.16 |
| Mixed 1 | 0.3 | 540 | 38.91 / 38.75 | 29.12 | 30.37 / 32.98 / 35.70 | 8309 | 3.519 / 1.280 / 0.254 | 14.49 / 13.89 / 1.04 / 0.15 |
| Mixed 2 | 0.3 | 576 | 40.82 / 40.84 | 33.70 | 27.18 / 28.82 / 31.07 | 8529 | 2.339 / 1.201 / 0.261 | 14.73 / 14.12 / 1.04 / 0.16 |
| Native 2 | 0.4 | 563 | 40.21 / 40.09 | 31.46 | 28.06 / 29.68 / 33.33 | 8348 | 2.267 / 1.721 / 0.789 | 14.62 / 13.99 / 1.04 / 0.13 |
| Portable 2 | 0.4 | 557 | 40.36 / 40.37 | 33.05 | 28.30 / 29.75 / 30.66 | 8425 | 2.177 / 1.545 / 0.675 | 14.45 / 13.79 / 1.05 / 0.16 |

All six had warm probes and no missing or refused blobs. Mixed loaded 5,783 blobs, the others 5,776. All had zero flagged telemetry rows. The two endpoint images per walk retained the doorways, lamp, floor reflections, shadows and HUD. The framing and character poses varied. Visual inspection cannot establish pixel equivalence. Source saves and independent seeds verified unchanged on every attempt.

Two [reversed comparisons](../../tools/house_match.py#L99) against the outer controls gave the following unweighted means. All 3,324 intervals exceeded 16,667 µs.

| Build | FPS | Mean ms | p95 ms | 1% low | Over 33.33 ms | Matched sections faster |
|---|---:|---:|---:|---:|---:|---:|
| Portable | 39.96 | 25.028 | 28.596 | 32.49 | 0.00% | — |
| Native | 39.37 | 25.412 | 29.778 | 28.89 | 1.21% | 1 of 8 |
| Mixed | 39.86 | 25.099 | 28.774 | 31.41 | 0.46% | 3 of 8 |

Keep portable defaults. Neither difference exceeded the 0.81 FPS control spread. The Mixed indexed pass fell from 1.558 to 1.241 ms, but card idle rose from 2.364 to 2.929 ms. The worker replay verifies that sparse edits retain untouched reference groups. The queue replay verifies removal of an intermediate signal while preserving the final write and completion fence. Keep those paths opt-in. Isolate them from shader changes in a subsequent CPU-bound comparison, checking late recording time against idle intervals. The portable mean still needs to fall by 8.36 ms. Eliminating the observed idle alone would leave about 22.66 ms at unchanged work cost.

Private evidence through the final portable control, including both precompiles and the failed setup, follows the launch 25 digest procedure. SHA-256 `3ac27cf8ca0f9e82b09559f6ac816b2e9773d34d981bab97d4bf960083e381a0`.

### Mixed GPU profile

A separate [diagnostic walk](../../tools/gpu_profile.py#L26) with the same Mixed switches and release completed 539 presents in 13.874 s. The 0.5 ms probe was warm. All 5,783 pipelines had blobs and none were refused. The 131,263 graphics lists had no missing sends or starts more than 50 µs early. Clock residual p99 was 10.25 µs. The save and seed checks passed. Evidence SHA-256 `88c6d03917ff084c8ac60669700933c9ab2a56b73f8f708e934607996478e779`.

The [render audit](../../tools/copy_profile.py#L24) saw 538 FSR evaluations within the recorder markers. The evaluation for the first timed present preceded the start marker by 7.755 ms. Checking the original 539 present intervals individually found exactly one evaluation in each, consecutive frame IDs 3826–4364, all 1712×960 to 2560×1440 with zero resets or generated frames. No missed commands. The room, reflections and HUD remained visible at both endpoints. The trace recorded 86.47 direct table bindings per present with no fallback. GPU-local uploads averaged 17.91 MB and 2.55 ms of CPU staging per present.

Active graphics work averaged 20.226 ms including compute dispatches at 9.301 ms and draws at 8.248 ms. Lighting accounted for 5.945 ms across those and other categories. Gaps took 5.430 ms, including 4.145 ms after a send with no named wait, 0.992 ms within submissions and 0.294 ms with copy waits. Do not add the CPU staging or lighting figures to the active total. At these diagnostic costs even removing every gap leaves 3.56 ms over budget. The next GPU experiment should target operations shared by lighting and other translated programs and check scratch traffic and occupancy against unchanged resource access, ray counts and precision. This trace measures an instrumented workload and does not establish a hardware limit.

The raw 4.145 ms classification above depends on clock alignment. The subsequent [fence and send bounds](idle.md) place 2.30–2.40 ms of total gaps before a send. Use GPU durations and the independent idle observations separately when comparing runs.

## Translated lighting, mesh outputs and completion signals

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. The [standalone audit and AMD compilation](shader-translation.md) guided the new selection. All 9,064 recorded pairs across 6,176 mesh programs entered the offline replay with trimming enabled and the global UMax mask. It emitted 13,950 links, testing both normal and quad forms. All 27,900 stage validations passed, covering 10,470 distinct linked bytecodes. The broad private precompile created 12,674 mesh pipelines without a blob and took 574 seconds. The next experiment limits cold work by selecting observed pairs. The subsequent seven-second preparation benefited from already cached objects.

The release bench executable SHA-256 is `dac278a83a419a9cde51b9e3f19dd692da2a60afaf1fccd39d5610c34c8085f1`. Use the strict [walk preset](walking.md) at 2560×1440, FSR 4.1 Quality, adaptive caching, eight recording workers and frame generation off. Leave the earlier single-queue and incremental index experiments off. Add the following together for the trial.

* `VINT_SHADER_TUNE` uses the [120-program selection](shader-translation.md) with one changed mask for the largest compute program. Selector SHA-256 `1b66d908b905bc487f465248192519412584d22303a2d232e753167603b69f8f`.
* `VINT_MESH_TRIM` uses 306 positive-time mesh/pixel pairs from launch 62. Selector SHA-256 `5f4f3198946cdcb37d7d0bcc8b95725c1c0a63632918dd82f22e914d3c38f731`. In the replay with both selectors, including required oversized repairs, 702 links passed all 1,404 stage checks, covering 840 distinct bytecodes.
* `VINT_CLOCK_REUSE=1` lets the [queue observer](queues.md) reuse terminal signals. The device test with both settings retained the intermediate write and completion fence.

### Diagnostic pair

The [GPU trace](../../tools/gpu_profile.py#L26) and [render audit](../../tools/copy_profile.py#L24) used separate walks before scoring. The two driver probes took 0.3 and 0.4 ms. All 5,776 and 5,785 pipeline blobs respectively loaded with no refusals. The controls on the private seed and source saves passed. Each original present interval contained one FSR evaluation at 1712×960 to 2560×1440. Both walks had zero resets, generated frames, missed commands, missing sends and time waiting on non-ready pipelines. The endpoint images retained the character, wood grain, shadows, lamp glow, floor reflections and HUD with some camera and pose variation.

| Per present unless noted | Control | Trial |
|---|---:|---:|
| Presents | 538 | 533 |
| Graphics lists | 130885 | 129636 |
| Active graphics, ms | 20.740 | 20.214 |
| Dispatches, ms | 9.631 | 9.114 |
| Draws, ms | 8.422 | 8.346 |
| Mesh draw labels, ms | 6.451 | 6.369 |
| Lighting phase, ms | 6.377 | 5.965 |
| Compute `39f0e9aeb156a61c`, ms | 0.617 | 0.374 |
| Compute `87df99711607dd60`, ms | 0.463 | 0.506 |
| Graphics gaps, ms | 5.161 | 6.003 |
| Within submissions, ms | 1.003 | 1.001 |
| Before send, sensitivity range in ms | 2.427–2.549 | 3.256–3.431 |
| Independent idle, ms | 2.430 | 3.239 |
| Idle overlapping last peer, ms | 1.107 | 1.456 |

Using the [clock sensitivity check](idle.md), the control had 654 matched idle observations with bounds of 13,833.75–13,914 µs. The trial had 801 and bounds of 13,834.5–13,927 µs. Active work fell by 0.526 ms while gaps grew by 0.842 ms. Earlier completion can expose time waiting for the next submission. The measurements cannot isolate the contribution of clock reuse, shader work or recorder timing. Lighting, mesh draw labels and program durations overlap the dispatch and draw totals. Even the lower active duration by itself exceeds the frame budget by 3.55 ms.

Evidence digests using the Mixed profile procedure are `571f627eb343aef6bf2cccc602d315cc15c485097ff5ff848de4ae6dab2aa6d6` for control and `fb9dc20a23ad6f75d51f1f2cfeb3bf840c9150a19220b3244381962abdb2c195` for trial.

### Reversed pairs with profiling off

The first control attempt did not clear the sofa during setup. The runner stopped before timing and verified both the source and seed. The next four runs used the same settled approach and independent copies. All had 0.4 ms driver probes, warm blobs with none refused, no flagged rows and no unowned samples. The images at both ends of each walk showed the room, lighting, reflections, shadows and HUD. Small differences in framing and pose prevent a pixel comparison.

| Walk in order | Presents | FPS / matched | 1% low | p95 / p99 / worst ms | Draws | Idle ms |
|---|---:|---:|---:|---:|---:|---:|
| Control 1 | 567 | 41.05 / 40.94 | 32.03 | 27.43 / 28.90 / 33.60 | 8410 | 1.860 |
| Combined 1 | 573 | 41.29 / 41.34 | 33.71 | 27.19 / 29.07 / 30.38 | 8489 | 2.341 |
| Combined 2 | 571 | 40.76 / 40.71 | 32.48 | 28.59 / 30.13 / 32.04 | 8482 | 2.454 |
| Control 2 | 537 | 38.94 / 38.93 | 32.74 | 29.07 / 30.16 / 31.14 | 8407 | 2.706 |

The [reversed comparison](../../tools/house_match.py#L99) averaged 39.995 and 41.028 FPS. Mean frame times were 25.021 and 24.374 ms, p95 28.252 and 27.891 ms, p99 29.532 and 29.602 ms. All eight matched sections were faster on average with the combined changes. Both trials had more draws than either control. Idle averaged 2.283 and 2.398 ms. The difference of 1.034 FPS was smaller than the control spread of 2.118 FPS. Every one of the 2,248 intervals exceeded 16,667 µs. Evidence SHA-256 `93be73776384631e4e8a3dcfdfc9dcd7712e80864b8ad335479772329e503c88` includes the three precompiles and the failed setup, excluding the separately digested profiles.

### Shader changes alone

The second comparison reused Control 2 as its first run. It continued immediately with two trials without clock reuse and then Control 3. The two comparisons thus share a control. Comparing trial means across them cannot isolate the clock change. The second shader-only run took 140 seconds to reach the world before setup. The driver probes were all 0.4 ms with 5,776 control and 5,785 trial blobs loaded and no misses or refusals. Each scored route passed the same checks with no flagged rows or unowned samples. The endpoints retained the same visible features. Source and seed checks passed.

| Walk in order | Presents | FPS / matched | 1% low | p95 / p99 / worst ms | Draws | Idle ms |
|---|---:|---:|---:|---:|---:|---:|
| Control 2 | 537 | 38.94 / 38.93 | 32.74 | 29.07 / 30.16 / 31.14 | 8407 | 2.706 |
| Shaders 1 | 552 | 39.48 / 39.53 | 32.04 | 28.38 / 30.06 / 32.17 | 8459 | 2.783 |
| Shaders 2 | 571 | 40.78 / 40.86 | 31.94 | 27.71 / 30.03 / 34.89 | 8462 | 2.495 |
| Control 3 | 563 | 40.76 / 40.74 | 33.51 | 27.33 / 28.84 / 31.08 | 8507 | 2.101 |

The controls averaged 39.85 FPS, 25.107 ms per frame, 33.12 FPS at the 1% low and 2.404 ms idle. The shader trials averaged 40.13 FPS, 24.927 ms per frame, 31.99 FPS at the 1% low and 2.639 ms idle. Five of eight matched sections were faster. The 0.28 FPS difference is within the 1.83 FPS control spread. Evidence SHA-256 `64e3e07e364aa97645df4a147567c2de05903862cd6fdfc93e727f9c100ac24f` covers these four walks.

Keep all three experiments off by default. All 3,934 unique scored intervals exceeded 16,667 µs. Even the combined arm needs another 7.71 ms per frame on average. The clock path removes a signal, but these trials did not establish shorter gaps. The shader forms merit a focused replay of the lighting phase with matched dispatch sizes and ray counts, including `39f0e9aeb156a61c` and `5cf00dc39042edaf` separately. To target the longer pre-send intervals, compare the final recording worker's callback costs in phases 67 and 76 against the next send with [clock bounds](idle.md). Recheck full frame times alongside active work and idle.

## Lighting register pressure and late recording workers

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. Both arms used release bench SHA-256 `71126ab3058a17d7acabee243ec066121ec654c6a031041002ab2bf7413b037b` and the same [walk preset](walking.md) on the 5950X and RX 9070 XT. Output was 2560×1440 with FSR 4.1 Quality, adaptive caching, eight workers and frame generation off. Neither arm requested mesh trimming, clock reuse or a separate CPU build. Reproduce the trial with these extra arguments to the [runner](../../tools/house_run.py). Omit them for the control.

```powershell
$selection='39f0e9aeb156a61c=27262976,87df99711607dd60=67108864,5cf00dc39042edaf=101187584,915ed81ea580a276=67108864,34fb51b8a0312e82=33554432,f0c91b4d2578f5bf=33554432,5a51983c7d66607b=33554432,9938c251a313fe28=33554432'
$trial=@('--set','VINT_RECORDER_SIBLINGS=1','--set','VINT_TABLE_RECORDS=1','--set','VINT_ROOT_SPANS=1','--set',"VINT_SHADER_TUNE=$selection")
```

The [eight-program selection](shader-translation.md) combines the lower scratch version of `39f0`, selective broadcasts for `87df` and `915e`, the three-pass form of `5cf0` and four earlier UMax forms. The [descriptor and root paths](descriptors.md) target repeat work in the bind callbacks. The [placement policy](idle.md) separates helpers from actual graphics recorders without changing job placement or priorities.

### Detailed recording pair

Use `--mode profile --set VINT_RECORD_DETAIL=1` for both arms. This serializes the indexed heap pass and adds timing overhead. Keep these walks separate from scores. Both loaded 5,776 blobs with no misses or refusals, had a 0.4 ms startup probe, no missing sends or non-ready pipeline intervals, and one FSR evaluation from 1712×960 to 2560×1440 in each present interval. No resets, generated frames or missed commands. The control and trial images retained the character, wood surfaces, lamp, cast shadows, window glow, floor reflections and HUD. Different poses and camera positions limit this check.

| Per present unless noted | Control | Trial |
|---|---:|---:|
| Presents | 529 | 553 |
| Graphics lists | 128842 | 135143 |
| Active graphics, ms | 20.627 | 20.067 |
| Dispatches, ms | 9.688 | 9.186 |
| Mesh draw labels, ms | 6.326 | 6.338 |
| Lighting phase, ms | 6.313 | 5.945 |
| Compute `39f0`, ms | 0.626 | 0.371 |
| Compute `5cf0`, ms | 0.329 | 0.279 |
| Compute `87df` and `915e` together, ms | 0.668 | 0.652 |
| Gaps between graphics lists, ms | 5.346 | 5.157 |
| Within submissions, ms | 0.994 | 1.002 |
| Before send at both clock bounds, ms | 2.147–2.259 | 1.656–1.817 |
| Independently observed idle, ms | 2.115 | 1.689 |
| Last recording peer, ms | 0.916 | 0.407 |
| Phase 67 share, ms | 0.346 | 0.091 |
| Phase 76 share, ms | 0.241 | 0.010 |
| Phase 78 share, ms | 0.218 | 0.283 |

The [clock sensitivity check](../../tools/idle_budget.py#L198) bounded timestamp shifts to 13,839.25–13,915.50 and 13,834.00–13,919.75 µs. The last peer estimate stayed constant at both endpoints. The phase breakdown covered 0.916 and 0.399 ms. Modelled exposure to 20% shorter callbacks fell from 0.362 to 0.101 ms, including table exposure of 0.238 and 0.062 ms. These costs overlap. Do not add them to idle or graphics gaps.

All eight trial workers moved onto processors 16, 18, …, 30 with helpers on 17, 19, …, 31. Of the late phase 67 and 76 lists, 107/136 and 16/56 respectively started on 16 or 18. Median late phase 67 callback time fell from 7.167 to 5.163 ms, with median thread cycles per elapsed microsecond up from 1,718 to 3,391. Phase 76 fell from 7.418 to 5.995 ms with only eight late lists left in the trial. The slowest worker is a changing sample.

Profile evidence digests in control and trial order are `8bd4648f25d12a1306fc9f352164a46fc4e82eda889cd8ea32975d2f95b7275f` and `1fcac8bdb9cafc796089153e7be686649a6f8567b7a01ad972c0668775ee7d82`.

For a second comparison, pair fresh complete lists across the two captures at the same phase, group size and member index. Require the [10% test](../../tools/record_budget.py#L22) for calls, binds and stages. In order of completion, choose the nearest unused trial sample by fractional progress in the timed interval. Include both late and on-time workers. The following values are arithmetic means per matched list. Different CPU numbers at the ends of a recording indicate a move. Same endpoints cannot rule one out.

| Phase | Pairs | Callback ms | Table ms | Span ms | Changed processor |
|---|---:|---:|---:|---:|---:|
| 67 | 472 | 4.514 → 4.215 | 2.485 → 2.235 | 7.895 → 7.506 | 30.9% → 14.0% |
| 76 | 499 | 4.284 → 3.949 | 2.820 → 2.557 | 7.039 → 6.402 | 28.3% → 9.2% |
| 78 | 527 | 0.490 → 0.466 | 0.220 → 0.208 | 3.085 → 2.812 | 30.0% → 12.9% |

The mean thread cycle counts rose from 22.3 to 25.3 million and 19.3 to 21.5 million for phases 67 and 76. Less elapsed time could reflect more consistent access to the CPU. This pair cannot separate placement from changes to the recorded work. Similarly, both `87df` and `915e` appeared once per present, but `87df` fell from 0.501 to 0.417 ms while `915e` rose from 0.167 to 0.235 ms. The register reduction alone does not establish an execution time gain.

### Reversed pairs with timing probes off

Both trial runs promoted exactly eight workers. Each of the four walks loaded all 5,776 blobs with 0.4–0.5 ms startup probes. No unowned intervals or flagged rows. Each walked 14.41–14.59 m at 1.05 m/s. All source and seed checks passed. The score endpoint images showed no obvious missing geometry, lighting or HUD. Small pose and camera differences preclude pixel equality.

| Walk in order | Presents | FPS / matched | 1% low | p95 / p99 / worst ms | Draws | Idle ms |
|---|---:|---:|---:|---:|---:|---:|
| Control 1 | 566 | 41.07 / 41.01 | 32.39 | 27.34 / 29.68 / 31.61 | 8246 | 1.854 |
| Trial 1 | 587 | 42.49 / 42.41 | 34.26 | 26.50 / 28.23 / 30.12 | 8372 | 1.268 |
| Trial 2 | 573 | 41.20 / 41.28 | 32.59 | 27.46 / 29.35 / 31.50 | 8405 | 1.814 |
| Control 2 | 559 | 40.12 / 39.94 | 31.76 | 28.27 / 30.34 / 35.06 | 8507 | 2.172 |

The [reversed comparison](../../tools/house_match.py#L99) averaged 40.592 and 41.846 FPS (+3.09%), 24.639 and 23.903 ms per frame, 27.801 and 26.984 ms p95, 30.013 and 28.790 ms p99. Idle fell from 2.013 to 1.541 ms. Mean draws rose 0.14%. Both trials beat both controls and all eight sections improved on average. The gain of 1.254 FPS exceeds the 0.947 FPS control spread but is close to the 1.288 FPS trial spread. Keep the [launcher trial](launcher.md) optional pending a second independent comparison. All 2,285 intervals exceeded 16.67 ms. Even eliminating the 1.541 ms of idle would leave most of the 7.236 ms shortfall. Next isolate the largest lighting program at matched ray counts and measure the phase 78 interval outside callbacks before changing more table code.

The exact selection changed eight compute programs in the full replay with no validation status changes. Only the table-shifted program changed bindings. The precompile and four score captures in order have combined evidence digest `1ede5afece8416ca8a0bdc9734875a0a909ed8a14344ef80fb9ed9c87333bed3`.

## Screen probes and phase 78

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. Release bench SHA-256 `3f54a3391f492c6de46f1679da4a74f553624216906eef25595fe40629856ab6`. All walks used the same private cache and separate save copies on the 5950X and RX 9070 XT, at 2560×1440 with FSR 4.1 Quality, adaptive retained mips, eight workers and frame generation off. Compare against the previous four-switch trial, including table records and root spans. Change only the following together.

* Add [short exits](shader-translation.md) to screen probe preparation. Replace `39f0e9aeb156a61c=27262976` with `39f0e9aeb156a61c=295698432` in the eight-program selection. The only bytecode change across 19,103 unique programs was this compute shader. Every binding digest and validation outcome matched. The 93,566-job precompile finished in 205 seconds. Its captured signed bytes and root signature matched the offline compilation inputs.
* Set [`VINT_RT_RECORD_BATCH=1`](rt-lighting.md) and change [`VINT_RECORDER_SIBLINGS`](idle.md) from 1 to 2. In all trial processes, eight graphics workers moved to logical processors 16, 18, …, 30. Helpers stayed on 1, 3, …, 15. Ordinary jobs retained processors 0–15.

### Traces with recording details

The trial ran first with `--mode profile --set VINT_RECORD_DETAIL=1`, followed by the control. That mode serializes the indexed heap pass. Per-frame measurements exclude the startup period. Process totals include startup. Both probes were warm with 5,776 blob hits, zero missing sends, zero non-ready pipeline wall time and zero missed commands. Each original interval contained one 1712×960 to 2560×1440 FSR evaluation. No resets or generated frames. The trial's 10,974 top-level builds included 1,502 new instance table uploads and 7,970 subsequent reuses over the process lifetime. No build refusals, allocation failures or short scratch spans in either arm.

| Per present unless noted | Control | Trial |
|---|---:|---:|
| Presents | 529 | 546 |
| Active graphics, ms | 20.287 | 20.472 |
| Lighting phase, ms | 5.981 | 5.921 |
| Screen probe preparation, ms | 0.371 | 0.348 |
| Phase 78 GPU work, ms | 0.791 | 0.755 |
| Gaps between lists, ms | 5.703 | 4.754 |
| Before send at both clock bounds, ms | 2.071–2.271 | 1.093–1.240 |
| Independently observed idle, ms | 2.107 | 1.108 |
| Last recording peer, ms | 0.470 | 0.181 |
| Phase 78 part of last peer, ms | 0.313 | 0.147 |
| Phase 78 delayed lists | 205 | 85 |
| Median prior close to reset on delayed lists, ms | 9.927 | 9.371 |
| Median prior close to reset on other lists, ms | 9.260 | 8.167 |
| Median delayed reset to close, ms | 2.729 | 2.792 |
| Median delayed callback time, ms | 0.436 | 0.454 |

Clock sensitivity spans were 13,837.00–13,922.25 µs and 13,834.25–13,935.25 µs. Both endpoints gave the same last-peer result. The interval before reset shortened and fewer phase 78 lists delayed a submission, while the remaining late sample had slightly longer recording spans. Group membership changed, and prior-close timing includes other work and possible polling. This pair cannot attribute the change to one component. The shader's lower static scratch instruction count also cannot establish dynamic memory traffic. Profile digests, control then trial, are `04d6b8cca7ade5661c6d4a91fb2eadc5bd6406af2a2822c2e69cd59ace57dc8f` and `fd82d9bfef64fe65dde6a68cf995952696d65075361c98fab0fe8a52533200c0`.

### Timing off, control then trial then trial then control

| Arm | Presents | FPS | Matched FPS | 1% low | p95 ms | p99 ms | Worst ms | Draws | Idle ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Previous 1 | 572 | 41.54 | 41.56 | 34.46 | 26.88 | 28.68 | 29.32 | 8,361 | 1.641 |
| Trial 1 | 611 | 43.97 | 44.04 | 34.51 | 25.81 | 27.81 | 31.07 | 8,393 | 0.170 |
| Trial 2 | 608 | 43.50 | 43.59 | 34.81 | 26.01 | 28.38 | 29.36 | 8,195 | 0.669 |
| Previous 2 | 565 | 40.65 | 40.64 | 29.95 | 28.62 | 31.25 | 37.73 | 8,426 | 2.104 |

The [reversed comparison](../../tools/house_match.py#L99) averaged 41.10 → 43.74 FPS (+6.43%), 24.336 → 22.865 ms, 32.20 → 34.66 FPS for the 1% low, 27.749 → 25.910 ms p95 and 29.968 → 28.094 ms p99. Independent idle fell from 1.872 to 0.419 ms. Both trials exceeded both controls. All eight matched sections improved on average. No scoring flags or obvious missing work in the start and end references. Mean draws fell 1.19% and animated scenes differed, so keep the [trial](launcher.md) optional. All 2,356 presents exceeded 16.67 ms. The trial still needs 6.20 ms per frame. Combined precompile and score evidence digest `4a5142354f96b5389f940de2d39387e5df966ed5f2d768d01f61b6fbe2e01d20`.

## 4K Native AA and Smooth pacing

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. Release bench SHA-256 `cfad358bec7788de8fef8f0cdecac9923c553b1c982eda0b22c02c351fa318e3` includes expanded F9 startup. Keep the five trial switches above, complete compilation, eight workers, adaptive mip retention, a 60 FPS cap and frame generation off. Use the [named walk presets](walking.md) on the same Ryzen 9 5950X and RX 9070 XT with a private warm cache. No direct comparison to the 1440p runs. The native input alone has about five times as many pixels.

### Series X

The first `--preset 4k-native` profile created two missing pipeline blobs during the process. The timed diagnostic had no non-ready pipeline time or missing sends. It recorded 294 original frames with 294 FSR 4.1.2 evaluations at 3840×2160 in and out, zero generation, missed commands or resets. Active graphics averaged 46.803 ms, of which 21.899 ms was lighting, 7.705 ms mesh drawing across phases and 0.885 ms phase 78. These categories overlap. Gaps totalled 3.349 ms with zero attributed to unsent work by the GPU trace. Treat this as diagnostic only.

The separate timing-off walk loaded all 5,780 pipeline blobs. Expanded F9 in the reference pictures confirmed Smooth and Native AA 1.00×. Over 274 presents in 13.83 s the run measured 19.82 FPS (19.88 matched), 16.55 FPS for the 1% low, 50.449 ms mean, 56.223 ms p95, 59.435 ms p99, 61.794 ms maximum and 0.127 ms independent idle. Mean draws 8,239, zero flagged buckets. Every interval exceeded 33.33 ms. Two timed VRAM recovery sweeps reported 13,412 and 13,422 MiB in use against 12,207 MiB of budget. Neither released retained mip bytes or empty heaps. This establishes pressure without measuring its contribution to frame time. Combined diagnostic and timing-off digest `d517cc6115a5f6430c4a89e18e91c5729d2c7eda7a88754a5fd23d2aef476fbd`.

### PS5 Pro

The new default `--preset 4k-native-pro` uses the [PS5 Pro graphics profile](launcher.md) on the Series X device model. Explicit Native AA replaces the profile's Balanced default. The first diagnostic stopped before timing at the chair, 0.76 m left of centre. The unscored sofa approach now uses motion feedback on a wider range of starting positions. The timed circuit and scoring thresholds are unchanged.

All 47 Pro graphics fields in the runtime log matched their [profile values](../../crates/vint-hle/src/settings/ps5_pro.rs). The settings digest was `d22da14085a02595d1d06ba66cf4bec25d876844498d0d2fde383159e3dd1e52`. The expanded panel showed PS5 PRO (SERIES X), RT on, FSR 4 (4.1.2), Native AA 1.00×, 3840×2160 to 3840×2160, generation off and Smooth at both ends of the scored walk. All 5,782 blobs loaded, with no startup flags. The save and seed hashes matched before and after.

The timing-off walk covered 15.10 m in 14.13 s, 0.18 m maximum cross-track error, 234 presents and 8,377 draws per frame on average. It reached 16.57 FPS (16.56 matched) with a 14.63 FPS 1% low, 60.342 ms mean, 66.186 ms p95, 67.921 ms p99 and 68.895 ms maximum. No flagged buckets. Every interval was longer than 33.33 ms. Independent idle averaged 0.110 ms. Three [VRAM sweeps](../../crates/vint-gpu/src/cardmem.rs) reported 13,837–13,847 MiB used against a 12,130 MiB budget, with zero retained mip bytes and empty heap bytes released. Neither profile has a reversed pair at 4K. Differences include the console detail settings, route and memory pressure.

The successful separate Pro profile had 5,782 warm blob hits, 240 presents, one native 3840×2160 evaluation per interval, and zero generated frames, resets, missed commands, missing sends or pipeline waits. Active graphics averaged 57.572 ms. Total time between lists was 2.876 ms, with 0 ms attributed to lists waiting for submission. Phase 78 used 0.960 ms on the GPU. A zero unsent figure in this workload does not establish the absence of late peers on lighter workloads.

| GPU measurement, ms per frame | Series X | PS5 Pro |
|---|---:|---:|
| Draws | 14.024 | 23.456 |
| Mesh draws within draws | 7.705 | 15.774 |
| Dispatch | 27.626 | 28.798 |
| Lighting phase | 21.899 | 23.263 |
| Screen probes `39f0e9aeb156a61c` | 1.184 | 1.181 |
| Compute `87df99711607dd60` | 1.316 | 1.680 |
| FSR runtime | 1.615 | 1.622 |

The phase and individual program times overlap with draw and dispatch totals. The 4K Pro score exceeds the 60 Hz budget by 43.68 ms per frame. Focus next on mesh and pixel work in phases 67 and 76 and lighting dispatches at matched coverage, ray counts and quality. Profile differences alone cannot separate shader execution from residency effects or establish what disabling VRS costs. Combined Pro diagnostic and score digest, in that order, `ba4d8c59aca8c33a35c8dc1db9466af063fd2b109eaf470800da160233818416`.

## 16 GB sharing at 4K PS5 Pro

On 26 December 2026, using base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes, release `cfad358bec7788de8fef8f0cdecac9923c553b1c982eda0b22c02c351fa318e3`, we tested [render memory sharing](memory.md) on the RX 9070 XT. The [walk](walking.md) retained the eight lighting selections with short exits, the recording changes, PS5 Pro detail, 3840×2160 FSR 4 Native AA, generation off, Smooth 60 and expanded F9. `VINT_ALIAS_SHARE` was the only switch that differed. Use `--set VINT_ALIAS_SHARE=0` for separate allocations and `--set VINT_ALIAS_SHARE=1` for shared.

| Successful run in order | Presents | FPS | Matched FPS | 1% low | p95 ms | Draws/frame | Local MiB |
|---|---:|---:|---:|---:|---:|---:|---:|
| Separate | 234 | 16.57 | 16.56 | 14.63 | 66.19 | 8,377 | 13,821 |
| Shared | 330 | 22.96 | 22.93 | 18.97 | 48.46 | 8,367 | 11,563 |
| Shared | 338 | 23.09 | 23.21 | 18.11 | 48.64 | 7,916 | 11,530 |
| Separate | 250 | 17.06 | 17.08 | 13.70 | 64.01 | 8,406 | 13,636 |

The [reversed comparison](../../tools/house_match.py#L99) reported 16.82 → 23.02 FPS (+36.9%), 59.48 → 43.44 ms mean, 65.10 → 48.55 ms p95 and 68.63 → 52.97 ms p99. All eight matched sections improved. Mean local memory fell 2,182 MiB, from above the 12,130 MiB budget to below the observed 12,040–12,104 MiB budgets. All four runs loaded 5,782 blobs with no unowned frames or flagged rows. The second shared run deviated by up to 0.50 m and drew fewer objects. The first pair differed by just ten draws per frame. One other shared attempt left the route and one separate attempt timed out in setup at about 6.6 FPS. Neither contributed a score. Digest for the four completed walks in table order `63f3871a95a11b4053a313e529e7df816c78002716eea485e842cd24f712404c`.

The indoor captures show no obvious missing geometry. They cannot rule out the reported grass and water tint at night. The [16 GB default and override](launcher.md) let users choose separate allocations in those scenes. All intervals exceeded 16.67 ms. The shared runs still require about 26.77 ms less work per frame on average to sustain 60 FPS.

### Lighting, mesh and placement trial

With sharing on, release `21f4f7d0c3c47c2e03f528d63c097ae99f6c6add14340fdff19818434c8b9721` added the [zero-pair and mesh experiments](shader-translation.md) and [optional placement search](memory.md). The first four shader masks became 832569344, 603979776, 638058496 and 603979776 respectively. The mesh selection used the top 150 pairs by paired draw time from the initial Pro diagnostic. The other four lighting programs and recording switches stayed fixed.

Offline gfx1201 compiler results on the actual compute bytecodes follow. These figures describe generated code. They cannot measure runtime memory traffic.

| Compute | VGPRs before → after | Scratch bytes before → after | ISA bytes before → after |
|---|---:|---:|---:|
| `39f0` | 256 → 256 | 1,936 → 1,952 | 575,460 → 541,820 |
| `87df` and `915e` each | 145 → 159 | 0 → 0 | 51,928 → 50,744 |
| `5cf0` | 192 → 192 | 0 → 0 | 83,364 → 81,836 |

The first 637-member heap shrank by 11.625 MiB. Both later 638-member layouts were unchanged. During world setup the combined diagnostic reported device removal (0x887A0006), without breadcrumbs identifying the fault. A follow-up was stopped before timing. There is no performance score for this combination. The offline validator checks do not establish hardware stability. Keep these switches off. The desktop override list excludes mesh selection and both packing switches. The four-mask change failed to reduce register pressure. For any further investigation, isolate the failing draw or dispatch in a debug-layer replay before timing. Only `5cf0` reduced code size without increasing either register use or scratch.

### Verification with sharing and the existing shader selection

The same release completed the 93,566-job preparation, diagnostic and scored walk with sharing enabled, the earlier eight-program selection, ordinary mesh linking and the original placement order. All 53 checked graphics and pacing values matched. Both runs loaded all 5,782 blobs. The diagnostic recorded 314 unique native 4K evaluations for 314 presents, no generated frames, missed work or resets, and no missing submission times among 76,120 lists. Graphics averaged 41.247 ms active, including 22.014 ms dispatch and 13.976 ms draw. Mesh draws accounted for 7.854 ms. The lighting phase took 18.535 ms, screen probes 1.165 ms and phase 78 took 0.808 ms. The 2.741 ms between operations included zero time classified as unsent. These overlapping measures include changes in residency and scene coverage. They cannot establish a shader speedup.

The clean walk covered 15.11 m in 14.14 s with 0.23 m maximum cross-track error. It recorded 330 presents, 8,276 draws per frame, 23.34 FPS (23.39 matched), a 19.50 FPS 1% low, 42.85 ms mean, 47.59 ms p95, 50.38 ms p99 and 52.54 ms maximum. Local usage averaged 11,627 MiB against a 12,310 MiB budget. No flagged rows or unowned intervals. All intervals exceeded 16.67 ms. This single verification run does not establish a further gain over the shared pair. Lighting alone exceeds the budget, so focus on lighting and mesh execution at matched coverage before pursuing more worker scheduling changes. Digest in preparation, diagnostic and score order `466766e0c56227aa4ccdcd35e30792f266ed82cd00a50a208048f0abc710af3e`.

## 27 December 2026, 4K memory and upload experiments

Reviewed base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes. The RX 9070 XT, Ryzen 9 5950X and [first-circuit runner](walking.md) used PS5 Pro, 3840×2160, FSR 4.1 Native AA, Smooth 60, no generated frames and expanded F9. Both arms kept sharing, the previous eight-program selection with short exits, `VINT_RT_RECORD_BATCH=1`, `VINT_RECORDER_SIBLINGS=2`, `VINT_TABLE_RECORDS=1` and `VINT_ROOT_SPANS=1`. All 53 checked settings matched. The desktop launcher and OSD are being worked on separately.

Release bench `d1433f0e5269e5d2d374f79f4d4ee6b3568181e29cc6441f5567c994f6382b0c` completed 93,566 precompile jobs. The trial added [late texture reuse](memory.md) via `VINT_MIP_REUSE=1` and [upload changes](copy.md) via `VINT_UPLOAD_SPANS=2` and `VINT_UPLOAD_RECLAIM=1`. Both screens loaded 5,782 blobs with a warm 0.4 ms probe. Neither hit the cap or reported a flagged bucket. Both completed on the first attempt.

| First circuit | Presents | FPS | 1% low | p95 ms | Draws per frame | Local MiB |
|---|---:|---:|---:|---:|---:|---:|
| Control | 315 | 22.66 | 17.48 | 51.33 | 8,131 | 11,974 |
| Trial | 312 | 22.83 | 18.61 | 49.23 | 8,388 | 11,973 |

The +0.71% screen difference with +3.16% draws is inconclusive. Both processes created seven 16 MiB local arenas. No late texture hit was logged. Their overlap is covered by a forced [test](workload.md) and needs a streaming-heavy route to establish frequency. Keep the existing [residency tiers](../../crates/vint-gpu/src/residency.rs) for lighting targets and card buffer heaps. Raising every allocation's priority would remove the distinction between active targets and cold streaming data.

A separate `--mode profile --set VINT_UPLOAD_PROFILE=2` run verified 6,531 writes in 325 presents. The journal shortened 3,147 with zero missed changes and zero failed reads. Eligible logical writes averaged 19.532 MB per present and staged 12.967 MB. These are absolute counts including the pre-existing partial upload path. A full CPU image comparison found an average 1.018 MB between the first and last changed pages. All sampled 3 MiB writes matched their previous bytes, yet they staged 3.146 MB per frame. This justified revisiting exact comparison only for tracked large full rewrites. The earlier all-object prototype spent more CPU time than it saved.

### Repeated full uploads and settled walks

The [offscreen workload](workload.md) checked the copy route separately with `VINT_UPLOAD_MATCH=1`, `VINT_UPLOAD_RECLAIM=1` and `VINT_UPLOAD_SPANS=2`. At graphics queue thresholds of 0, 2,048 and 16,384 KiB it matched 20 GPU snapshots (80 MiB) per process with 36, 28 and 20 copy signals respectively. This included both local and system upload memory. The replay checks the single-page copy left on an identical write and a later change to the same object.

Seven-sample release workload medians follow in milliseconds, with switches cleared by the runner. The control replay used `7044a2aaded1d9403c8b3a03920f375a5f4dafc696d887e470e1db10f4cdaebb` and the final test executable used `e4d9647066ca6a3fc55d166ad0e343914c250011a02fe1eff4bdde7159dd227f`. Recording varied from 7.65 to 11.48 ms on an intermediate build during concurrent development. These are regression checks for ordinary paths and give no gameplay speedup estimate.

| Workload | Descriptors | Copies | Uploads | Recording |
|---|---:|---:|---:|---:|
| Control replay | 23.48 | 8.21 | 29.97 | 6.90 |
| Final test | 23.11 | 8.12 | 28.11 | 5.98 |

The settled pair used a single release `6f337eb30619e3d6968dd815168048988c2075676989b760c386f07c2df8d41c`. The trial ran first with the three switches above plus `VINT_UPLOAD_MATCH=1`. The control used the normal 64 KiB journal and none of the new switches. Both matched the 53 checked settings and passed the scored circuit and save verification with no flagged buckets. Their warm probes took 0.5 ms. The separate retrospective first-circuit check rejected the control's setup crossing (105 ms marker discrepancy), so no first-circuit comparison is drawn from these two runs.

| Settled | Presents | FPS | 1% low | p95 ms | Draws per frame | Local MiB |
|---|---:|---:|---:|---:|---:|---:|
| Control | 317 | 22.66 | 16.83 | 51.39 | 8,299 | 11,940 |
| Trial | 321 | 22.82 | 18.61 | 49.89 | 8,394 | 12,031 |

Three periodic [host copy reports](../../crates/vint-gpu/src/host.rs#L17262) ending in the scored window averaged 22.93 MiB per frame for the control and 14.45 for the trial (−37%). These samples include the host's other copy runs and can straddle the window. Both retained 112 MiB of local staging arenas. The trial logged at least 11 GiB skipped before pruning over the whole session, with no late mip hits. None of these counts measures total VRAM bandwidth. Four walk captures showed the expected room, character and lighting at different camera poses. They cannot establish pixel equivalence.

All intervals exceeded 16.67 ms. The +0.69% FPS difference with +1.16% draws and about 91 MiB more local usage does not warrant a default change. Before reconsidering, isolate exact matching against the same fine journal and arena settings in reversed pairs with a streaming-heavy route as a second check.

A separate level 1 profile on the trial logged 13.313 MB staged per present, including 5.360 MB for buffer objects and 7.953 MB for taken resources. No full 3 MiB sends remained in the measured interval. The earlier level 2 audit logged 22.318 MB total including 7.958 MB taken. The different instrumentation, builds and route samples preclude a CPU time comparison. All 314 trial presents had one unique 3840×2160 to 3840×2160 evaluation, zero generated frames, no missed commands and no resets. The log matched all 75,897 graphics lists to sends.

| Diagnostic, ms per present | Active GPU | Lighting phase | Mesh draws | Unsent gaps |
|---|---:|---:|---:|---:|
| Earlier level 2 audit | 41.34 | 18.47 | 8.09 | 0.40 |
| Trial level 1 | 41.91 | 18.78 | 7.91 | 0.10 |

Lighting alone exceeds the 60 Hz budget. The trial still needs about 27.2 ms less work per settled frame. Prioritize GPU access patterns inside lighting and mesh programs before more submission tuning. For the remaining taken bytes, identify GPU writers and intervals of exclusive CPU ownership before considering any narrower transfer. The new [staged descriptor diagnostics](descriptors.md#staged-slot-release-diagnostics) are separate from these bench runs.

## 27 December 2026, 4K shader address costs

Reviewed base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes on the same RX 9070 XT and Ryzen 9 5950X. The previous 314-present trace attributed 1.619 and 1.413 ms per present to compute programs `2dc364df5d3278b8` and `5cf00dc39042edaf`. Grouping mesh draws by producer identified 24 programs whose draws took 4.711 ms. The combined 7.74 ms includes all the work in those dispatches and draws. Even eliminating all of it would leave about 36 ms of the previous settled frame. Only a fraction can be recovered through addressing changes.

[Offline replay](shader-translation.md#shared-address-bounds-for-scalar-reads) compared the existing eight-compute selection, shared bias with proven offsets, and that combination with wide scalar reads. All three configurations validated all 33 targeted shaders (nine compute and 24 mesh), with identical binding digests. The fourth replay of the mixed selection reproduced the individual candidates for 26 stages and the control for the rest. Translator fingerprint `6a9550b9d3b4762bd3094e4396982689a93b9a907108e10160e87b83b5d21ede`. Counts below come from the offline gfx1201 compiler using the corresponding recorded root signatures. They are static, without frequency or cache information.

| Compute | Bias trial width | Scalar buffer loads | Scalar memory waits | SGPRs | VGPRs | Scratch bytes | ISA bytes |
|---|---|---:|---:|---:|---:|---:|---:|
| 2dc3 | Wide | 126 → 96 | 121 → 94 | 101 → 90 | 70 → 70 | 0 → 0 | 34,636 → 31,704 |
| 5cf0 | Wide | 174 → 160 | 166 → 163 | 103 → 103 | 192 → 192 | 0 → 0 | 83,364 → 81,368 |
| 87df | Wide | 380 → 355 | 237 → 258 | 100 → 103 | 145 → 144 | 0 → 0 | 51,928 → 48,864 |
| 39f0 | Existing wide | 147 → 146 | 547 → 546 | 103 → 99 | 256 → 256 | 1,936 → 1,952 | 575,460 → 519,700 |

Only the first two compute variants went into the mixed selection. The other two increased waits or scratch. For mesh, four producers (`cf43bdbfc75c9296`, `b7a81f5b96f4ca93`, `53a2a19cf91c6088`, `ba8d52f4ea1a1bac`) reduced the raw load count with identical total dword masks. The other 20 would have requested additional components. They kept ordinary widths. All 24 used the shared bias and proven offsets. In the combined mesh DXIL, raw loads fell from 6,362 to 6,271 for 8,411 requested words in each arm. References to the host byte cap fell from 6,362 to 2,783. Counts of mesh vertex and primitive exports, index emission, output count calls, barriers and raw and texture stores were unchanged per program. This says nothing about actual VRAM bytes or frame rate.

The release bench executable was `b328d1ddca347ff1edba949b763c17d3cf144c8e06f5ce937e2b673d72429425` in both arms. Both used the 4K PS5 Pro walk with FSR 4.1 Native AA, FG off, Smooth 60, expanded F9, alias sharing and ordinary upload settings. The baseline used the eight compute masks from the previous trial with `VINT_RT_RECORD_BATCH=1`, `VINT_RECORDER_SIBLINGS=2`, `VINT_TABLE_RECORDS=1` and `VINT_ROOT_SPANS=1`. Only `VINT_SHADER_TUNE` changed. The trial used 1084227584 for `2dc3`, 1185415168 for `5cf0`, 1084227584 for the four wide mesh producers and 1075838976 for the remaining 20.

The remaining 20 producer IDs, selected from the earlier trace, follow.

```text
89a622617919c92a ff2afa5e9a460ff0 5bd95fdec765c0d6 ea2eadde55090b27
ef5409053e14aa82 3a087a87f2a2ad3c 649aa1b64998a5f2 adc5c689b0552cc2
8f690b0f5dbbce02 df4b2c7798c14c90 f841ad74ec6e7367 db875f50a166bd91
0a2ea81ca59d6510 fe660f2d6d57de76 9bfc2a16c35cb95b a657e35ddede6595
9b330a4c15bc3e97 244ca58c13650317 792314eae4f7da77 41746154e1045330
```

The [release workload](workload.md) passed all eight checks. Seven-sample medians in milliseconds were 23.450 for descriptors, 8.083 for copies, 27.750 for uploads and 5.709 for recording. The workload clears shader tuning. It checks the ordinary renderer separately.

Both precompiles completed 93,566 jobs. The first control finished the circuit but missed one cached pipeline blob. The runner rejected it. The subsequent control and trial both passed [first-circuit screening](walking.md) with 0.4 ms driver probes, all 53 settings matched and no flagged rows or cap warnings.

| Screen | Presents | FPS | 1% low | p95 ms | Draws per frame | Local MiB |
|---|---:|---:|---:|---:|---:|---:|
| Control | 322 | 22.37 | 19.08 | 50.45 | 8,366 | 11,896 |
| Trial | 318 | 22.86 | 19.34 | 49.18 | 8,427 | 11,905 |

First-circuit FPS differed by +2.16% with +0.73% draws. Separate [GPU profiles](gpupasses.md) ran trial first. These are milliseconds per present. Lighting includes both selected compute programs and more. Mesh rows include the paired pixel work.

| Profile | Active GPU | Lighting | 2dc3 | 5cf0 | All mesh | Selected mesh | Unsent gaps |
|---|---:|---:|---:|---:|---:|---:|---:|
| Control | 42.018 | 18.741 | 1.607 | 1.419 | 7.966 | 4.575 | 0.117 |
| Trial | 41.604 | 19.009 | 1.534 | 1.332 | 7.702 | 4.483 | 0.148 |

Each selected compute program ran about once per present. The two together took 0.160 ms less, while all of lighting took 0.267 ms more. Selected mesh stretches per present varied from 620.25 in control to 594.83 in trial. Scaling each common pair's average stretch cost by the lower of its two occurrence rates gives 4.369 and 4.358 ms for 32 shared pairs. Different primitives and pixels per stretch can still confound that comparison. All 314 control and 319 trial frames had one native 4K evaluation with zero generation, resets or missed commands. All graphics lists had matching sends. The 99th percentile calibration error was 8.25 µs for each run.

The settled pair ran trial first using the same frozen executable and independent save copies. Both scored on their first attempt with all 53 checked settings matched, zero flagged rows and no startup issues.

| Settled | Presents | FPS | 1% low | p95 ms | Draws per frame | Local MiB |
|---|---:|---:|---:|---:|---:|---:|
| Control | 320 | 23.12 | 19.86 | 47.56 | 8,218 | 11,906 |
| Trial | 320 | 22.59 | 17.58 | 51.30 | 8,439 | 11,945 |

The trial was 2.30% slower with 2.70% more draws and a 3.74 ms higher p95. Spatially matched FPS was 23.15 versus 22.63 in the same order as the table. All intervals exceeded 16.67 ms. The control still needs about 26.58 ms less frame time to reach 60 FPS. Captures show the expected character, room geometry and lighting, with different camera poses that preclude a pixel comparison. The runner verified the source and seed after every gameplay attempt.

Keep the new path disabled by default. The first-circuit difference reversed and the timing of mesh draws was sensitive to mix. The next useful test is a compute-only selection for `2dc3` and `5cf0` compared against the original eight-program selection with mesh unchanged. Check phase 1 in matched profiles and use a reversed pair of settled pairs before changing any default. Use the prior control for independent lighting experiments.

## 27 December 2026, shader work across variants at 4K

Reviewed base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local edits. Release bench SHA-256 `61be61258a9c18bca0a8b5aa73076cee266034fe585a017d4894123e3e60555f`. The RX 9070 XT and Ryzen 9 5950X ran the 4K PS5 Pro walk with FSR 4.1 Native AA, Smooth 60, FG off, expanded F9 and 16 GB sharing on. Use the preceding address experiment's control with its eight-program selection, ordinary uploads, the same four recording and binding options and no trial overrides. Run [the sampled profile and independent timing reference](gpupasses.md) with the same seed and warm history. Keep lighting detail off.

The [report](../../tools/draw_work.py#L304) accepted both manifests. Both runs matched all 53 checked options. All 305 sampled and 318 reference presents had one unique 3840×2160 evaluation, no resets, zero generated frames and no missed commands. Camera angles differed. The images show the character, room and expanded overlay, but cannot establish pixel identity. The first reference attempt went off course on the setup return and was excluded. All three launches verified the original and seed unchanged.

### What reaches the pixel stage

The ordinary profile measured 41.798 ms active on the graphics queue, 19.004 ms in phase 1 and 0.081 ms in unsent gaps. That leaves 22.794 ms active outside phase 1, already 6.127 ms over the entire 60 Hz budget. Phase labels describe where work was recorded. Phase 11 includes classified gathers and raymarch reconstruction despite its water label. Pass those programs to the lighting investigation.

The work profile sampled 69,161 of 1,106,797 complete eligible stretches on 14,431 sampled lists. Its measured draw and compute stretches outside phase 1 occupied 21.200 ms per present, versus 18.139 ms in the independent reference. Their rates were 3,629 and 3,754 stretches per present. Clock calibration p99 was 7.50 and 6.75 µs. Exact phase and program combinations unique to each walk accounted for 0.279 and 0.151 ms respectively. Use the ordinary profile for costs. These are diagnostic timings only.

Group by the [private shader names](../../crates/vint-gpu/src/pipeline/created/audit.rs#L203) with `--names`. Each table row below is a different producer and pixel family combination. Both percentages weight the sampled batches by their MS invocations. Clip output means primitives from the clipper.

| Pipeline families | Reference ms/present | Samples | Zero PS | Zero PS and zero clip output |
|---|---:|---:|---:|---:|
| TransformD + DeferredTextured | 1.985 | 11,013 | 60.81% | 1.59% |
| PedTransformPreSkinD + DeferredPedTexturedNC | 0.657 | 221 | 3.73% | 0.16% |
| Transform + DeferredTextured | 0.479 | 2,386 | 73.17% | 4.62% |
| TransformSkinD + DeferredTextured | 0.375 | 2,365 | 52.61% | 1.96% |

The wider TransformD producer family included 55 sampled-walk program IDs and covered 2.211 ms in the reference. DeferredTextured included 99 IDs and covered 2.878 ms. Subtract their shared 1.985 ms once to get 3.104 ms. Even halving the cost of all these draws would recover only 1.55 ms in this profile. Across mesh batches explicitly paired with a pixel shader, 43.56% of sampled MS invocations came from stretches with zero PS invocations. Only 6.91% also had no clip output. Across the full report, the 213 phase and program combinations with 20 or more samples and every counter zero covered just 0.073 ms of matching reference time. There is little evidence for a broad empty-command optimization.

### Next tests

For the largest family, separate the geometry needed for depth from work on attributes used only by the pixel stage. Check depth and stencil state, alpha tests, UAV effects and reuse of transformed geometry across passes before moving work. A batch with zero PS invocations may still write depth. A draw with clip output may fail coverage or depth tests. Neither observation proves the work can be removed. Compare exact material pairs, mesh and PS invocation counts, and normal-profile time before any timing-off comparison. Keep lighting separate.

During precompile the [offline compiler workflow](lighting.md) collected 35 compute states across 32 program IDs selected by previous cost outside the lighting workstream. The bundled gfx1201 compiler reported no scratch or vector spills in any of them. The IDs accounted for 3.892 ms in this reference. Investigate repeated arithmetic in the two alpha-transmission blur kernels together (0.554 ms, 2,767,680 CS invocations per sampled stretch in each direction). The matrix kernel's 0.426 ms varied with 6.08 stretches per present in the reference versus 1.84 sampled-walk stretches per present. Check occurrence counts before crediting any shader change. The earlier 13-program trial on 25 December already included these three programs with compact math. Repeating that selection alone has little support. No rendering or performance default changed.

## 27 December 2026, earlier mesh checks at 4K

Reviewed base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes. The [recurrence report](gpupasses.md) on the preceding ordinary profile found 318 complete graphics intervals. First uses of a mesh program took 2.063 ms per interval. Later uses with only the same phase behind them took 3.662 ms. Uses with a prior occurrence in a different phase took 2.051 ms. These three buckets include the full draw and exclude partial intervals at the edges. The two largest phase pairs were 24 to 25 (0.456 ms) and 70 to 71 (0.246 ms). Phase 25 to 26 added 0.199 ms. Different shadow projections can prevent reuse even when program IDs match. Before caching results, compare argument records, instance and vertex ranges, transform inputs and resource versions across phases 70 and 71. Matching program IDs alone give no evidence of saved milliseconds.

For the visibility experiment, a batch with no PS invocations is insufficient evidence to skip a draw. The depth prepass itself accounts for 0.321 ms in mesh stretches. Material shaders with first-lane selection of heap resources can also depend on the participating lanes. Leave depth, stencil, coverage and rasterization intact. The [mesh pass](shader-translation.md) instead applies existing conditions earlier to attribute calculations, combines duplicate tests and removes repeated lane counting.

Release bench SHA-256 `ea9ca3e6fec1bfd58c2449618caeb580e582470280651375209e33937a5c5d89`. The 4K PS5 Pro walks used FSR 4.1 Native AA, Smooth 60, FG off, expanded F9 and sharing on the 16 GB RX 9070 XT. Keep ordinary uploads, `VINT_RT_RECORD_BATCH=1`, `VINT_RECORDER_SIBLINGS=2`, `VINT_TABLE_RECORDS=1` and `VINT_ROOT_SPANS=1`. Keep the 16-program lighting selection with `39f0e9aeb156a61c=2443182080` on both sides. Control `VINT_SHADER_TUNE` SHA-256 `22a4240255d6b5ded8937d93798dc430a6a0bf1791fc142e954f4c4036eb1e20`. For the trial append `=8192` selections for the 147 mesh producer IDs at or above 0.005 reference ms per present in the preceding report, in report order. Trial selector SHA-256 `034a394ddc70645f2775304cde31420c326e77b89b16f79a96956a89aeb0486f`. Their reference draws cover 7.500 of 7.799 ms including downstream work. Both precompiles completed 93,566 jobs.

The [shader audit](../../crates/vint-gpu/src/pipeline/created/audit.rs) validated all 147 programs in each configuration, with unchanged bindings. Total signed bytes fell from 4,259,020 to 4,203,220. Across the 12 highest-cost producers the disassemblies showed 3,506 to 3,496 raw loads, 622 to 603 conditional branches, 24 to zero population counts and 255 to 250 first-lane reads. Seven moved a load inside the vertex limit. Both sides had 24 index exports, 12 output-count calls, 409 vertex stores and 12 barriers. These are static counts. All eight CPU and offscreen workload checks passed.

First circuit, control then trial, gave 23.538 to 23.280 FPS, 19.894 to 18.809 FPS for the 1% low, p95 47.394 to 48.498 ms and 8,393 to 8,480 draws per present (+1.04%). Neither run reached the cap or flagged work. A low-priority CPU test may have overlapped the end of the trial. An additional launch during build activity failed the start check and was excluded.

## Output-sized presentation, 27 December 2026

At reviewed base `970d428` with the [presentation changes](frame-generation.md), release bench `073e5068c2de4792b7345958ba88da7e881fc696709d6f3cccdc5b109f5958ef` ran the 1440p Quality first circuit on an RX 9070 XT, SDR and frame generation off. Only `VINT_SWAPCHAIN_OUTPUT` changed. Both accepted runs loaded 5,994 blobs, with zero refusals, no flagged rows and no cap warning.

| Swap chain | FPS | 1% low FPS | P95 ms | Draws per present |
|---|---:|---:|---:|---:|
| 3840 × 2160 | 37.38 | 26.67 | 32.032 | 8,548.64 |
| 2560 × 1440 | 37.68 | 26.86 | 30.608 | 8,424.37 |

Draws changed by −1.45%. The first control attempt was excluded after a driver refusal rebuilt one pipeline in the private cache. The trial took 231 s to reach the world, well after [pipeline startup](pipeline-counts.md#translation-progress-during-startup). These screens are indicative. No settled comparison was completed and no throughput gain is claimed. The output default aligns the final layer and generation surfaces. See the [packaged HDR display measurements](capture.md#packaged-runner-verification).

## 28 December 2026, temporal GI and mask generation at 4K

Reviewed at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes. Both arms used release bench SHA-256 `2aa7f7c7ff425708b32fad0df73b2b7eb483e4e9aa872604a3d5c3232fdf4905`, Ryzen 9 5950X, RX 9070 XT, PS5 Pro, 3840 by 2160, FSR 4.1 Native AA, cap 60, frame generation off and unchanged adaptive retained mips. The control used handwritten gathers, placement and constant reuse (`VINT_NATIVE_GATHER=5`, `VINT_NATIVE_PLACEMENT=1`, `VINT_NATIVE_CONSTANTS=1`, `VINT_NATIVE_LIGHTING=0`). Change only `VINT_NATIVE_TEMPORAL` and `VINT_NATIVE_MASKS` from 0 to 1. See [contracts and replay coverage](hybrid.md#temporal-gi-and-material-masks).

| Walk | Mode | FPS | 1% low FPS | p95 ms | Draws per frame |
|---|---|---:|---:|---:|---:|
| Control | First circuit | 23.649 | 18.95 | 46.664 | 8,363.5 |
| Trial | First circuit | 24.055 | 19.43 | 46.317 | 8,298.4 |
| Control 1 | Settled | 23.488 | 19.97 | 46.892 | 8,319.3 |
| Trial 1 | Settled | 23.779 | 20.25 | 46.547 | 8,370.2 |
| Trial 2 | Settled | 23.983 | 20.59 | 46.235 | 8,414.2 |
| Control 2 | Settled | 23.876 | 19.51 | 45.952 | 8,368.3 |

First circuit FPS rose 1.72% with 0.78% fewer draws. In the [settled ABBA comparison](../../tools/house_match.py) the means were 23.682 and 23.881 FPS, 42.228 and 41.875 ms per frame, 19.738 and 20.418 FPS for the 1% low and 46.422 and 46.391 ms for p95. Draws rose 0.58%. All eight matched sections were 0.17 to 0.68 ms faster. The 0.198 FPS difference is below the 0.388 FPS control spread. There is no case for changing defaults from this series. Every settled trial frame exceeded the 16.67 ms target. Average recorded idle time was just 0.080 ms on the trial.

All six accepted runs loaded 5,783 pipeline blobs with no missing or rejected entries, flagged rows or cap warnings. The first attempt at the last control failed alignment after leaving the sofa. Retry used a fresh folder and independent save copy. All source and seed checks passed. The two settled trials recorded 3,750 temporal and 3,751 mask dispatches with zero guard fallbacks. Start and end captures showed the room, character and lighting without an obvious fault. The viewpoint changes between captures, so use the shader replays for numerical comparisons.

A separate [command profile](../../tools/lighting_profile.py) alternated the two paths by frame. Across 343 presents the queue was active for 41.069 ms, including 18.708 ms of lighting. Temporal GI averaged 0.921 ms control and 0.724 ms native (171 complete samples each). Masks averaged 0.596 ms control and 0.460 ms native (172 and 171 samples). Their summed difference was 0.334 ms per dispatch pair. Excluded an earlier diagnostic whose route check disagreed at the inclusive 35 cm threshold. The [driver and scorer](../../tools/house_walk.py) now compare against the same boundary without a second subtraction. No archived result was rescored.

A separate hardware counter run used the [wider lighting settings](rt-lighting.md#4k-lighting-trial) and release bench `12dc769072ea29d77bb69f091a1df301e4dcaeb565e23b71ef120cf95fbf0729`. All 132 complete samples per arm of each shader issued precisely 8,294,400 compute invocations per dispatch. All 264 paired gathers covered 259,200 groups. These counts verify work submitted to the device. Counter timing is intrusive and does not score FPS.

## 28 December 2026, 4K lighting selection and exposure grid

Reviewed at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes. Release bench SHA-256 `12dc769072ea29d77bb69f091a1df301e4dcaeb565e23b71ef120cf95fbf0729` used the same 4K Native AA settings, hardware, cap, cache policy and save procedure as the preceding temporal and masks trial. The base includes both new shaders. The extended selection adds the [16-program tuning](rt-lighting.md#4k-lighting-trial), with `39f0e9aeb156a61c=2443182080`, and sets `VINT_RT_RECORD_BATCH=1`, `VINT_RECORDER_SIBLINGS=2`, `VINT_TABLE_RECORDS=1` and `VINT_ROOT_SPANS=1`. Each subsequent row changes only the indicated switch from the extended selection.

| First circuit | FPS | 1% low FPS | p95 ms | Draws per frame | Draw change |
|---|---:|---:|---:|---:|---:|
| Base | 23.706 | 19.775 | 46.863 | 8,364.3 | |
| Extended | 24.447 | 19.365 | 46.372 | 8,231.4 | -1.59% vs base |
| Extended plus `VINT_NATIVE_TILED=1` | 24.509 | 19.777 | 45.458 | 8,442.1 | +2.56% |
| Extended plus `VINT_NATIVE_MARCH=1` | 23.922 | 19.945 | 47.821 | 8,513.5 | +3.43% |
| Extended plus `VINT_NATIVE_LUMINANCE=1` | 24.570 | 20.711 | 45.667 | 8,368.7 | +1.67% |

These are single first circuits. Extended gained 3.12% in average FPS with a lower 1% low. The other differences were +0.25%, -2.15% and +0.50% respectively. All five attempts completed with no cap warning, flagged rows or changes to the source and seed. Each loaded 5,783 blobs without a rebuild or refusal. No tested direct dispatch fell back.

Separate [command profiles](../../tools/lighting_profile.py) alternated the local exposure grid and measured the extended selection alone (331 presents) and together with the initial material, shadow and ray-march optimisations (334 presents). The grid averaged 0.431 vs 0.195 ms and 0.429 vs 0.194 ms. Standard, sheen and skin lighting cost 2.285, 0.427 and 0.318 ms per present in the first run, then 1.837, 0.506 and 0.292 ms. The 32 classified ray-march programs together cost 1.087 and 1.017 ms. Distribution between classes 19 and 3 shifted from 0.961 and 0.112 to 0.615 and 0.368 ms. Compare the family before crediting a single class. Lighting fell from 17.169 to 16.864 ms while active graphics rose from 39.542 to 39.824 ms. There is no evidence here to promote the three compiler switches together.

The first profile contained 331 distinct native upscaler evaluations. The second contained 335 for 334 presents. The last evaluation started 12.171 ms before the window ended and the following present arrived 2.267 ms after the window. Retain this boundary discrepancy. All evaluations used 3840 by 2160, with zero generated frames, misses or resets.

## 28 December 2026, probe filtering, blur and compact bindings at 4K

At base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes, release bench SHA-256 `7cb6059401b9d3572d33dca2cce62c915c4a3a076c17f80478dc14fe45b57f1a` reused the preceding extended settings. Enable the exposure grid and the six-material version of `VINT_NATIVE_TILED=1`. These are separate [command timing and counter walks](rt-lighting.md#profiling-individual-lighting-commands), never FPS scores.

| Complete command | Control ms | Native ms | Control / native samples |
|---|---:|---:|---:|
| Probe radiance filter | 0.62390 | 0.32156 | 171 / 170 |
| Horizontal transmission blur, sum of five means | 0.28463 | 0.19448 | 170 / 170 per level |
| Vertical transmission blur, sum of five means | 0.27470 | 0.18625 | 170 / 170 per level |

The first profile alternated `VINT_NATIVE_RADIANCE=2` and `VINT_NATIVE_BLUR=2` together over 340 presents. The three summed differences amount to 0.481 ms. Active graphics averaged 39.692 ms including 17.280 ms for lighting, 3.851 ms for post and 3.777 ms for water.

The second timing walk kept both filters on and used `VINT_NATIVE_COMPACT=2`. Across 335 presents, active graphics averaged 38.686 ms including 16.668 ms for lighting. Temporal GI took 0.72451 vs 0.70689 ms with 167 calls per route. Masks took 0.45957 vs 0.43829 ms with 168 and 167 calls. The 167 pairs of handwritten gathers on each route took 1.37008 vs 1.34498 ms, or 1.37425 vs 1.34915 ms including the two clamps. These three command differences total 0.064 ms. Do not add the enclosing spans again.

A separate [hardware statistics run](../../tools/lighting_profile.py) enabled the compact layout on every eligible command. Over 278 presents, 279 complete temporal and 278 mask calls each issued 8,294,400 CS invocations. All 279 complete radiance calls issued 2,088,960. All 279 paired gathers covered 259,200 groups. There were no discarded parts or unpaired calls. Each of the four compact programs recorded 1,495 calls over the process with zero fallbacks. The three material draws each used one 16-byte indirect record, averaging 5.82, 0.68 and 0.76 million pixel invocations per present for standard, sheen and skin.

The [overlap audit](../../crates/vint-gpu/src/host/overlap_audit.rs) captured four ordered submission windows. In all four, the intervening graphics list had two tracked writes read by the shadow list. The following transition list shared three write layouts with it. Temporal and shadow lists shared six named reads in the first window, with unknown holds, global barriers and implicit shader-selected views unresolved. There is no evidence to reorder these lists safely. Keep all waits and transitions.

All three walks completed without a retry or direct fallback. The render audit saw 340, 334 and 279 distinct 4K Native AA evaluations in the windows above, zero generated frames, zero resets and zero misses. In the compact timing walk the first evaluation preceded the start by 7.842 ms and its present followed it by 6.907 ms. In the statistics walk the last evaluation preceded the end by 3.922 ms and its present followed it by 8.120 ms. Keep timestamp windows intact when comparing calls and presents.

## 28 December 2026, classified reconstruction and material lighting at 4K

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes, release bench SHA-256 `ef054032d088462ffc2ea4207d7dacd855ea00b1e4cb0fba53644124a92f0c86`. Both arms retain the [extended selection](rt-lighting.md#4k-lighting-trial), both handwritten gathers, placement, constants, temporal and masks. Use the same 5950X and RX 9070 XT, PS5 Pro, 3840 by 2160 FSR 4.1 Native AA, cap 60, no generated frames, unchanged adaptive mip retention and expanded F9. The trial adds `VINT_NATIVE_LUMINANCE=1`, `VINT_NATIVE_TILED=1`, `VINT_NATIVE_BLUR=1`, `VINT_NATIVE_RADIANCE=1` and `VINT_NATIVE_COMPACT=1`.

| First circuit | Presents | FPS | 1% low | p95 ms | Draws per frame |
|---|---:|---:|---:|---:|---:|
| Extended selection | 328 | 24.295 | 19.086 | 46.235 | 8,484.62 |
| Add five experiments | 343 | 25.364 | 20.530 | 43.630 | 8,192.49 |

Both accepted on the first attempt, loaded 5,783 blobs, refused none and had no cap warnings or flagged rows. The FPS difference of +4.40% accompanied 3.44% fewer draws per frame. This is an [indicative screen](walking.md#screen-real-gameplay-fps-on-the-first-circuit), insufficient for a default change.

The separate command timing walk kept those five experiments. It alternated `VINT_NATIVE_RECONSTRUCTION=2` and `VINT_NATIVE_BENT_AO=2` over 333 presents. The [classified reconstruction](hybrid.md#classified-reconstruction-and-bent-occlusion) fell from 0.50930 to 0.40803 ms over 167 complete commands per arm. Bent occlusion took 0.35966 ms over 166 controls and 0.35668 ms over 167 replacements. Treat that 0.003 ms difference as unresolved. Active graphics averaged 38.533 ms, including 16.453 ms lighting, 3.830 ms post and 3.695 ms water. Lighting alone cannot close the remaining gap.

A separate statistics run added `VINT_NATIVE_MESH_ROWS=1`, `VINT_NATIVE_MARCH=3`, `VINT_NATIVE_SHADOWS=1` and diagnostics with bent occlusion fixed on. It observed 136 original and 136 native indirect reconstruction records, respectively 1,913,088 to 2,079,232 and 1,916,160 to 2,081,280 compute invocations per record. Tile membership varies with the frame. The one-record limit, 12-byte stride and absent count buffer do not specify that work. All 272 mask and temporal commands per pass had 8,294,400 invocations each. Bent occlusion had 4,147,200 per command. All 272 paired gathers covered 259,200 groups. The material draws for `48e74d16cbfa45e3`, `21e71a8255a23fba` and `e3bcc5316b65b7b0` shared a staged 196,608-byte A[27] raw view at byte bias zero in the sampled frames. Neither profile needed a retry or recorded a direct fallback. The two windows contained 334 and 271 distinct native-size upscales respectively, with no missed or generated frames or resets. One timing evaluation fell 9.050 ms before the end with its corresponding present 30.772 ms after it. One statistics evaluation fell 2.170 ms before the start with its corresponding present 9.574 ms after it. Compare counts at matching boundaries.

## 28 December 2026, fixed descriptor lookups and packed lights

At base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes, release bench SHA-256 `b35305b2db1d0c77312dea61dbf5dfdfc49a5714c846495ea049fb131f572ec0` kept the preceding 4K trial settings. With `VINT_LIGHTING_PROFILE=1` and diagnostics, alternate `VINT_NATIVE_RESOLVED=2`, `VINT_NATIVE_RECONSTRUCTION=2` and `VINT_NATIVE_BENT_AO=2`. The six draw means include PSO changes, descriptor rebinding and restoration. Do not use this walk as an FPS score.

| Complete command or sum of means | Original ms | Trial ms | Samples per program |
|---|---:|---:|---:|
| Six material draws | 2.97709 | 2.80363 | 168 / 167 |
| Checkerboard shadows | 1.36196 | 1.30495 | 168 / 167 |
| Water class 19 | 0.99007 | 0.98154 | 168 / 167 |
| Water class 3 | 0.09177 | 0.07064 | 168 / 167 |
| Eight-part dispatch of `660814153af43185` | 0.02611 | 0.02512 | 1,950 / 1,943 |
| Classified reconstruction, revised shared memory | 0.50615 | 0.39428 | 168 / 167 |
| Bent occlusion, revised centre lane | 0.35879 | 0.35481 | 168 / 167 |

Across 335 presents, active graphics averaged 38.707 ms including lighting at 16.167 ms. Six material shaders and four compute programs recorded both lookup routes with zero fallbacks. Placement, handwritten gather, native radiance and the external replacement for `f22a76fcb967ee59` take precedence. Never multiply the eight-part row by eight. The number of logical calls varies by frame. Class 3 also has variable work. These call means do not establish end-to-end improvement.

A second profile alternating the light decoder failed before tracking. The first native draw of each material recorded a global barrier D3D12 rejected at list close with `0x80070057`. We closed the retry before gameplay and reserved its next folder to prevent another launch. One debug-layer reproduction reported error 1331 for each of the three barriers. The earlier isolated shader comparison passed because it bypassed the actual [producer wait](../../crates/vint-gpu/src/barriers.rs). The new [command replay](../../crates/vint-gpu/src/native_pass/material_replay.rs) reproduced the failure offscreen. Source and seed verification passed on all attempts. No decoder timing from this build is valid.

## 28 December 2026, light records and the combined 4K path

Release bench SHA-256 `fac96e0a7bce57d6d139a92fef41e64a8df76a18bf2f0991facaebb3c0446ca2` at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` plus local changes includes the [corrected producer wait](../../crates/vint-gpu/src/barriers.rs). All walks used 4K Native AA, the Pro preset, a configured 60 FPS cap, no frame generation and the independent seed. No installed save or seed changed.

**Validation.** With the D3D12 debug layer on, both the predecode and control attempts failed to reach a stable sofa or deck start. Neither is scored. The predecode run recorded 466 native and 465 control draws for each of three materials with no fallback and no repeat of error 1331. Both reported cross-queue writes during loading and up to about 13.5 seconds after tracking began. Error 1047 appeared eight times with decoding and seven times in the control without the new passes. This remains a separate synchronization issue.

**Alternating command profiles.** Keep the preceding 4K core settings including reconstruction. Disable Resolve shader views and bent occlusion. Use `VINT_LIGHTING_PROFILE=1` and native diagnostics. Test `VINT_NATIVE_LIGHT_ROWS=2` and `VINT_NATIVE_LIGHT_RECORDS=2` on separate walks. Times include each full indirect draw, setup, optional predecode, ordering and restoration. Both walks finished with zero material fallbacks and exactly one Native AA evaluation per present, no resets or generated frames.

| Material | Ordinary ms | Grouped ms | Separate ordinary ms | Predecoded ms |
|---|---:|---:|---:|---:|
| `48e74d16cbfa45e3` | 1.88149 | 1.89547 | 1.80889 | 1.83316 |
| `21e71a8255a23fba` | 0.47198 | 0.34710 | 0.47725 | 0.41356 |
| `e3bcc5316b65b7b0` | 0.28073 | 0.26771 | 0.31529 | 0.32952 |
| `a944b2f732760372` | 0.10919 | 0.10674 | | |
| `1702071f810bed34` | 0.10718 | 0.10138 | | |
| `1cd9bc634417a981` | 0.13163 | 0.12908 | | |
| Sum of command means | 2.98220 | 2.84749 | 2.60144 | 2.57624 |

The grouped profile covered 337 presents with 168 ordinary and 169 grouped samples per material. Active graphics measured 38.673 ms with 16.368 ms in phase 1. Predecode covered 333 presents with 166 samples per arm and one extra ordinary sample for the first material. Active graphics measured 38.928 ms with 16.740 ms in phase 1. The strongest saving came from `21e71a8255a23fba`. Keep these timings separate from FPS. The next comparison pairs grouped reads with resolved views and compares to the same resolved packet alone.

**First circuit.** Each row below uses `--mode screen --preset 4k-native-pro` on the same release. The control keeps handwritten gathers, AMD placement and the constant cache. Core adds native temporal GI, masks, Extended lighting trial, the exposure grid, tiled lighting, blur, radiance, compact bindings, reconstruction and Resolve shader views at 1. Compact math adds 262144 to the three material selections, from 1084227584 to 1084489728. The last row also enables `VINT_NATIVE_MESH_ROWS=1` and `VINT_NATIVE_SHADOWS=1`. Neither of the new material read modes is on for these screens.

| Selection | Presents | FPS | 1% low FPS | p95 ms | Draws/present | Draw change vs preceding row |
|---|---:|---:|---:|---:|---:|---:|
| Control | 325 | 23.341 | 19.531 | 47.895 | 8487.55 | |
| Core | 340 | 25.536 | 21.711 | 43.960 | 8329.87 | −1.86% |
| Compact math | 354 | 25.885 | 19.641 | 43.077 | 8438.61 | +1.31% |
| Plus mesh rows and shadows | 352 | 25.654 | 20.950 | 43.952 | 8498.55 | +0.71% |

No accepted circuit produced a cap warning, flagged frame or missing pipeline. One earlier compact math attempt compiled three missing graphics pipelines after the ordinary cache check skipped their companions. It was excluded. The [revised precompile selection](../../crates/vint-gpu/src/pipeline/make.rs) visits matching material pairs even with a cached base pipeline. The first-circuit difference of +9.41% between control and core needs confirmation with matched settled comparisons. None of these tests changes a performance default.

### Settled comparison of the 4K core

With the same release bench executable (`fac96e0a7bce57d6` SHA-256 prefix), cap 60, Native AA and frame generation off, the [reversed pairs](../../tools/house_match.py) completed in control, core, core, control order. The first control needed one retry after failing to align at the sofa. No accepted walk had a startup issue, cap warning or flagged row. All attempts verified unchanged source and seed.

| Selection | Presents | FPS | 1% low FPS | p95 ms | Draws/present |
|---|---:|---:|---:|---:|---:|
| Control 1 | 325 | 23.521 | 19.566 | 47.607 | 8298.32 |
| Core 1 | 350 | 25.280 | 21.023 | 43.583 | 8235.76 |
| Core 2 | 355 | 25.389 | 20.464 | 44.225 | 8441.44 |
| Control 2 | 329 | 23.841 | 19.054 | 46.762 | 8252.40 |

The mean changed from 23.681 to 25.334 FPS (+6.98%, control spread 0.320 FPS). Mean frame time fell from 42.230 to 39.472 ms, p95 from 47.184 to 43.904 ms and p99 from 50.736 to 46.170 ms. The 1% low improved from 19.310 to 20.744 FPS. Draws rose by 0.76%. All eight matched sections improved by 2.607–3.103 ms. The two route screenshots in each walk showed consistent scene content on inspection. Camera motion and the absence of a frame-locked comparison limit this check. Both trials used the temporal and mask companions every time (1,992 and 1,962 commands per shader, zero fallback). The comparison measures fourteen changed variables together. Every scored present interval exceeded 16.67 ms. The remaining mean gap is 22.81 ms.

## 28 December 2026, grouped material reads and early mesh outputs

Release bench SHA-256 `6e4e0a20fde30d0b4d2c6215e951f3ba516350d78637ec024508ee756ff75c8d` at the same reviewed base plus local changes. The 4K Pro preset, FSR 4.1 Native AA, adaptive retention, 60 FPS cap and frame generation off were unchanged. [Precompile](../../crates/vint-gpu/src/pipeline/make.rs) with the base blobs already present created six new companions for grouped lighting on the view packet, twelve for the fixed constant offsets with and without grouping and 141 for each mesh variant. No material pipeline was missing in either screen.

The [lighting command profile](../../tools/lighting_profile.py) alternated grouped and ordinary reads of the same resolved packet. Across 174 complete marks per selection per shader, the sum of six material means fell from 2.83271 to 2.62824 ms. All six improved, with 48e7 at 1.78297 → 1.70228 ms and 21e7 at 0.37540 → 0.28182 ms. The full run selected each shader 1,911 times including 956 grouped draws and zero fallbacks. All 349 observed FSR frames used 3840×2160 input and output.

A separate profile compared constant offsets against the original translations, with 172 complete marks per selection for the six materials, checkerboard and both march classes. Materials totalled 2.95196 → 2.78193 ms. Checkerboard was 1.33653 → 1.26904 ms, march 87df was 0.92888 → 0.81884 ms, and 915e regressed from 0.14695 to 0.18733 ms. Work varies by class. The split 6608 dispatch averaged 0.02765 → 0.02731 ms per marked part. These command timings do not compare the two packet variants directly. The [render audit](copy.md) saw 344 FSR frames for 345 presents, all at 4K. Inspect window boundaries separately when counts differ.

| First circuit | Presents | FPS | 1% low FPS | p95 ms | Draws/present |
|---|---:|---:|---:|---:|---:|
| 4K core | 345 | 25.527 | 21.659 | 42.736 | 8409.88 |
| Core with grouped lighting and early mesh allocation | 354 | 25.957 | 21.832 | 42.619 | 8294.34 |

The +1.69% screen accompanies −1.37% draws. No flags, missing pipelines or cap warnings. Neither experiment is enabled by default. See [shared geometry diagnostics](copy.md#shared-geometry-and-overlapping-uploads) for the separate failed debug starts.

## 28 December 2026, native history rejection, wave rounding and constant packets

Release bench SHA-256 `b4eed8c1ba205e5c7a3208b3dca149c6946a940a73859b4db1581175a8d9b349` at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` plus local changes. Keep the 4K Pro walk with FSR 4.1 Native AA, adaptive retention, Smooth 60 and frame generation off. The two command profiles below captured 344/344 and 342/342 real FSR frames with 3840×2160 input and output. Times are per command or sums of per-command means. No display intervals are inferred from those timings.

In the [first profile](../../tools/lighting_profile.py), keep the 4K core and set `VINT_NATIVE_RESOLVED=6`, `VINT_NATIVE_DISOCCLUSION=2`, `VINT_LIGHTING_PROFILE=1` and `VINT_NATIVE_AUDIT=1`. Against the original translations, six material means summed to 2.95243 → 2.82195 ms. Checkerboard took 1.33998 → 1.26858 ms, class 19 took 0.92554 → 0.86622 ms, and class 3 rose from 0.13227 to 0.15010 ms. History rejection fell from 0.24401 to 0.13465 ms over 172 marks each. The full run included 930 native and 931 original history commands and zero fallback.

For the second profile, keep the same diagnostics, set `VINT_NATIVE_RESOLVED=5`, `VINT_NATIVE_LIGHT_ROWS=2`, `VINT_NATIVE_DISOCCLUSION=1` and `VINT_NATIVE_BLUR=4`. Across 172 ordinary and 170 grouped marks per material, grouping reduced the sum from 2.82257 to 2.61655 ms. Across both horizontal and vertical passes and all five sizes the wave rounding variant reduced the total from 0.37549 to 0.23807 ms. The biggest grid, 240×135, changed from 0.14497 to 0.09360 ms horizontally and 0.13874 to 0.08674 ms vertically.

A separate [queue profile](../../tools/queue_overlap.py) used five recording workers and hardware async compute with one-queue mode off, constant packets, grouped reads, history rejection, and early allocation. On 339 presents graphics covered 36.786 ms, compute 3.838 ms and both together 2.970 ms. Their union occupied 37.654 ms. Only 0.868 ms of compute fell outside graphics. Copy alone occupied 0.164 ms and 3.282 ms had no marks. Calibration p99 was 8.75 µs on graphics and 4.25 µs on compute. The total was 41.100 ms with profiling. This is a concurrency check across a different set of switches. Do not interpret the overlap as an FPS saving. The [worker integration](../../apps/vint/src/subrender.rs) keeps title async disabled above five workers.

For the first circuit, compare the previous 4K core (`VINT_NATIVE_RESOLVED=1`) against that core with `VINT_NATIVE_BLUR=3`, `VINT_NATIVE_DISOCCLUSION=1`, `VINT_NATIVE_LIGHT_ROWS=1`, `VINT_NATIVE_MESH_ALLOCATION=2`, `VINT_NATIVE_MARCH=5` and [shared geometry on graphics](copy.md#shared-geometry-and-overlapping-uploads).

| First circuit | Presents | FPS | 1% low FPS | p95 ms | Draws/present |
|---|---:|---:|---:|---:|---:|
| 4K core | 351 | 25.323 | 21.577 | 43.759 | 8381.52 |
| Combined trial | 356 | 26.120 | 21.276 | 42.596 | 8378.16 |

The trial screened 3.15% higher with 0.04% fewer draws and a lower 1% low. No flags, startup issues, cap warnings, refused or missing pipelines. Both walks verified the source and independent seed. The shadow-face and multiply experiments and the b13 packet were off for this comparison. The separate validation starts in the [copy article](copy.md#shared-geometry-and-overlapping-uploads) did not score.

## 28 December 2026, expanded mesh coverage and volume slices

Release SHA256 `119abb68b20e78871398e008d325b1f5f0566a04d8701d63ea42a63a99037252` at the reviewed base plus local changes. Use [the 4K Pro preset](walking.md), 60 FPS cap, Native AA, frame generation off, adaptive retention and the same precompiled history. Compare the [original 4K core](indoor.md#settled-comparison-of-the-4k-core) to that selection with `VINT_NATIVE_BLUR=3`, `VINT_NATIVE_DISOCCLUSION=1`, `VINT_NATIVE_LIGHT_ROWS=1`, `VINT_NATIVE_MESH_ALLOCATION=4`, `VINT_NATIVE_MARCH=6` and `VINT_PIECES_SHARED_GRAPHICS=1`. This keeps View indices (`VINT_NATIVE_RESOLVED=1`). Direct reads uses `7` in its place.

| First circuit | Presents | FPS | 1% low FPS | p95 ms | p99 ms | Draws/present |
|---|---:|---:|---:|---:|---:|---:|
| Original core | 351 | 25.304 | 20.274 | 44.070 | 46.179 | 8241.68 |
| Expanded | 356 | 26.104 | 22.164 | 42.643 | 43.848 | 8262.78 |
| Expanded with Direct reads | 352 | 26.009 | 19.031 | 42.919 | 46.434 | 8348.81 |

Work increased by 0.26% in the second run and another 1.04% in the third by mean draw count. No cap warnings, flags, startup issues, missing or refused pipelines. A test build finished during startup in the first and third runs. Use the clean settled comparison for timing decisions.

In a separate [lighting profile](../../tools/lighting_profile.py) with `VINT_NATIVE_RESOLVED=8`, six pixel shader command means summed to 3.00102 ms on the ordinary path and 2.84655 ms with direct constant reads. The checkerboard mean fell from 1.36074 to 1.27976 ms, class 19 from 0.91557 to 0.85632 ms and class 3 from 0.13897 to 0.12882 ms. All 336 FSR frames had 3840 by 2160 input and output, with zero generated frames. With Direct reads selected throughout and `VINT_NATIVE_LIGHT_ROWS=2`, grouping changed the six material means from 2.79885 to 2.58606 ms across 172 ordinary and 170 grouped marks per material. All 342 FSR frames met the same conditions. Neither comparison missed eligible material work. Those are diagnostic command times and use different controls from the walk.

The latter [profile](../../tools/gpu_profile.py) measured 38.062 ms of active queue work per present. Lighting cost 15.990 ms, scene post effects 3.708 ms, scene water 3.485 ms, and phase 67 another 1.946 ms. Across phases, the FSR runtime accounted for 1.648 ms and the presentation copy 0.562 ms. Even removing the full lighting interval would leave 22.072 ms active. Improvements must span multiple phases.

### Settled comparison of the expanded selection

The reversed [settled walks](walking.md) used the same executable and changed only the six switches listed above. Original core A1 and A2 scored 25.361 and 25.666 FPS. Expanded B1 and B2 scored 26.027 and 25.789 FPS. One additional A2 attempt missed a turn before scoring. Its independent seed and the original save were verified before retry. All four completed walks verified those inputs. None had a startup issue, a flagged row, a missing blob or a cap warning.

| Settled means | Presents | FPS | Frame ms | 1% low FPS | p95 ms | p99 ms | Draws/present | VRAM MB | Over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Original core | 709 | 25.514 | 39.196 | 21.401 | 43.865 | 46.096 | 8369.09 | 12238 | 97.47% |
| Expanded | 723 | 25.908 | 38.599 | 21.333 | 42.942 | 45.248 | 8347.27 | 12267 | 98.20% |

FPS rose 1.55% against a control spread of 0.305 FPS. Draws fell 0.26%. All eight matched sections improved by 0.183 to 0.763 ms. The 1% low fell slightly and the share above 33.33 ms rose. Every interval exceeded 16.67 ms, leaving a mean gap of 21.93 ms. The eight reference images showed consistent scene contents, shadows and reflections at slightly different poses. These checks cannot establish exact temporal equivalence. The [opt-in preset](launcher.md#experiments) now applies this combination. Existing saved choices and launch defaults are unchanged.

## 28 December 2026, deferred water, mesh reads and lighting predicates

Release SHA256 `b424a0674769ec1939f652a29a67294eabaded25783304f9546e97748bfb81b3` with the expanded [4K renderer selection](indoor.md#28-december-2026-expanded-mesh-coverage-and-volume-slices), the same RX 9070 XT, precompiled history, 60 FPS cap, 3840 by 2160 FSR Native AA, no generated frames and unchanged adaptive retention. Change only the indicated switches, each against the first row.

| First circuit | Presents | FPS | 1% low FPS | p95 ms | p99 ms | Draws/present | Change in draws |
|---|---:|---:|---:|---:|---:|---:|---:|
| Expanded control | 347 | 25.705 | 20.925 | 43.741 | 46.345 | 8473.08 | |
| Water and direct mesh constants | 352 | 25.620 | 21.651 | 43.609 | 45.375 | 8237.33 | -2.78% |
| Magnitude pairs | 353 | 25.877 | 21.076 | 43.232 | 45.041 | 8466.47 | -0.08% |
| Product proofs and shadow faces | 350 | 25.641 | 21.114 | 43.371 | 45.874 | 8341.92 | -1.55% |
| Lane demand | 351 | 25.729 | 20.567 | 44.679 | 47.715 | 8343.11 | -1.53% |

No missing or refused pipelines, cap warnings, flagged rows, startup issues or failed starts. All verified the source and the independent seed. `VINT_NATIVE_DEFERRED=1` selected 1,411 commands with zero fallback over the whole run. `VINT_NATIVE_MESH_CONSTANTS=1` fell back on every recorded mesh command, so the timing cannot establish the speed of the mesh shader. Check live descriptor coverage before drawing conclusions from the isolated [pipeline tests](hybrid.md#direct-mesh-constants).

`VINT_NATIVE_ZERO_TESTS=1` combined 354 ordered zero-test pairs in the standard material and 365 in checkerboard. Unrelated uses of shared comparisons stayed live. Offline gfx1201 ISA changed from 45,288 to 44,696 bytes in the former and 79,616 to 80,016 bytes in the latter. The 0.67% screen difference is within the control spread of the earlier settled comparison. `VINT_NATIVE_PRODUCTS=1` plus `VINT_NATIVE_SHADOW_FACES=1` and the separate `VINT_NATIVE_LANE_DEMAND=1` gave no clear screen improvement. The latter removed 31 selects in checkerboard, 21 in each ray marcher and none in the largest material. Keep these trials out of the preset.

A separate [water command profile](../../tools/lighting_profile.py) alternated the same dispatch with `VINT_NATIVE_DEFERRED=2`. The 172 ordinary commands averaged 0.30385 ms with 0.30928 ms p95. The 173 one-level commands averaged 0.27495 ms with 0.28200 ms p95. The 0.02890 ms difference is local to this dispatch. The 345-present trace measured 37.616 ms active graphics and 15.785 ms lighting. Mesh constants still fell back throughout.

## 28 December 2026, live mesh views, overlay input and zero comparisons

Release SHA256 `a16be970fcbc0b091dc695160eb552e85b75371d827d4ac9a6d10862589cddfa`, same [expanded control](indoor.md#28-december-2026-expanded-mesh-coverage-and-volume-slices), precompiled [4K Native AA screen](walking.md), RX 9070 XT, configured 60 FPS cap, no frame generation or adaptive retention change. The three additions were water lighting, [direct mesh constants](hybrid.md#direct-mesh-constants) with staged windows and direct overlay blur input.

| First circuit | Presents | FPS | 1% low FPS | p95 ms | p99 ms | Draws/present | Change in draws |
|---|---:|---:|---:|---:|---:|---:|---:|
| Expanded control | 352 | 25.945 | 20.454 | 44.377 | 46.638 | 8503.98 | |
| Three additions | 353 | 25.680 | 21.110 | 43.845 | 46.754 | 8410.40 | -1.10% |
| Three additions and chains | 355 | 25.709 | 17.361 | 44.316 | 46.424 | 8271.71 | -2.73% |
| Chains alone | 354 | 25.936 | 21.126 | 43.372 | 46.247 | 8394.49 | -1.29% |

All four starts and seed checks passed with no missing pipelines, flagged rows or cap warnings. The combination had a worse 1% low despite fewer draws. None of these screens justifies changing the preset.

The separate diagnostic with Direct reads and the three additions covered 343 presents at 38.270 ms active graphics and 16.095 ms lighting. Across the entire process 1,884,702 of 1,893,757 eligible mesh commands took the direct path. The remaining 9,055 missed the pipeline check on two producers. There were no descriptor misses. The overlay used the original source on 3,322 of the first 3,328 attempts, including startup.

The diagnostic [material counter](../../crates/vint-gpu/src/native_pass/material_audit.rs) also tested a narrower path for six light shaders. Offline forcing a clear bit 8 at byte 1852 and two nonpositive weights at bytes 472 and 476 cut the standard grouped shader from 161 to 144 VGPR. All 1,882 completed samples per shader fell in bin 13, with bit 8 set and neither weight proven nonpositive. One more recorded sample per shader was pending at reporting. All 11,292 completed samples ruled out this variant. The offline case with bit 8 set, bit 16 clear and both ordered comparisons false used 163 VGPR. No material selection uses these observations.

## 28 December 2026, probe prefetch, plane reads and depth copies

Release SHA256 `ee31b9b66be7d4fb50e98d7e274b0778d63fdec058bdb691f5567cf668cb35e6` at the reviewed base plus local changes. Both arms used the corrected [probe distance](hybrid.md#handwritten-final-gather) with the [expanded renderer selection](indoor.md#28-december-2026-expanded-mesh-coverage-and-volume-slices), precompiled 4K Native AA, 60 FPS cap, frame generation off and unchanged adaptive retention on the RX 9070 XT. The trial set `VINT_NATIVE_GATHER=6`, `VINT_NATIVE_PLANE_PAIR=1`, `VINT_NATIVE_DEFERRED=1` and `VINT_NATIVE_LIGHT_ROWS=3`.

| First circuit | Presents | FPS | 1% low FPS | p95 ms | p99 ms | Draws/present |
|---|---:|---:|---:|---:|---:|---:|
| Expanded control | 353 | 25.819 | 20.287 | 43.516 | 45.620 | 8205.40 |
| Trial | 354 | 25.886 | 20.853 | 43.358 | 45.417 | 8410.65 |

One additional control went off course before scoring. All attempts verified source and seed. Neither completed walk reported a missing pipeline or cap warning. The trial had 2.50% more draws and 0.26% higher FPS. This difference is inconclusive. Both gathers, temporal GI and material masks used compact bindings on 1,362 dispatches apiece with no fallback. The first 2,640 eligible depth and stencil copies used the combined pass.

In separate [profiles](../../tools/gpu_profile.py) recorded trial first, the control covered 342 presents and the trial 351. Active graphics changed from 38.066 to 37.594 ms per present. Lighting fell from 16.104 to 15.721 ms. Both gathers together took 1.367 and 1.299 ms, six material programs 2.560 and 2.531 ms, deferred water 0.306 and 0.275 ms, and depth twin transfers across all phases 0.369 and 0.278 ms. Temporal reprojection stayed at 0.712 ms and masks at 0.437 ms to within 0.001 ms. These profiles include other variation and cannot establish individual FPS gains.

## 28 December 2026, mesh pipeline retention and grouped counts

Release SHA256 `f93b5969ad4fea4f2d26aca004fe6474567f15029cf303b7c5969e63dbd85f9a`, RX 9070 XT. The [preceding configuration](indoor.md#28-december-2026-probe-prefetch-plane-reads-and-depth-copies) is unchanged including Native AA, 4K, 60 FPS cap, no frame generation, the precompiled history and adaptive retention. Grouped counts uses all four switches of that trial plus `VINT_NATIVE_MESH_ALLOCATION=5`, `VINT_NATIVE_TILE_ORDER=1` and `VINT_NATIVE_RAY_CLASSES=1`. Retain pipeline changes only `VINT_NATIVE_MESH_CONSTANTS=2` against the expanded control.

| First circuit | Presents | FPS | 1% low FPS | p95 ms | p99 ms | Draws/present | Change in draws |
|---|---:|---:|---:|---:|---:|---:|---:|
| Expanded control | 351 | 25.435 | 20.667 | 44.151 | 47.030 | 8394.28 | |
| Grouped counts and six other changes | 354 | 25.587 | 20.950 | 43.582 | 46.577 | 8389.82 | −0.05% |
| Retain pipeline | 356 | 25.775 | 21.016 | 43.173 | 45.749 | 8337.36 | −0.68% |

All attempts completed without a cap warning, flagged row, startup issue or missing pipeline. Source and seed verified on all three. The second walk issued 1,453 tiled dispatches per kernel, with zero compact fallbacks. All five ray programs selected the reviewed class decoder during precompile. The third used direct mesh bindings for 1,353,715 commands, including 1,064,058 pipeline reuses, with 7,606 fallbacks. These counts cover startup too. Neither first-circuit change establishes a gain.

Separate [diagnostic profiles](../../tools/gpu_profile.py) tested the two paths and the original direct mesh experiment with `VINT_NATIVE_MESH_CONSTANTS=1`. Times in milliseconds per present include all active intervals under each label. The mesh column sums eight producer labels including their pixel work. The five ray programs include work outside the class decoder.

| Profile | Presents | Active graphics | Lighting | Temporal | Masks | Both gathers | Five ray programs | Eight mesh producers |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Grouped counts and six other changes | 347 | 37.497 | 15.780 | 0.710 | 0.439 | 1.313 | 0.926 | 1.267 |
| Expanded control | 346 | 37.683 | 15.895 | 0.711 | 0.437 | 1.349 | 0.927 | 1.305 |
| Retain pipeline | 347 | 38.107 | 15.840 | 0.711 | 0.434 | 1.346 | 0.924 | 1.255 |
| Restore after draw | 339 | 38.556 | 15.892 | 0.708 | 0.438 | 1.349 | 0.932 | 1.705 |

The [retained selection](hybrid.md#direct-mesh-constants) resolved the earlier high cost at `ff2a` and `9b33`. Restoring the PSO after every draw cost 0.446 and 0.245 ms respectively, retaining it 0.230 and 0.125 ms, and the expanded control 0.238 and 0.127 ms. Total active graphics in the retention profile exceeded the control. Tiling and ray class checks showed little movement in this combination. Leave the opt-in preset unchanged.

## 29 December 2026, old and new builds around the cleanup

The cleanup removed the Nvidia and XeSS upscaling paths and several failed native passes, and changed the FSR and Ray Regeneration inputs. These runs only check that nothing regressed. They used 1440p FSR Quality on a PS5 Pro console with a 60 FPS cap and frame generation off, and shared one warm cache. The Ray Regeneration rows are single walks. Private memory is the mean over about the last 15 seconds.

| Settled walk | FPS | 1% low | p95 ms | Private MB |
|---|---:|---:|---:|---:|
| Before, first | 44.77 | 36.05 | 25.21 | 9114 |
| Before, second | 44.07 | 36.10 | 25.28 | 9194 |
| After, first | 44.45 | 36.42 | 25.21 | 9047 |
| After, second | 43.84 | 36.38 | 25.61 | 9005 |
| After, Ray Regeneration | 42.57 | 35.41 | 25.86 | |
| After, Ray Regeneration with the previous guides | 42.07 | 34.36 | 26.45 | |

The means of 44.42 and 44.14 FPS differ by 0.6%, less than the spread within either build. [House match](../../tools/house_match.py) refused the four folders as a reversed set because their settings or launch arguments differed, so this is a direct comparison of scores. One city flight per setting completed without a crash. Traffic and camera differ between flights, so their frame rates are not compared.
