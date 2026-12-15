---
id: "capture"
title: "Capture guide and counter dictionary"
kind: "runbook"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["bench","tracy","diagnostics","csv","performance","gpu-time","percentiles","clocks"]
symbols: ["perflog::second","card_clock_line","Host::card_clock","SUBMISSION_US","PREPARING","COPY_BACK","framewaits"]
---

# Capture guide and counter dictionary

For a live release recording, start with [the play session guide](gameplay.md). Use the [build matrix](runtime.md) first. Begin with release for final timing. On a separate bench build, set these variables for the child process or enter the equivalent launcher Extra values. Start a fresh process for each variant because many switches are read once.

```powershell
$env:VINT_PERF_LOG = '1'
$env:VINT_CARD_CLOCK = '1'
```

Leave `VINT_GPU_TIMING` **absent**, including in inherited settings. [late()](../../crates/vint-gpu/src/host.rs#L4645) tests presence, so even `0` disables the normal send-ahead path. Keep other profiling switches off in the baseline. Retain stdout, stderr, settings, CSV, binary hash and feature list together.

## Instrumentation ladder

| Need | How to obtain it | Limit |
|---|---|---|
| Summary windows | [bench feature and VINT_PERF_LOG](../../crates/vint-gpu/src/perflog.rs#L29). Check the `perf log: a row a second` message and [output path](../../crates/vint-gpu/src/perflog.rs#L284), normally `logs/perf-*.csv`, otherwise the working directory. Ctrl+F9 increments `mark`. | Logs flush on the presenting thread. Check perturbation against release. Discard windows crossing phase boundaries. |
| Queue gaps | [VINT_CARD_CLOCK=1](../../crates/vint-gpu/src/host.rs#L7716) enables idle and held-time tracking. Check for `card's clock: no thread`, verify clock threads and cross-check a known idle segment in a timeline. | Overlay alone may enable idle tracking without held-time tracking. `VINT_PERF_LOG` alone does not enable either. |
| CPU waits and copies | Add `VINT_LOG=info,vint_gpu::host=debug` for a short repeat. [Filtering](../../crates/vint-core/src/logging.rs#L94) permits debug when requested. Search for `by what settled`, `the copy queue per frame`, `changes of title memory's mapping`. | [diagnostics](../../crates/vint-gpu/src/copystat.rs#L10) adds write-watch, guard, snapshot and pipeline-wait counters. `VINT_CPU_PROFILE=1` enables [recording counters](../../crates/vint-gpu/src/prof.rs#L1) using up to 64 cache-line-separated writer slots. Updates racing a report may move between adjacent reports. Timers sum across threads and nested scopes can overlap. A zero recording count with this off is uninformative. |
| Work by pass | Add `VINT_CARD_TIMES=1` for a short capture. Read [card sums](../../crates/vint-gpu/src/cardzones.rs#L1145), [frame waits](../../crates/vint-gpu/src/framewaits.rs#L394) and the waiting-before-start breakdown. Bench includes [more title marks](../../crates/vint-gpu/src/cardzones.rs#L327). | Check dropped marks. [Copy lists have no timestamps](../../crates/vint-gpu/src/cardzones.rs#L45). Other unmarked work also creates gaps. Overlapping queues cannot be added. |
| Graphics queue gaps | For a bench flight add `VINT_GPU_PROFILE=1` with card times and [export individual lists](gpupasses.md). | Check clock fit, coverage, post-roll and event loss. The observer brackets fence visibility on the CPU. |
| Individual frame | Capture a Tracy build. [VINT_TRACY_WAIT](../../crates/vint-tracy/src/lib.rs#L52) accepts a finite positive timeout in seconds, including fractional values. An invalid timeout skips the wait. Each poll sleeps for at most the remaining interval. Locate `the title's present`, submission stages, relay and GPU zones. Supplement with PIX timing or ETW GPU scheduling and residency events. | Verify the clocks and IDs line up. Use matched release repeats to price the profiler overhead. |

## CSV semantics

The [header and writer](../../crates/vint-gpu/src/perflog.rs#L158) and [meter](../../crates/vint-gpu/src/host.rs#L15945) define the columns. Rows are emitted on a present after at least one second, so a stall can lengthen a row. `unix_ms` is write time, `seconds` starts with the log. Use interval-level data for whole-run tails.

| Fields | Meaning and failure mode |
|---|---|
| `fps`, `frame_ms`, `present_p50_ms`, `present_p95_ms`, `present_p99_ms`, `present_max_ms` | Counted title presents and their interval distribution in this window. Generated display frames are a separate population. Averages of row percentiles do not recover a run percentile. |
| `preparing_ms`, `gpu_wait_ms` | [Submission counters](../../crates/vint-gpu/src/host.rs#L15982) per frame. Late preparation [subtracts timed settles](../../crates/vint-gpu/src/host.rs#L12154) and starts [after early blocking](../../crates/vint-gpu/src/host.rs#L11757). Wait includes [CPU relay waits](../../crates/vint-gpu/src/host.rs#L6823) and [synchronous elapsed time](../../crates/vint-gpu/src/host.rs#L12335). It cannot measure all GPU work or all GPU dependencies. |
| `copy_ms`, `copy_mb`, `copyback_ms`, `copyback_mb` | [Preparation counters](../../crates/vint-gpu/src/host.rs#L14933) and [landing accounting](../../crates/vint-gpu/src/host.rs#L10668). Bytes use decimal MB. Copies are part of preparation. Back work can overlap. Compare the separate `cpu profile3` buffer sends in [MiB](../../crates/vint-gpu/src/host.rs#L16398). |
| `card_busy_pct`, `card_idle_ms`, `card_idle_behind_vint_ms`, `card_idle_title_ms` | [Busy](../../crates/vint-gpu/src/host.rs#L1664) is derived from the time neither tracked queue had work outstanding. Without live tracking, zero idle produces **100% busy**. Behind means overlapping measured submitter work. Title is the residual, which can include pacing. No field measures shader occupancy. |
| `submit_stood_ms`, `card_both_queues_ms`, `graphics_waits_compute_ms`, `compute_waits_graphics_ms` | [Queue clock](../../crates/vint-gpu/src/host.rs#L1385) tracks submitter waits, potential concurrency and mutual waits. Inspect the actual copy queue independently. |
| `process_cpu_pct`, `thread1_pct`, `submit_pct` | [Process share](../../crates/vint-gpu/src/overlay/threads.rs#L3) uses all logical processors. Thread shares use one. Missing samples may default to zero. |
| `ram_private_mb`, `ram_commit_mb`, `pc_free_mb`, `vram_used_mb`, `vram_budget_mb`, `shared_used_mb` | MiB despite suffix. Track local headroom and nonlocal growth over time. Treat unavailable budget queries as missing. [Placement and residency](streaming.md) need supporting evidence. |
| `pipelines_making`, `shader_cache_hits`, `shader_cache_misses`, `draws`, `dropped`, `indirect` | Pipeline count is a snapshot. Difference cumulative cache counts between rows. Draw and drop rates are per frame. [Indirect](../../crates/vint-gpu/src/list.rs#L2938) counts dropped indirect executions. |

## Repeatable motion

[benchfly](../../crates/vint-hle/src/benchfly.rs#L1) describes a scripted route. [Launcher benchmark mode](../../release/vint.ps1#L693) configures one lap at 45 m/s, 3 m above the route with a 35 s settle. Its [fixed preset](../../release/vint.ps1#L1486) selects Series X, 1440p, FSR 4 Native AA, no generated frames and adaptive caching. This differs from the Quality runs in the [private lab](lighting.md). Record route completion, speed, loading and respawns.

Stage a plain copy of the desired save under `bench/save` outside the checkout. The [save helper](../../release/vint.ps1#L1496) requires a title ID and nonempty seed, prepares a unique data root under `bench-data` and copies existing settings before applying the preset. These copies persist. [bench-watch.ps1](../../release/bench-watch.ps1#L6) checks PID, process name and start time before waiting on that child. It expects a single new performance log. Its lows are percentiles of **per-second FPS rows**. Use the raw frame series for acceptance. Run the [synthetic launcher checks](../../tools/test-vint-launcher.ps1) without starting the game.

## Raw frame and texture timing

The local bench extension requires both `VINT_PERF_LOG=1` and `VINT_FRAME_CSV=1`. Use a fresh working directory outside the checkout for each run. [Sample](../../crates/vint-gpu/src/perflog.rs#L400) creates `frames-<pid>.csv` there with exclusive creation. Check for creation and write warnings. [Flush](../../crates/vint-gpu/src/perflog.rs#L388) runs with the one-second report. Allow time for another report after the scored segment.

- `unix_us` is the sample's wall time for alignment with input logs. Use `interval_us` from the [monotonic present meter](../../crates/vint-gpu/src/host.rs#L15948) for frame-time statistics. Exclude the first interval and any interval crossing a phase boundary.
- [Texture counters](../../crates/vint-gpu/src/perflog.rs#L371) accumulate complete [texture_send](../../crates/vint-gpu/src/host.rs#L8681) calls between samples. `calls` includes empty calls. The four nanosecond columns cover mip submission and operation collection, event collection, shared processing through submission and cleanup, then descriptor slots. Sum the four for CPU elapsed time inside the measured region. The third stage includes command recording and driver calls. It does not measure DMA duration.
- The counter lock and buffered writes add cost. Compare with an uninstrumented release control. The text report's broader `tex` stage also includes open-buffer work. Inspect it separately.

For dependency attribution, add frame tokens, submission IDs, queue and fence values, reason, producer and consumer to a separate trace. Neither CSV identifies the producer that blocked a frame.

## Indexed buffer pass totals

The bench [per-second accumulator](../../crates/vint-gpu/src/perflog.rs#L134) adds six columns to the right of the existing queue fields. Each completed pass is assigned once at its end. Sum the columns over complete intervals inside the case. Divide `pick_total_us` and `pick_slots` by `pick_passes` to obtain the elapsed microseconds and slots per pass. `pick_worker_passes` counts passes that handed off their CPU indexes and received them back. `pick_join_us` measures elapsed time for the final flush and return including any remaining publication. Divide by worker passes only. Zero worker passes makes that rate unavailable. `pick_unowned` is the total number of spans on the individual refresh path before any within-frame skip. Elapsed time includes scheduling and may overlap GPU work. Never add join time to the pass time. See the [worker experiment](idle.md).
