---
id: "indoor"
title: "Indoor frame budget and single-change trials"
kind: "observation"
revision: "7f9a30373fc712ffde3bdec0cd7f7dc26ae4c5e5"
tags: ["house","frame time","FPS","graphics","critical path","GPU","queue","idle","copy","lighting","indoor","1440p"]
symbols: ["Host::copy_send","VINT_GRAPHICS_UPLOAD_KIB","VINT_LOCAL_UPLOAD_MIB","VINT_SPLIT_RECORDERS","VINT_PRIMARY_RECORDERS","VINT_HOUSE_WALK","VINT_HOUSE_REFERENCES","matched","profile_window"]
---

# Indoor frame budget and single-change trials

On 14 December 2026 we reset the comparison to the [indoor walk](walking.md). Start with the raw score, then check the same metres and direction, the scene, work submitted, clocks and pacing. Count every trial launch including setup failures. Never use a diagnostic capture as a clean speed result. Use a new profile whenever a repeatable improvement becomes the next baseline.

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

For regular play the launcher now accepts the two [approved variables](../../release/vint.ps1#L415) through Extra. Use `VINT_COPY_ON_GRAPHICS=0;VINT_GRAPHICS_UPLOAD_KIB=16384;VINT_LOCAL_UPLOAD_MIB=128` to select these two changes on this host. The fixed launcher benchmark has its own Native AA preset. It does not reproduce this scripted Quality comparison. Since 2026.12.14.2 use explicit zeros for both VINT variables to restore the earlier routing and staging.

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

All five diagnostic walks had a 43–56 ms interval in this section. Each coincided with 47.86–55.89 MB of reads entering [mip detiling](../../crates/vint-gpu/src/mips.rs#L1448). The enclosing scope also creates texture resources and obtains upload memory. Its union across threads intersected idle for 7.93–14.44 ms of those intervals. Only two of the five saw pipeline waits at the same time. The [frame counter](../../crates/vint-gpu/src/perflog.rs) measures completed CPU texture submission work, not the full stream. In profile 4 the slow interval was 52.365 ms with 18.160 ms idle. Detiling overlapped 10.514 ms of idle. Texture submission overlapped 3.355 ms, of which 2.974 ms was planning and placing mips. These intersections may coincide. Measure the separate workers, actual byte conversion, resource creation and lock waits before attributing the spike to one operation.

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

Use a warm, isolated [indoor run](walking.md) on this two-domain CPU and mapped-upload capable GPU. For the four accepted changes, the [launcher extra variables](../../release/vint.ps1#L415) accept this line. Since 2026.12.14.2 the [runner routing policy](../../crates/vint-gpu/src/host/copy_route.rs#L37), [staging cap](../../crates/vint-gpu/src/staging/local.rs#L15) and [CPU placement](../../crates/vint-hle/src/modules/placement/domains.rs#L115) default to these values. Both [desktop](../../launcher/LaunchPlan.cs#L107) and [Classic](../../release/vint.ps1#L573) apply them before advanced switches. Use explicit zeros for all four VINT controls to reconstruct baseline 0. Preserve the original image, texture, compute, cache and worker settings for comparisons. Earlier trials in this article describe defaults at measurement time.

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

In each of the three retained runs, all eight [fixed-distance sections](../../tools/house_match.py#L27) had shorter mean intervals than their corresponding section in the original walk. Taking the median of the three results in each section, the reduction ranged from 3.04 to 6.50 ms. This comparison excludes the big entry hitch from the original control by position. The sections share a launch, so they are correlated observations.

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

The [optional widening path](../../crates/vint-shader/src/emit/shader.rs#L468) lets the host compiler see native half values by using a floating point extension for the half-to-float conversion. An offline replay reproduced the measured DXIL exactly for 20 compute programs without replacements from an earlier capture. The [AMD mask](../../crates/vint-shader/src/emit/mod.rs#L342) cleared bit 4096 in both arms. Adding bit 32768 alone changed 13 containers while keeping translation metadata unchanged.

Compile those 13 with the installed driver through Radeon GPU Analyzer and compare the same root signatures. Associate costs from baseline 4 by the original program ID. Five produced identical ISA and covered 1.413 ms per profile interval, including the largest compute label. The other eight covered 0.880 ms combined, with one absent from the indoor profile. The largest changed label had 6,371 static instructions instead of 6,373 and the same hardware register allocation. None of the eight reduced the allocation or scratch requirement. One increased the reported allocation from 168 to 180 vector registers.

There is little evidence here for a broad improvement. Static instructions do not predict executed work. This sample excludes uncaptured programs, replacements and graphics shaders. Keep the setting unchanged and preserve the warm cache. No variant ran in the game and no score or visual conclusion follows from this check.

## What could close the remaining gap

The clean gap to 60 FPS is 8.86 ms. Separately, the instrumented profile has 20.105 ms of graphics coverage. Even removing every gap from that particular trace leaves 3.438 ms above 16.667 ms. These two measures have different overhead. This is a bound on queue-only changes at the recorded work cost, not a hardware limit.

Group the [GPU detail](../../tools/gpu_profile.py#L296) by program within phase, then sum across phases only for whole-stage totals. Ranges cover the original and each of the four promoted profiles. Draw groups include rasterisation and pixel work. Counts are labels and can include multiple stages or variants.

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
