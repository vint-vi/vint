---
id: "trace"
title: "Tracing streaming and pipeline creation across a title frame"
kind: "runbook"
revision: "80db28ad7160decbbc52b2cce19f010408952912b48d2e83616f63b536e6ba08"
tags: ["streaming","dstorage","trace","pipeline","queue","freeze","bench","driving"]
symbols: ["VINT_STREAM_TRACE","VINT_DRIVE_BENCH","VINT_DRIVE_MANUAL","VINT_FREECAM","VINT_HOUSE_WALK","track_walk","trace_pipeline","texture_send"]
---

# Tracing streaming and pipeline creation across a title frame

Use the [bench build and raw frame log](capture.md). In separate child processes with fresh working directories outside the repository, enable `VINT_STREAM_TRACE=1`, `VINT_FRAME_CSV=1`, `VINT_PERF_LOG=1`, `VINT_CARD_CLOCK=1` and `VINT_CARD_TIMES=1`. The [writer](../../crates/vint-gpu/src/streamtrace.rs#L23) creates `stream-<pid>.csv` exclusively, using a bounded 65,536-event channel and a background thread. Keep at least a few seconds of post-roll. Reject any loss counter, write warning or missing time range. Allow several hundred MB per urban capture.

## Route and input

- [The built-in loop](../../crates/vint-hle/src/benchfly.rs#L1) drives streaming by setting the player position every update. Use `VINT_DRIVE_BENCH=1`, `VINT_DRIVE_LAPS=2`, `VINT_DRIVE_SPEED=45`, `VINT_DRIVE_UP=3`, `VINT_DRIVE_SETTLE=35`, `VINT_DRIVE_TAPS=0` and `VINT_DRIVE_GOD=1`. Set `VINT_DRIVE_DIR` and `VINT_DRIVE_DONE` to a private output folder and its done file. Confirm no respawns. The guard only detects large moves. It does not grant invulnerability.
- This is a wall-clock traversal. During a freeze, [distance advances](../../crates/vint-hle/src/benchfly.rs#L1726) while the title misses intermediate samples. A stall can skip several hundred metres. Use the recorded lap times and check focus lag. Avoid calling a speed × time estimate a measured vehicle odometer.
- The local bench extension `VINT_DRIVE_MANUAL=1` uses the [same start setup](../../crates/vint-hle/src/benchfly.rs#L635) and `VINT_DRIVE_NODE=0` through `5`. It skips automatic flight, accepts [live controller inputs](../../crates/vint-hle/src/modules/gameinput/script.rs#L25) and samples the player position and heading in `track.csv` every 100 ms. A `finish` file requests the end of sampling. Use landmarks, track and inputs together to identify a driven segment. Reject a discontinuity, collision or prolonged stop from a speed comparison. The pose is sampled as the game updates it. Use a multi-sample window for speed.
- In a bench build with `VINT_DRIVE_BENCH=1`, use `VINT_HOUSE_WALK=1` at the saved home. Leave the manual road flag, node and death guard unset. [Route selection](../../crates/vint-hle/src/benchfly.rs#L429) rejects a road setup combined with the walk. After entering gameplay, the driver presses forward for three seconds, waits five seconds and sets noon. It [returns before the warp](../../crates/vint-hle/src/benchfly.rs#L633). The [position recorder](../../crates/vint-hle/src/benchfly.rs#L454) writes the same columns as the manual drive. Use the [one-circuit walking tool](walking.md) and live controller file for ordinary locomotion. The drive speed, height and lap count do not control the walker. Accept a walk only after verifying actual movement, path and arrival at the intended rooms. Keep the original saves outside the run and the walk separate from flight scores.

## Interpreting the event file

After a clean flight, run `python tools/flight_gaps.py <capture-folder> --min-ms 1000` on the folder containing `tp-log.txt`, one raw frame CSV and its matching stream CSV. This reads the files without launching the game. Check the run log for write failures, the done file for success and the final flight report for zero respawns. The JSON identifies the raw frame line, unique time in compute waits and the subset with concurrent creation of the same key prefix. It also reports CPU texture time, worker I/O, relay and meter overlap. Only compute wait and residual partition the frame. The final interval is included if it started in the flight and most of it elapsed before the end hook. Inspect the [measured examples](flight.md).

`end_us` is Unix wall time when a probe fires. Subtract `duration_us` (monotonic elapsed time, truncated to microseconds) for its approximate start. Events from different threads can arrive out of order. Use the interval between adjacent [present counts](../../crates/vint-gpu/src/host.rs#L16824) as a time window. Check wall time against the monotonic interval. Match CPU spans by identifier and thread, intersect them with the window and union the clipped spans per category. A worker active during a gap can be independent of it.

| Events | IDs and scope |
|---|---|
| [queue](../../crates/vint-hle/src/modules/dstorage.rs#L998), [io](../../crates/vint-hle/src/modules/dstorage.rs#L814), source, served, io_land | Request sequence. Detail is queue lane, destination bytes, source bytes or served enum as applicable. Queue measures submission to dequeue. Worker time includes destination landing, file release and completion. Source size is requested bytes even on cache hits. |
| [read, inflate, bcpack, write, store](../../crates/vint-hle/src/modules/dstorage/stats.rs#L51) | Attribute by nesting within a worker on the same thread. Write may include reading, inflation or decoding. Store includes lookup and population. Timings are inclusive. |
| [status](../../crates/vint-hle/src/modules/dstorage.rs#L1119), staging_full | Status submission to publication, and staging refusals with lane and staged bytes. Neither establishes when a title thread first needed a result. |
| [mip_ready](../../crates/vint-gpu/src/mips.rs#L1348), [detile](../../crates/vint-gpu/src/mips.rs#L2226), [publish](../../crates/vint-gpu/src/host.rs#L9570), [texture](../../crates/vint-gpu/src/host.rs#L9758) | Completing mip buffer's handle, detile source bytes, submission plus handle at publication, then CPU texture processing per submission with op count. Publication marks host work enqueued. It is not GPU completion or the first shader read. Do not treat a reused handle as permanent identity. |
| [compile and pipeline_wait](../../crates/vint-gpu/src/pipeline/make.rs#L2276) | First 64 bits of the pipeline key stored as an unsigned decimal, plus compute flag. Convert to 16 hex digits, check uniqueness against usage history, match nested or concurrent creation. The creation path includes cached loads. A thread may [make the pipeline itself](../../crates/vint-gpu/src/pipeline/make.rs#L978) while others wait. Durations below 100 µs omitted. |
| [submit](../../crates/vint-gpu/src/host.rs#L12228), submission, pieces, [relay](../../crates/vint-gpu/src/host.rs#L7182), land, card_wait, forced_sweep, sweep | Queue and list count for submit, ID and queue for submission. Relay ID is a reason. Submit, pieces, land and card_wait omit spans below 100 µs, sweep below 50 µs. Forced sweep includes settling. |
| [copy_check, copy_wait](../../crates/vint-gpu/src/host.rs#L9040), [pieces_wait](../../crates/vint-gpu/src/host.rs#L11803) | Fence value and queue index. These indicate dependency checks, waits enqueued and the reverse dependency. No duration is inferred from an enqueued GPU wait. |
| boundary, [present](../../crates/vint-gpu/src/host.rs#L17377), [swap](../../crates/vint-gpu/src/host.rs#L16187), [meter](../../crates/vint-gpu/src/host.rs#L16852) | Title update number, host present, swap call and periodic reporting work. Immediate includes the swap in present. Native Smooth can issue the swap later on the worker. Join by frame ID. |

[GPU timing](../../crates/vint-gpu/src/cardzones.rs#L56) is aggregated across a report window. Some groups overlap, including subdivisions of gaps between lists. A gap following a copy wait can include ordinary scheduling. Use a routing intervention to price it. Monitoring, extra marks and trace writes perturb timing. Keep a lighter comparison and use identical probes within a pair.

## Texture submission breakdown

Use [texture_profile.py](../../tools/texture_profile.py) with `python tools/texture_profile.py <capture-folder>` for per-frame means from the first lap marker through the last. It bins spans by completion time. The unassigned value subtracts only outer subspans from the measured texture envelope. It includes the slot work, drains without lists, uninstrumented gaps, clock rounding and probe overhead.

With `VINT_STREAM_TRACE=1` on the updated bench build, group the following records by submission ID and thread. Detail counts and duration in microseconds are separate fields. Keep zero-duration records for counts.

| Event | Measurement and detail |
|---|---|
| [tex_setup](../../crates/vint-gpu/src/host.rs#L9162) | Ordering the submission, list acquisition and markers. Detail is the mip operation count. |
| [mip_plan](../../crates/vint-gpu/src/host.rs#L9204) | Inclusive CPU time to prepare and record all mip operations. Contains the next three rows. |
| mip_lookup_sum | Sum of timed lookups for distinct textures, including creation, rounded down per lookup. Detail counts previously unmade textures. This aggregate has no contiguous start time. |
| [mip_barrier](../../crates/vint-gpu/src/host.rs#L9260), [mip_restore](../../crates/vint-gpu/src/host.rs#L9449) | CPU time issuing transitions before copies and returning to rest. Detail counts transitions, not calls. |
| [mip_regions](../../crates/vint-gpu/src/host.rs#L9338), mip_retained | One span for the combined copy loop, with upload region count. The companion counter gives on-card retained regions. Sum the counts to cost a region. |
| [tex_upload](../../crates/vint-gpu/src/host.rs#L9389), [tex_execute](../../crates/vint-gpu/src/host.rs#L9557) | Separate texture-event uploads and their count, then shared close, submit and list bookkeeping. |
| [mip_publish](../../crates/vint-gpu/src/host.rs#L9564), [mip_retire](../../crates/vint-gpu/src/host.rs#L9579), [mip_remake](../../crates/vint-gpu/src/host.rs#L9603) | Publication, clearing and retirement, then descriptor lookups and remakes. Counts are shows, distinct textures and slots respectively. |

Use the raw frame series for headline CPU time. Frame buckets by span end can differ at boundaries. These subspans exclude parts of the drain and include probe overhead. None directly measures a GPU copy duration. Compare like builds. See [selective prewarming and mip trials](tuning.md).

## Texture cleanup and retained memory

The [descriptor comparison](descriptors.md) adds `desc_registry` for elapsed time entering the registry in `hold` (nested inside `desc_hold`, including uncontended acquisitions and scheduling) and `desc_reused` for physical writes skipped after successful equivalent-view checks (count only, nested inside `desc_event`). `desc_same` counts the earlier unchanged-record path. None measures the number of unique handles. Missing zero-count records are normal. In `bench` mode the [submission aggregates](../../crates/vint-gpu/src/streamtrace.rs#L123) are local to the submission thread.

- After remake, [scratch cleanup](../../crates/vint-gpu/src/host.rs#L9624) emits `tex_clear` (operations). `tex_linger_add` tracks unbinds, `tex_release` drains upload objects and retires buffers, and [tex_mirror](../../crates/vint-gpu/src/host.rs#L9686) processes immediate mirror handles. `tex_due` gathers delayed handles, [tex_flip](../../crates/vint-gpu/src/host.rs) retries them, [tex_linger_scan](../../crates/vint-gpu/src/host.rs#L9726) finds expired entries and `tex_unmake` releases expired slots. Empty or sub-microsecond stages can be omitted. Scan has no item count.
- [Descriptor totals](../../crates/vint-gpu/src/streamtrace.rs#L142) aggregate [make_from](../../crates/vint-gpu/src/descriptor/host.rs#L1927) on the submission thread for `By::Drain` only. ID is submission, detail is calls, duration is summed µs rounded down once per aggregate. They have no contiguous start and overlap remakes, mirrors and flips. `desc_total` includes `desc_lock` acquisition, `desc_view` record and lookup, `desc_hold` decisions, [desc_event](../../crates/vint-gpu/src/descriptor/host.rs#L2262) creation and bookkeeping, `desc_keep` backing resource updates and `desc_same` unchanged keys. Keep them separate from outer stage totals.
- [Cache samples](../../crates/vint-gpu/src/mips.rs#L2903) use frame ID. Detail gives `kept_limit`, `kept_size`, `kept_budget` and `kept_used` in bytes after cap enforcement and before any further heap pressure eviction. Since the last sample, `kept_requests` includes failed lookups, `kept_hits` counts reuse of released entries, `kept_live` counts hits still in use, `kept_evictions` and `kept_evicted_bytes` count oldest-first drops. `kept_trim` times only the first nonempty trim in a frame including telemetry, which can overlap the initial drain. `kept_no_budget` marks missing figures. See [adaptive cache measurements](adaptive.md).

## Current comparison route

Use [the indoor route](walking.md) for routine profiling. Flight tools remain for historical analysis and separately requested streaming investigations. The GPU and producer readers use the validated indoor start, turn and return. A mixed trace is invalid. Record the separate diagnostic flags for CPU calls, producer timing, recording detail, copy timestamps, render audit, uploads and streaming. Never compare its FPS with a clean control as an optimisation.

## Matched free-camera flight

Use the [EngineHook 3.2.0 camera port](../../crates/vint-hle/src/freecam.rs) to compare route 1 across renderers. It starts in the city with the opening scripts suppressed. The player follows the camera at 15:00 in clear weather. Traffic and pedestrians can differ across flights.

Build with `cargo build --locked --release -p vint --features bench --target-dir target/bench`. The [installer](../../apps/vint/src/run.rs#L249) is absent from ordinary builds. Set `VINT_FREECAM` only on the bench child, to a fresh absolute folder outside all checkouts. Leave `VINT_DRIVE_BENCH` unset. Give the process its own working directory, `VINT_DATA_DIR` with settings only and a separate warmed `VINT_CACHE_DIR`. The camera does not isolate saves. Disable mods and frame generation. For clean runs use `VINT_FRAME_CSV=1`, `VINT_PERF_LOG=1` and `VINT_CARD_CLOCK=1` with detailed timers off. Collect pictures and [GPU profiles](gpupasses.md) in separate flights.

The [flight](../../crates/vint-hle/src/freecam/flight.rs) settles for 10 seconds, flies the route for 60, returns for 5 and repeats it for 60. Wait for `done.txt`, allow the logs to flush and close the child normally. For GPU profiles allow at least seven seconds of post-roll. Require `measured ended, spoiled None` and inspect file waits, driver compilation, dropped work and timing coverage. A pause or more than 30 [presents](../../crates/vint-gpu/src/queue.rs#L999) between script updates spoils the measurement. A failed flight also writes a completion marker.

In `freecam.txt` take the Unix seconds at `next part Measured` and `measured ended`. Use frame rows whose `unix_us` falls after the first marker through the last. The `measured started` line follows the first measured update. Check the actual FSR dispatch sizes and effective graphics settings in each log. A named console profile alone does not establish equal picture quality. Keep these results separate from the driving and indoor routes.
