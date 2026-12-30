---
id: "streaming"
title: "Texture streaming, residency and pipeline stalls"
kind: "source"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["mips","texture","storage","residency","vram","pipeline","shaders","descriptors","stutter"]
symbols: ["Host::texture_send","with_mips","take_into","Store::trim","Figures::target","pipeline_wait_budget","VINT_FLIGHT_STACKS","dump_stacks_with_cpu","VINT_DESCRIPTOR_REINDEX","VINT_STREAM_SPEED","motion_band"]
---

# Texture streaming, residency and pipeline stalls

## Screening a play session for streaming pressure

Run `python -B tools/streaming_profile.py <capture> --windows` on a complete [play profile](gameplay.md). The [reader](../../tools/streaming_profile.py) groups uninterrupted game intervals into windows of at least one second. It requires full card-clock coverage, at least 3000 draws per frame and zero recorded drops, pipeline requests, pipeline waits, I/O errors and refusals. Completed destination bytes include cache hits. They measure output volume, not physical disk bandwidth. Worker service and queue times can overlap.

The 15 December 2026 mixed-play recording (release 2026.12.15.2, FSR 4 Quality and FSR 4 2×, warm driver probe, SHA-256 `4c0ddc1b1b7b2994e551bae5c9f777476aa05db5f8426940033c1f3271333b66`) had 530 eligible heavy windows (≥100 MiB/s) and 706 light windows (≤10 MiB/s). To reduce scene bias, pair disjoint windows starting within 60 seconds with mean draw and dispatch counts within 10% of the smaller count. Greedily take the closest combined log ratios first. Of 42 pairs, 40 had longer game intervals under heavy load. Median paired differences were +1.49 ms per game frame, +0.94 ms texture CPU time, +1.34 ms preparation, +0.92 ms graphics queue idle and −0.21 ms GPU/relay wait. These scopes overlap. No speed or route was recorded and the data cannot prove a driving-specific stall.

Peak worker service in heavy windows was 3.67 worker-seconds per second across eight workers. Short bursts and waits for individual assets remain possible. Trace request completion through first use, texture submission and queue idle before increasing worker count. Compare the [historical high-speed trace](flight.md) separately.

