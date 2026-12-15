---
id: "streaming"
title: "Texture streaming, residency and pipeline stalls"
kind: "source"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["mips","texture","storage","residency","vram","pipeline","shaders","descriptors","stutter"]
symbols: ["Host::texture_send","with_mips","take_into","Store::trim","Figures::target","pipeline_wait_budget","VINT_FLIGHT_STACKS","dump_stacks_with_cpu"]
---

# Texture streaming, residency and pipeline stalls

## From asset request to visible texture

Trace [storage submit](../../crates/vint-hle/src/modules/dstorage.rs#L1142), [read](../../crates/vint-hle/src/modules/dstorage.rs#L1488) and [unpack](../../crates/vint-hle/src/modules/dstorage.rs#L1382) separately from graphics submission. [Mip handles](../../crates/vint-gpu/src/mips.rs#L1) represent streamed levels. Once bytes arrive, the data is detiled into upload memory. Changes complete in order, preserving levels held by the earlier texture. Correlate by handle **and generation** across reuse.

[Host::texture_send](../../crates/vint-gpu/src/host.rs#L8681) runs under the submission lock. The useful measurements are acquisition and hold time for the [MIPS mutex](../../crates/vint-gpu/src/mips.rs#L513), [submission trimming](../../crates/vint-gpu/src/mips.rs#L2082), the [OPS queue swap](../../crates/vint-gpu/src/mips.rs#L554), texture-event draining, command recording and [graphics execution plus descriptor changes](../../crates/vint-gpu/src/host.rs#L9070). Distinguish uploads, on-card reuse copies and handle changes. Count operations, subresources, bytes, resource creations, barriers and mirrored slots.

Two attribution traps matter for the [observed slowdown](observations.md).

- `cpu profile` field `tex` covers [TextureSend through the next stage](../../crates/vint-gpu/src/host.rs#L11990), including open buffer use processing. A wider `tex` stage can originate outside texture uploads.
- `cpu profile2` field `mips` includes taking operations plus an [estimated share of the common tail](../../crates/vint-gpu/src/host.rs#L9206). Mixed work splits the tail in half. Compare `cpu profile3` operations, find, recording, execution and post times with direct tracing before assigning a cost. CPU execution time around `ExecuteCommandLists` does not time GPU completion.

## Memory pressure

[video_memory](../../crates/vint-gpu/src/host.rs#L17443) queries local and nonlocal usage and budgets. [Figures::target](../../crates/vint-gpu/src/cardmem.rs#L122) leaves the larger of 256 MiB and 1/16 of the effective budget free. Placement has [additional limits](../../crates/vint-gpu/src/cardmem.rs#L320). The raw CSV budget can differ from the effective budget under `--card-budget`. This is separate from the title's `--stream-budget`.

[Store::trim](../../crates/vint-gpu/src/mips.rs#L1988) removes the oldest kept textures under pressure and considers pending releases. The [default kept ceiling](../../crates/vint-gpu/src/mips.rs#L3201) is target/24 clamped to 128–512 MiB. `VINT_KEPT_MIPS_MB=0` removes this ceiling only. It does not disable caching. Correlate free space, nonlocal growth, evictions, re-creations, reuse distance and visible mip changes. Shared usage alone is insufficient to establish paging. Validate paging with a residency trace. Check the [kept texture diagnostic](../../crates/vint-gpu/src/mips.rs#L2095) in a separate diagnostics build when changing reuse.

For traversal spikes, compare the same path after warm-up and after sustained streaming. More misses and upload bursts despite ample headroom favour cache churn. Falling headroom plus paging and long GPU gaps favour residency pressure. If the card is idle while storage queues build up, measure worker scheduling and decompression against [launcher settings](../../release/vint.ps1#L589) before changing pool sizes.

## Pipeline and rendering controls

[Pipeline readiness](../../crates/vint-gpu/src/pipeline/make.rs#L681) decides whether work can run. [Smooth compilation](../../crates/vint-gpu/src/pipeline/make.rs#L785) may omit repeatable draws beyond a wait budget while one-time work still waits. Inspect [PipelineWaitUs](../../crates/vint-gpu/src/pipeline/make.rs#L2098), `dropped`, `pipelines_making` and differences in cumulative shader cache counts. Use a cold/warm pair with the same save, resolution, replacements and shader flags. Reject a speedup from missing work.

For persistent slow scenes with full queues, compare [card zone reports](../../crates/vint-gpu/src/cardzones.rs#L1145) by pass and pipeline. Change only internal resolution in a separate diagnostic run. If draw or dispatch duration tracks pixels while host and copy stalls remain stable, investigate translated shader cost, pass count and barriers. Restore image settings for acceptance.

## Concurrent cache writers

[Pipeline blobs](../../crates/vint-gpu/src/pipeline/blobs.rs#L926) publish from a separate temporary file for each writer in the destination directory. The [created-pipeline journal](../../crates/vint-gpu/src/pipeline/created.rs#L397) allows other readers on Windows and excludes competing writers. [Saving a batch](../../crates/vint-gpu/src/pipeline/created.rs#L499) acquires both files before draining recipes, checks for stale disk state and retries queued work in order after contention. A capture from one process may lag another until the next successful save.

The [offline conversion cache](../../crates/vint-pipeline/src/cache.rs#L86) also checks the resolved shard path and publishes immutable entries. A concurrent winner counts as success only after a byte comparison. Keep compiler options in the cache identity. Equivalent translations should keep the previous key.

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

Resolve the actual directory from the launch log and [launcher](../../release/vint.ps1#L125). On this Windows installation the default is `%LOCALAPPDATA%\vint\cache`. Copy the complete tree once to an empty directory outside the checkout with the installed instance closed. Set `VINT_CACHE_DIR` only on the test child. Keep the same test directory across warm repeats. Do not mirror the installation back over new entries.

1. The [shader key](../../crates/vint-gpu/src/shader_cache.rs#L64) includes translator sources, version, host settings and translation switches. Compiled [pipeline blobs](../../crates/vint-gpu/src/pipeline/blobs.rs#L3) depend on translated code, root signature and state. A driver can also refuse a matching blob. Preserve the original keys.
2. The [usage list](../../crates/vint-gpu/src/pipeline/created.rs#L65) informs [compute preloading](../../crates/vint-gpu/src/pipeline/make.rs#L1353). With [no history](../../crates/vint-gpu/src/pipeline/make.rs#L1390), even unused compute pipelines qualify. This requires empty usage, drawn, hot, learned, opening and legacy slow sets. Check the count of previously used pipelines on relaunch. A listed creation does not guarantee a worker compiled it.
3. Record `loaded_with_blob`, `made_without`, `no_entry`, `damaged`, `refused` and `write_failed` from the [blob counters](../../crates/vint-gpu/src/pipeline/blobs.rs#L1017). They are cumulative snapshots. Reads and completed creations can be in flight at different times. A blob hit still invokes the driver. Check actual creation times and watch for the menu's [timeout](../../crates/vint-gpu/src/pipeline/make.rs#L1953).
4. Warm the target scene as well as the menu. Check that a new launch actually reuses the cache, and inspect pipeline backlog, missing draws and indirect drops during scoring. Exclude compilation runs from gameplay comparisons.

## Cold creation during a warm flight

On build `4e2335d7e81649d7…`, the isolated 45 m/s route at 1440p with FSR 4 Quality, strict waits, adaptive caching, the trained graphics history and 69 compute selections still produced new states. These flights used the warm executable identity. A warm 256-sample startup probe covers the tested states only.

- `pre11ownedtimed` had two large empty graphics intervals at 37.3 and 90.0 s. Of the first 1,158 ms gap, a mesh mask wait took 1,062 ms. In the second 1,079 ms gap two consecutive compute waits took 212 and 828 ms. The render audit reported all three ready. The parent's key and both compute keys were absent from the frozen selection and usage files. The flight had a very different draw population, so use it for hitch attribution only.
- `pre11tablesclean` had a 12,750.558 ms frame ending 90.5 s into the flight. The counts of compute creations without a blob went from zero to one to two. Their cumulative time rose to 6,190.0 and 12,726.2 ms during the freeze. Two compute states appeared in the new usage history outside the frozen profile. These times strongly implicate driver compilation. The timing-off flight has no per-call key trace to prove the association. A later snapshot with zero pipelines being made cannot exclude compilation earlier in the frame.
- That flight activated descriptor reuse. Preserve the full frame in throughput and tail statistics. Compare a profile on the same executable after training, record both startup and runtime cost, and distinguish persistent driver caching from the effect of changing preload. Never purge a user's cache to recreate cold conditions.

## Flight stall samples

For bench builds only, `VINT_FLIGHT_STACKS=1` on the isolated flight enables the [reporter](../../crates/vint-hle/src/benchfly.rs#L1819) after frame callbacks start. A [watch](../../crates/vint-hle/src/benchfly/stalls.rs) polls their count at the existing 100 ms cadence. After 500 ms of observed inactivity it asks for a snapshot, then one more after at least another 500 ms of inactivity on that frame. There are at most eight per flight. Advances restart the delay. A long GPU frame need not halt the callbacks immediately.

Use the sample numbers and Unix timestamps in standard error. The [process-local stack walk](../../crates/vint-loader/src/stacks.rs#L94) emits a clock line where Windows provides the thread ID, creation time and cumulative kernel and user ticks. Match the ID **and** creation time. Divide the sum of the two CPU deltas by 10,000 to get CPU ms. The threads are sampled in sequence. Check the reported walk duration before attributing waits. Stack collection briefly suspends each inspected thread. Treat these runs as diagnostics, keep the files private and unset the switch for comparisons.