The [launcher](../../launcher/LaunchPlan.cs#L153) enables automatic pool management below 10 GB. On this 16 GB card Auto leaves the title pool at native size. The [pool override](../../crates/vint-gpu/src/pager.rs#L303) only lowers it. The [DirectStorage staging limit](../../crates/vint-hle/src/modules/dstorage.rs#L963) covers in-flight compressed file data. Check staging refusals separately since the screen excludes them.

Across 503 heavy-window readings within 120 tokens of the sample, median signed VRAM room after [margin and reserve](../../crates/vint-gpu/src/cardmem.rs#L121) was 522 MiB and the minimum was −25 MiB. 85 readings fell below the [adaptive retained texture](../../crates/vint-gpu/src/mips.rs#L4377) shrink threshold of 256 MiB. Growth requires at least 768 MiB of room. Negative room means dipping into the reserve. These readings cannot establish cache saturation or OS paging. Keep adaptive retention until a trace shows reuploads that more retention could prevent.

## From asset request to visible texture

Trace [storage submit](../../crates/vint-hle/src/modules/dstorage.rs#L1409), [read](../../crates/vint-hle/src/modules/dstorage.rs#L1764) and [unpack](../../crates/vint-hle/src/modules/dstorage.rs#L1658) separately from graphics submission. [Mip handles](../../crates/vint-gpu/src/mips.rs#L1) represent streamed levels. Once bytes arrive, the data is detiled into upload memory. Changes complete in order, preserving levels held by the earlier texture. Correlate by handle **and generation** across reuse.

[Host::texture_send](../../crates/vint-gpu/src/host.rs#L9145) runs under the submission lock. The useful measurements are acquisition and hold time for the [MIPS mutex](../../crates/vint-gpu/src/mips.rs#L551), [submission trimming](../../crates/vint-gpu/src/mips.rs#L3022), the [OPS queue swap](../../crates/vint-gpu/src/mips.rs#L644), texture-event draining, command recording and [graphics execution plus descriptor changes](../../crates/vint-gpu/src/host.rs#L9536). Distinguish uploads, on-card reuse copies and handle changes. Count operations, subresources, bytes, resource creations, barriers and mirrored slots.

Two attribution traps matter for the [observed slowdown](observations.md).

- `cpu profile` field `tex` covers [TextureSend through the next stage](../../crates/vint-gpu/src/host.rs#L12651), including open buffer use processing. A wider `tex` stage can originate outside texture uploads.
- `cpu profile2` field `mips` includes taking operations plus an [estimated share of the common tail](../../crates/vint-gpu/src/host.rs#L9691). Mixed work splits the tail in half. Compare `cpu profile3` operations, find, recording, execution and post times with direct tracing before assigning a cost. CPU execution time around `ExecuteCommandLists` does not time GPU completion.

## Detail asked for at driving speed

Reviewed on 2765748, from the title's code, then tried in the game on 30 December 2026. The title chooses each texture's [level by distance](../../crates/vint-game/src/hooks.rs), then a second rule lowers every level that would rise while the player is in a land vehicle at 28 m/s (about 100 km/h) or more. Large surfaces ahead stop one level short of the finest. With the camera turned off the travel they stop two short. Anything small, or asked for without a size, gets the coarsest level only. Levels already loaded stay. This happens before any storage request, so faster reads cannot recover those levels.

`VINT_STREAM_SPEED` places a [replacement of that rule](../../apps/vint/src/stream_speed.rs). Unset or `1`, the default, keeps the asked level for large surfaces while the camera looks along the travel. `0` leaves the title's code alone. `count` keeps the title's rule. Any set value but `0` logs the counts every five seconds. `2` also keeps requests without a size. `3` keeps everything while the camera looks along the travel. View caps, the title's memory budget and its job limits still apply.

The storage layer honours the title's [queue priority](../../crates/vint-hle/src/modules/dstorage.rs) in three classes. Reads inside one queue start in order, so an urgent read can wait behind earlier bulk ones there. It has no position or visibility to sort by.

One player drove into the city once per setting from the same save. RX 9070 XT, 1440p, FSR Balanced, 2x generation, unguided release build with bench counters. FPS excludes generated frames and covers only windows with requests at speed. Routes and lengths differ.

| Setting | Windows | Rising requests at speed | Lowered by the title's rule | Kept | FPS | p99 ms | Mean video memory |
|---|---:|---:|---:|---:|---:|---:|---:|
| `count` | 195 s | 993,344 | 971,565 | 0 | 33.6 | 43.4 | 10,863 MB |
| `1` | 180 s | 575,292 | 551,786 | 8,484 | 33.9 | 41.5 | 10,822 MB |
| `3` | 45 s | 8,728 | 3,534 | 3,534 | 35.9 | 33.5 | 10,460 MB |

A lowered request is asked again every frame, so the totals count repeats. The fall with `1` and `3` fits requests being met instead of repeated. No request came without a size, so `2` matched `1`. The player saw the usual late road with `count` and noticed it less with `1`, which became the default on that evidence. The `3` drive was short and ended in a hang while parked, with faults inside a mod menu's calls into the title. No rising request was at speed then. Next, repeat `3` over the full route without the menu, and compare video memory in a longer session.

## Indoor descriptor lookup experiment

Reviewed on the revision above with the working tree's scheduler changes. Release `bench`, `vint.exe`, FSR 4.1.2 Quality (1712×960 to 2560×1440), 60 FPS limit, generation off, adaptive kept mips, fast descriptors, pipelined picks, eight subrender workers, complete pipelines and card clock. Each [house circuit](walking.md) used a separate copy of the December 11 indoor backup. The current slot starts elsewhere. Use [route_report](../../tools/route_report.py) for the full walk and average [frame CSV](../../crates/vint-gpu/src/host.rs#L9755) nanoseconds over the same present ends.

Clean and diagnostic SHA-256 `8dca4964c9484aaa2f00903ef557bb5379bf83decd8f2cc882fef8f1531d83e0`. The separate 519-present diagnostic enabled stream trace, card times and GPU profile. [Texture breakdown](../../tools/texture_profile.py) showed 0.348 ms per present in mirrors (87 requests), 0.071 in close/execute and 0.057 in mip planning. Across all descriptor paths the hold decision took 0.152 ms and view creation 0.121 ms, nested within other spans. Registry acquisition took 0.003 ms. No lost stream events, 15,781 kept hits in 16,091 requests and zero evictions. These are CPU costs, only recoverable to the extent they delay the frame.

The default [`VINT_DESCRIPTOR_REINDEX=1`](../../crates/vint-gpu/src/texevents.rs#L893) reuses the [slot lookup](../../crates/vint-gpu/src/texevents.rs#L2395) within one registry lock. [Reindexing](../../crates/vint-gpu/src/texevents.rs#L905) skips redundant removals on vacant slots, removes only the lingering entry on reuse and keeps the reverse list allocation for a same-address replacement. It still moves the updated handle to the end and stores the new texture and view. Moves and active lookup failures take the full removal path. No work crosses unlock, no descriptor write is suppressed by this option and no shader or pipeline key changes. Set it to zero for the original policy.

Three trial launches, zero failures. Trial `vint.exe` SHA-256 `afaaf6e4a239a6e23af49f80f70125899d8d87c77c06d2aa2c4417ba7b4842c8`. Each process loaded 5,779 precompiled blobs from the copied cache and made zero pipelines without one. Warm 256-sample startup probes in launch order were 0.4, 0.5 (profile), 0.3, 0.4 and 0.4 ms.

| Walk | Presents | FPS | Interval SD ms | p95 / p99 ms | Draws/frame | Submit ms | All texture ms | Matched submit ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Original clean | 530 | 38.63 | 2.91 | 30.27 / 32.49 | 8547 | 0.426 | 0.470 | 0.436 |
| 1 on | 563 | 39.39 | 2.32 | 29.23 / 31.27 | 8474 | 0.405 | 0.442 | 0.418 |
| 2 off | 555 | 40.26 | 2.21 | 28.47 / 30.16 | 8391 | 0.387 | 0.420 | 0.393 |
| 3 on | 581 | 41.59 | 1.73 | 27.26 / 28.34 | 8204 | 0.363 | 0.397 | 0.370 |

Submit is the mean shared tail. All texture sums the four frame CSV texture columns. Matched submit averages eight [equal distance sections](../../tools/house_match.py) with equal weight. Draws use complete performance buckets. Relative to trial 2, submission improved in one of eight sections on trial 1 and seven of eight on trial 3. Draw counts fell each run and graphics idle fell from 2.59 to 2.46 to 1.81 ms across the trials. The runs show no repeatable gain. The subsequent default-on change is a requested policy choice, separate from the performance evidence. No scored drop or indirect flags, shader cache misses or reported device removals. Endpoint images showed no obvious missing surfaces, with different camera poses. This check cannot establish transient foliage coverage or driving performance.

## Memory pressure

[video_memory](../../crates/vint-gpu/src/host.rs#L18413) queries local and nonlocal usage and budgets. [Figures::target](../../crates/vint-gpu/src/cardmem.rs#L121) leaves the larger of 256 MiB and 1/16 of the effective budget free. Placement has [additional limits](../../crates/vint-gpu/src/cardmem.rs#L408). The raw CSV budget can differ from the effective budget under `--card-budget`. This is separate from the title's `--stream-budget`.

[Store::trim](../../crates/vint-gpu/src/mips.rs#L2865) removes the oldest kept textures under pressure and considers pending releases. The [default kept ceiling](../../crates/vint-gpu/src/mips.rs#L4152) is target/24 clamped to 128–512 MiB. `VINT_KEPT_MIPS_MB=0` removes this ceiling only. It does not disable caching. Correlate free space, nonlocal growth, evictions, re-creations, reuse distance and visible mip changes. Shared usage alone is insufficient to establish paging. Validate paging with a residency trace. Check the [kept texture diagnostic](../../crates/vint-gpu/src/mips.rs#L3035) in a separate diagnostics build when changing reuse.

For traversal spikes, compare the same path after warm-up and after sustained streaming. More misses and upload bursts despite ample headroom favour cache churn. Falling headroom plus paging and long GPU gaps favour residency pressure. If the card is idle while storage queues build up, measure worker scheduling and decompression against [launcher settings](../../launcher/LaunchPlan.cs) before changing pool sizes.

### Heap packing

Reviewed at `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with working changes. A 16 GB RX 9070 XT run reached 14,009 MiB against a 13,823 MiB budget. Its 56 streaming heaps held 1,804 MiB free. A minute later the heap count was unchanged and free space was 2,013 MiB. The later play profile started after a second slowdown. No recorded sample in that interval exceeded the OS budget. These observations motivate a retention experiment. They do not establish paging or a leak.

The requested [heap packing default](../../crates/vint-gpu/src/texheap.rs#L86) is on. Set `VINT_VRAM_PACK=0` for the control and `VINT_VRAM_PACK=1` for the trial. This choice still needs a matched city traversal. The [allocator](../../crates/vint-gpu/d3d12ma/shim.cpp) requests best fit and uses 16 MiB blocks for 4 KiB placements, retaining 64 MiB for other pools. Required placements can still grow and retry. The [local copy limit](../../crates/vint-gpu/src/cardmem.rs#L413) leaves up to 512 MiB extra for concurrent streaming, geometry and ray tracing. Above target the [buffer sweep](../../crates/vint-gpu/src/host.rs#L794) can release empty card spares every five seconds. It leaves the existing over-budget sweep available immediately. `VINT_OVERBUDGET_RECLAIM=0` disables both sweeps.

Above target with at least a 64 MiB block of slack beyond the texture reserve, the [cache](../../crates/vint-gpu/src/mips.rs#L2950) examines at most 2,048 old entries every 30 frames and protects the newest quarter. A [candidate](../../crates/vint-gpu/src/texheap.rs#L126) must account for every tracked owner of that heap. The scan drops at most one group of up to 64 textures and 8 MiB through normal retirement. Outstanding GPU references can delay release and the allocator can retain an empty spare. No texture level or rendering setting changes.

Run `cargo test --locked -p vint-gpu --features bench --lib small_heap_residency_on_device -- --ignored --nocapture` on a device with small alignment. The [test](../../crates/vint-gpu/src/texheap.rs#L144) allocated 1,100 identical textures of 32 KiB. Pool bytes in MiB for control and trial were 64 and 48 full, 64 and 32 with one left, then 64 and 16 empty. Holding a final resource reference kept its allocation alive. These are allocator counts for a synthetic workload.

The 2026-12-26 [indoor comparison](walking.md) used release bench `ec10b95e8abef960fc061912da1165013251d88e50acf312b6638c75870181b7` with only `VINT_VRAM_PACK` changing. At 2560×1440 FSR Quality with adaptive caching and partial uploads on and frame generation off, the two control runs averaged 38.10 FPS, 30.85 ms p95 and 9,942 MiB. The two packed runs averaged 37.05 FPS, 34.04 ms p95 and 9,900 MiB. In control, packed, packed, control order the runs scored 36.88, 39.75, 34.35 and 39.32 FPS. All four had zero flagged rows. The reversal and worse mean tail leave the pacing cost unresolved. The route stayed well below the city budget and cannot establish a city benefit.

For a city comparison, use independent copies of the same save and a warmed route in both orders. Start a [play profile](gameplay.md) before the transition. Compare local use, streaming heap bytes, shared growth, evictions, reuploads, frame tails and matched views through several returns. Check residency events for paging and confirm that earlier copy fallback does not increase transfer stalls.

## Pipeline and rendering controls

[Pipeline readiness](../../crates/vint-gpu/src/pipeline/make.rs#L684) decides whether work can run. [Smooth compilation](../../crates/vint-gpu/src/pipeline/make.rs#L820) may omit repeatable draws beyond a wait budget while one-time work still waits. Inspect [PipelineWaitUs](../../crates/vint-gpu/src/pipeline/make.rs#L2251), `dropped`, `pipelines_making` and differences in cumulative shader cache counts. Use a cold/warm pair with the same save, resolution, replacements and shader flags. Reject a speedup from missing work.

For persistent slow scenes with full queues, compare [card zone reports](../../crates/vint-gpu/src/cardzones.rs#L1219) by pass and pipeline. Change only internal resolution in a separate diagnostic run. If draw or dispatch duration tracks pixels while host and copy stalls remain stable, investigate translated shader cost, pass count and barriers. Restore image settings for acceptance.

## Concurrent cache writers

[Pipeline blobs](../../crates/vint-gpu/src/pipeline/blobs.rs#L926) publish from a separate temporary file for each writer in the destination directory. The [created-pipeline journal](../../crates/vint-gpu/src/pipeline/created.rs#L409) allows other readers on Windows and excludes competing writers. [Saving a batch](../../crates/vint-gpu/src/pipeline/created.rs#L513) acquires both files before draining recipes, checks for stale disk state and retries queued work in order after contention. A capture from one process may lag another until the next successful save.

The [offline conversion cache](../../crates/vint-core/src/publish.rs#L13) also checks the resolved shard path and publishes immutable entries. A concurrent winner counts as success only after a byte comparison. Keep compiler options in the cache identity. Equivalent translations should keep the previous key.

## High-speed traversal and multi-second gaps

Start with the [45 m/s flight results](flight.md) and [capture protocol](trace.md). The observations below describe the historical screen. The new bench runs use the fixed flight as the primary streaming workload.

The team reports occasional freezes lasting seconds while driving quickly. The [deck baseline](baseline.md) does not reproduce this workload. An independent screen of eight installed logs dated Dec 10–13, 2026 found 3,071 complete [report windows](observations.md) whose own, previous and next final buckets each had at least 1,000 draws per frame. Keep all three buckets in the same file. These are windows with active draws around them. They can still include loads, interruptions or changes of view.

| Window population | Windows | Median mip ops/frame | Median broad tex ms/frame | Median report p99 ms |
|---|---:|---:|---:|---:|
| Longest present interval at least 1 s | 53 | 58.5 | 2.22 | 49.8 |
| All other eligible windows | 3,018 | 33.0 | 1.54 | 35.9 |

Only five of the 53 showed a nonzero final-bucket CPU wait on the GPU, and one showed a pipeline being made then. Earlier waits or compiles can disappear before that sample. The longest gap, 6,336.5 ms at the report ending 2026-12-10 18:57:03 UTC, had just 25.9 ops/frame and 1.13 ms broad texture time. A pipeline identification message for frame generation is insufficient evidence of compilation. For the Dec 13 log alone, 10 of 1,402 eligible windows qualified, with a longest gap of 2,024.9 ms. Median mip ops were 55.3 versus 27.9. Different historical settings, missing speed labels and coarse sampling preclude attribution to driving. Local digest list SHA256 `39a4f0a0c40ab1f3a714a9d01723dfd83b8f3c3a23a2916cf25d548f4d65df70`.

### Next capture

1. Use fresh copies of the same save, route and time of day. Record checkpoints, speed, pauses and load boundaries. Revisit the same sectors at high speed. Keep a first visit separate from a warmed repeat. Retain the current queue policy and quality for controls. Use a vehicle only to investigate effects specific to physics or traffic.
2. Keep a rolling trace with at least five seconds on either side of a >250 ms gap. Count >100 ms, >250 ms and >1 s events per kilometre and per minute, total stopped time and worst gap. Use a watchdog independent of presents to sample stacks during a freeze. Do not synchronously write a dump on the frame thread.
3. Follow each late asset from storage request, bytes and queue age through decompression, staging, mip generation, descriptor publication, first-use pipeline readiness and consuming fence. Record CPU ready time, GPU queue idle, memory budget, evictions, page faults, forced sweeps and readbacks. Correlate by request, resource generation and frame ID.
4. If only the first visit stalls at a pipeline wait, prewarm verified first-use keys. If both stall with growing read queues, test earlier requests or decompression scheduling. If a sweep blocks submission while resources retire, test bounded incremental retirement with fence safety. If one upload burst blocks a consumer, measure a smaller batch or earlier scheduling. Reject a change that hides a hitch through missing textures, late detail or dropped draws.

## Reusing an installed cache

For a bounded workload profile that supplements the usage filter, see the [compute profile and texture experiments](tuning.md). Leaving `VINT_COMPUTE_PREWARM` unset removes the manual profile. [Learned and historical keys](pipeline-counts.md) still apply.

For `VINT_KEPT_MIPS_ADAPTIVE=1`, see [adaptive sizing](adaptive.md). An explicit `VINT_KEPT_MIPS_MB` overrides adaptation. Use [cache samples](trace.md) to distinguish released textures reused, live hits and misses.

Resolve the actual directory from the launch log and [launcher](../../launcher/Preferences.cs). On this Windows installation the default is `%LOCALAPPDATA%\vint\cache`. Copy the complete tree once to an empty directory outside the checkout with the installed instance closed. Set `VINT_CACHE_DIR` only on the test child. Keep the same test directory across warm repeats. Do not mirror the installation back over new entries.

1. The [shader key](../../crates/vint-gpu/src/shader_cache.rs#L64) includes translator sources, version, host settings and translation switches. Compiled [pipeline blobs](../../crates/vint-gpu/src/pipeline/blobs.rs#L3) depend on translated code, root signature and state. A driver can also refuse a matching blob. Preserve the original keys.
2. The [usage list](../../crates/vint-gpu/src/pipeline/created.rs#L68) informs [compute preloading](../../crates/vint-gpu/src/pipeline/make.rs). With [no history](../../crates/vint-gpu/src/pipeline/make.rs#L1425), even unused compute pipelines qualify. This requires empty usage, drawn, hot, learned, opening and legacy slow sets. Check the count of previously used pipelines on relaunch. A listed creation does not guarantee a worker compiled it.
3. Record `loaded_with_blob`, `made_without`, `no_entry`, `damaged`, `refused` and `write_failed` from the [blob counters](../../crates/vint-gpu/src/pipeline/blobs.rs#L1017). They are cumulative snapshots. Reads and completed creations can be in flight at different times. A blob hit still invokes the driver. Check actual creation times and watch for the menu's [timeout](../../crates/vint-gpu/src/pipeline/make.rs#L2095).
4. Warm the target scene as well as the menu. Check that a new launch actually reuses the cache, and inspect pipeline backlog, missing draws and indirect drops during scoring. Exclude compilation runs from gameplay comparisons.

## Cold creation during a warm flight

On build `4e2335d7e81649d7…`, the isolated 45 m/s route at 1440p with FSR 4 Quality, strict waits, adaptive caching, the trained graphics history and 69 compute selections still produced new states. These flights used the warm executable identity. A warm 256-sample startup probe covers the tested states only.

- `pre11ownedtimed` had two large empty graphics intervals at 37.3 and 90.0 s. Of the first 1,158 ms gap, a mesh mask wait took 1,062 ms. In the second 1,079 ms gap two consecutive compute waits took 212 and 828 ms. The render audit reported all three ready. The parent's key and both compute keys were absent from the frozen selection and usage files. The flight had a very different draw population, so use it for hitch attribution only.
- `pre11tablesclean` had a 12,750.558 ms frame ending 90.5 s into the flight. The counts of compute creations without a blob went from zero to one to two. Their cumulative time rose to 6,190.0 and 12,726.2 ms during the freeze. Two compute states appeared in the new usage history outside the frozen profile. These times strongly implicate driver compilation. The timing-off flight has no per-call key trace to prove the association. A later snapshot with zero pipelines being made cannot exclude compilation earlier in the frame.
- That flight activated descriptor reuse. Preserve the full frame in throughput and tail statistics. Compare a profile on the same executable after training, record both startup and runtime cost, and distinguish persistent driver caching from the effect of changing preload. Never purge a user's cache to recreate cold conditions.

## Flight stall samples

For bench builds only, `VINT_FLIGHT_STACKS=1` on the isolated flight enables the [reporter](../../crates/vint-hle/src/benchfly.rs#L1923) after frame callbacks start. A [watch](../../crates/vint-hle/src/benchfly/stalls.rs) polls their count at the existing 100 ms cadence. After 500 ms of observed inactivity it asks for a snapshot, then one more after at least another 500 ms of inactivity on that frame. There are at most eight per flight. Advances restart the delay. A long GPU frame need not halt the callbacks immediately.

Use the sample numbers and Unix timestamps in standard error. The [process-local stack walk](../../crates/vint-loader/src/stacks.rs#L94) emits a clock line where Windows provides the thread ID, creation time and cumulative kernel and user ticks. Match the ID **and** creation time. Divide the sum of the two CPU deltas by 10,000 to get CPU ms. The threads are sampled in sequence. Check the reported walk duration before attributing waits. Stack collection briefly suspends each inspected thread. Treat these runs as diagnostics, keep the files private and unset the switch for comparisons.
