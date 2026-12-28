---
id: "capture"
title: "Capture guide and counter dictionary"
kind: "runbook"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["bench","tracy","diagnostics","csv","performance","gpu-time","percentiles","clocks"]
symbols: ["perflog::second","card_clock_line","Host::card_clock","SUBMISSION_US","PREPARING","COPY_BACK","framewaits","RefreshStats","VINT_REFRESH_STATS","proxy_generated"]
---

# Capture guide and counter dictionary

For a live release recording, start with [the play session guide](gameplay.md). Use the [build matrix](runtime.md) first. Begin with release for final timing. On a separate bench build, set these variables for the child process or enter the equivalent launcher Extra values. Start a fresh process for each variant because many switches are read once.

```powershell
$env:VINT_PERF_LOG = '1'
$env:VINT_CARD_CLOCK = '1'
```

Leave `VINT_GPU_TIMING` **absent**, including in inherited settings. [late()](../../crates/vint-gpu/src/host.rs#L4908) tests presence, so even `0` disables the normal send-ahead path. Keep other profiling switches off in the baseline. Retain stdout, stderr, settings, CSV, binary hash and feature list together.

## Instrumentation ladder

| Need | How to obtain it | Limit |
|---|---|---|
| Summary windows | [bench feature and VINT_PERF_LOG](../../crates/vint-gpu/src/perflog.rs#L29). Check the `perf log: a row a second` message and [output path](../../crates/vint-gpu/src/perflog.rs#L284), normally `logs/perf-*.csv`, otherwise the working directory. Ctrl+F9 increments `mark`. | Logs flush on the presenting thread. Check perturbation against release. Discard windows crossing phase boundaries. |
| Queue gaps | [VINT_CARD_CLOCK=1](../../crates/vint-gpu/src/host.rs#L8199) enables idle and held-time tracking. Check for `card's clock: no thread`, verify clock threads and cross-check a known idle segment in a timeline. | Overlay alone may enable idle tracking without held-time tracking. `VINT_PERF_LOG` alone does not enable either. |
| CPU waits and copies | Add `VINT_LOG=info,vint_gpu::host=debug` for a short repeat. [Filtering](../../crates/vint-core/src/logging.rs#L94) permits debug when requested. Search for `by what settled`, `the copy queue per frame`, `changes of title memory's mapping`. | [diagnostics](../../crates/vint-gpu/src/copystat.rs#L10) adds write-watch, guard, snapshot and pipeline-wait counters. `VINT_CPU_PROFILE=1` enables [recording counters](../../crates/vint-gpu/src/prof.rs#L1) using up to 64 cache-line-separated writer slots. Updates racing a report may move between adjacent reports. Timers sum across threads and nested scopes can overlap. A zero recording count with this off is uninformative. |
| Work by pass | Add `VINT_CARD_TIMES=1` for a short capture. Read [card sums](../../crates/vint-gpu/src/cardzones.rs#L1220), [frame waits](../../crates/vint-gpu/src/framewaits.rs#L394) and the waiting-before-start breakdown. Bench includes [more title marks](../../crates/vint-gpu/src/cardzones.rs#L447). | Check dropped marks. [Copy lists have no timestamps](../../crates/vint-gpu/src/cardzones.rs#L45). Other unmarked work also creates gaps. Overlapping queues cannot be added. |
| Graphics queue gaps | For a bench flight add `VINT_GPU_PROFILE=1` with card times and [export individual lists](gpupasses.md). | Check clock fit, coverage, post-roll and event loss. The observer brackets fence visibility on the CPU. |
| Individual frame | Capture a Tracy build. [VINT_TRACY_WAIT](../../crates/vint-tracy/src/lib.rs#L52) accepts a finite positive timeout in seconds, including fractional values. An invalid timeout skips the wait. Each poll sleeps for at most the remaining interval. Locate `the title's present`, submission stages, relay and GPU zones. Supplement with PIX timing or ETW GPU scheduling and residency events. | Verify the clocks and IDs line up. Use matched release repeats to price the profiler overhead. |

## DXGI refresh counters

At reviewed base `970d428`, set `VINT_REFRESH_STATS=1` and restart to sample the [swap chain](../../crates/vint-gpu/src/host.rs) about once per second. Search the run log for `DXGI refresh counters`. Each line gives wall interval `elapsed_ms`, the change in [PresentCount and PresentRefreshCount](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/ns-dxgi-dxgi_frame_statistics) as `presents` and `refreshes`. The two counts cover the same pair of displayed presents. The elapsed time is between queries and can diverge from display time during stalls. Resize, failed queries and counter resets interrupt the series. Skip startup, transitions, shutdown and gaps.

The same row reports the application's accepted `originals`, `generated` and the subset `proxy_generated`. VINT counts a proxy-generated picture only after the SDK callback succeeds with one output and Present returns S_OK. Occlusion is excluded. Queueing can move a displayed picture across a sample boundary. Compare totals over a stable interval and keep these submission counts separate from DXGI display counts.

With [2× generation](frame-generation.md), compare roughly 60 presents per second with either 60 or 240 refresh events. These are DXGI observations. [Tearing flags](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/variable-refresh-rate-displays) and independent flip alone cannot establish physical panel timing. Check the live monitor counter and the driver profile for the runner.

On 27 December 2026 a private iterate build on an RX 9070 XT and AW2726DM used 2560 × 1440 borderless HDR10, a 240 Hz desktop, `VINT_SWAPCHAIN_OUTPUT=1` and the counters above. The first launch lacked replacement shaders and stopped before creating a window. With the files restored, PresentMon reported 599 independent flips in ten seconds, sync interval zero and tearing allowed. DXGI repeatedly counted 60 presents and 240 refreshes in one second. The session stayed in startup, never created the FSR generation context and timed out during suspension on close. This startup capture could not establish gameplay behaviour. A subsequent release test used the installed shader translation sources and a private copy of the warm cache. See [pipeline progress](pipeline-counts.md#translation-progress-during-startup).

### Borderless HDR gameplay, 27 December 2026

These are diagnostic observations. Compare timing within builds, as the placement prototype used the iterate profile and the original and integrated checks used release bench builds. Private outdoor runs used copied saves, mods off, a 240 Hz AW2726DM, an RX 9070 XT, 1440p Quality, Smooth FSR 4 2×, Anti-Lag 2 and HDR10. Start after reaching gameplay and stabilising, move the camera, keep the game in the foreground and exclude loading and closing. Use the game process in PresentMon and keep dropped events separate. Measure displayed intervals with `DisplayedTime`. Read the monitor's [vertical frequency](https://www.ddcutil.com/vcpinfo_output/) via DDC/CI VCP 0xAE where supported and verify the reading responds to a cap change. Cross-check against the physical output's DXGI WaitForVBlank intervals in a separate process. Use full counter rows inside the recording. Submission, display and monitor samples have separate boundaries.

| Bench SHA-256 prefix and setup | Title FPS | Displayed FPS | Displayed P05–P95 (ms) | DXGI refreshes/s | Median monitor Hz |
|---|---:|---:|---:|---:|---:|
| `05998cf02367ad` original geometry, 4K | 30.00 | 59.98 | 0.22–32.92 | 240.03 | 240 |
| Same build, 1440p buffer only | 30.00 | 59.97 | 0.16–33.79 | 240.01 | 240 |
| `7d00593ec4e2b5` iterate, inset startup, manual scheduling | 30.00 | 60.00 | 0.16–34.02 | 120.19 | 122.5 |
| Same build, inset and AMD pacing | 30.00 | 60.00 | 16.39–16.95 | 60.70 | 60.0 |
| Same combination, 66 FPS cap | 33.00 | 66.02 | 14.81–15.48 | 66.10 | 66.1 |
| `073e5068c2de47` integrated defaults, 60 FPS cap | 30.00 | 60.00 | 15.90–17.35 | 61.76 | 60.0 |

With original geometry the monitor stayed at 240 Hz for all 40 samples at 4K and 48 at 1440p. The geometry change alone allowed refresh to vary but 626 of 1,266 displayed intervals still fell below 4 ms. At the integrated defaults, the 60.03-second bench capture recorded 1,801 original returns and 1,801 successful proxy dispatches. PresentMon recorded 3,602 displayed pictures, zero drops, two intervals below 4 ms and 16 over 23 ms. The longest was 68.61 ms. Across the enclosed 58.384 seconds, DXGI counted 3,504 displayed presents and 3,606 refreshes. The independent blank rate was 61.77 Hz across the full capture. Several long frames coincided with extra refreshes. A median at target does not establish continuous one-to-one display.

The initial swap chain experiments include a failed cross-queue prototype that lost the device. That path was removed. A second-window trial restored variable refresh but would detach input from the title. The retained path keeps the original window. Runs obscured by the screen saver or another foreground window were excluded. The evidence applies to this monitor and driver, with [these eligibility checks](frame-generation.md).

### Packaged runner verification

Tested at reviewed base `970d428` with the presentation changes. Matched outdoor camera sweeps used the same RX 9070 XT, AW2726DM, 240 Hz desktop and HDR10 settings above. Each ran the actual PGO runner against a new private copy of the save, with mods off. The new launch had no size, proxy or provider override. It selected the 2560 × 1440 HDR10 chain, FSR 4.1.2 Quality at 1712 × 960, frame generation 4.0.2 and AMD swap chain 4.0.0. The desktop remained at 240 Hz. The [Anti-Lag 2 registration](frame-generation.md) was active during generation. All three runs loaded 5,987 pipeline blobs without a missing or refused blob.

| Release and cap | Visible FPS | Time on screen P05–P95 (ms) | Monitor mean Hz | Output blanks/s | DXGI presents / refreshes |
|---|---:|---:|---:|---:|---:|
| 2026.12.27.1 at 60 | 60.00 | 2.69–30.63 | 240.00 | 239.974 | Unavailable |
| 2026.12.27.3 at 60 | 60.00 | 16.48–16.83 | 60.02 | 59.999 | 2,336 / 2,336 |
| 2026.12.27.3 at 66 | 66.00 | 14.96–15.33 | 65.99 | 66.000 | 2,560 / 2,560 |

Runner SHA-256 values were `a64f38de598850d804c39dc86549abe657b3846df66ca03acdaaf8f095e9344d` and `7507a42bbb9183e6d9abced39bd1e103b3aa20f4179e73e8d19bda65473683db`. In 40.07 s on the previous release, 1,181 of 2,404 displayed pictures lasted under 4 ms and 1,202 over 23 ms. All 54 live monitor samples reported 240 Hz. The new release had neither extreme in 40.05 s. Of 2,404 pictures, 99.42% fell within 1 ms of 16.67 ms, up from zero. No drops were recorded. The 66 FPS check changed only the private cap.

PresentMon with `--track_frame_type` recorded 1,202 application frames alternating with 1,202 frames of type `Unknown` at 60 FPS and 1,322 of each at 66. [AMD documents this label for generated pictures](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/docs/techniques/frame-interpolation-swap-chain.md#frame-type-reporting). In every complete row VINT confirmed one successful callback per original. At 60 FPS those totals were 1,168 + 1,168 over 38.933 s, and at 66 FPS 1,280 + 1,280 over 38.788 s. Durations use the first interval start and last timestamp to avoid accumulating per-row millisecond rounding. In each run 36 of 38 sample intervals matched individually and the aggregate counts matched. These observations establish VRR on this configuration. They do not identify which internal pacing mode AMD selected or guarantee one refresh per picture across stalls or on other drivers.

A 60.04 s repeat without `VINT_REFRESH_STATS` recorded 1,801 application and 1,801 generated frames, alternating without a drop. The median live monitor reading was 60.0 Hz, the mean 59.98 Hz, and the independent blank rate 60.016 Hz. The middle 90% of displayed intervals ranged from 16.51 to 16.81 ms.

## Moving frame generation checks

In 2026.12.27.4, `VINT_REFRESH_STATS=1` also reports [CPU timings](../../crates/vint-gpu/src/dlssfg/telemetry.rs) in the [DXGI row](../../crates/vint-gpu/src/host.rs#L16760). Read `al2_updates`, `al2_update_max_us`, `al2_ends`, `al2_registrations` and `al2_errors` as successful input updates, their peak time, accepted end markers, enabled proxy registrations and reported errors. Registration cannot confirm individual picture markers. For the proxy, `fg_gap_max_us` measures the largest gap between generation entries, `fg_prepare_max_us` the longest preparation excluding the reserve, `fg_hold_us` and `fg_hold_max_us` the total and maximum elapsed wait, and `fg_present_max_us` the longest Present. Elapsed waits can overshoot the requested time. Timings only cover calls that return. After sampling begins, or with `VINT_D3D12_DRED=1` in a separate diagnostic run, the [stall report](../../crates/vint-gpu/src/stall.rs) can identify outstanding Anti-Lag input and signal calls, FSR preparation, generation Present and device status queries.

Use a private folder per arm. Keep the normal generation-off house score separate. Record the same route with Smooth FSR 2× explicitly selected, a 60 FPS output cap and the same build, save copy, mods, camera, display mode and cache. Compare the [reserve](frame-generation.md#experimental-pacing-reserve) off and on in reversed order. Test Anti-Lag separately with the reserve fixed. Verify 30 original and 30 proxy-generated pictures per second, render-time tails, draws, drops, mode changes, display P95/P99, worst gap, DXGI excess refreshes, live monitor readings and latency. Include turns, streaming and braking. A static view cannot confirm driving behaviour. Stop on device loss.

The [display reader](../../tools/fg_display.py) accepts PresentMon v2 `pm.csv` for one process and chain, optional `blanks.csv` with `unix_us`, and optional `err.log` with DXGI counters. Supply `time.json` with Unix start/end seconds or a [completed walk](walking.md) with `walk.json`, `track.csv` and `done.txt`. Intervals must fit wholly inside the window, starting at CPUStartDateTime plus DisplayLatency. Set the UTC offset for the recording. Add `--proxy-real-hz 30` only with a matching bench `VINT_FG_TIMING=1` proxy CSV. The [arrival replay](../../tools/fg_report.py) uses a single `fg-<pid>.csv` and models entry delay without driver, workload feedback or scanout. Both commands below require the validated route. Omit `--require-walk` for a timed capture.

```text
python -B tools/fg_display.py --min-hz 48 --utc-offset-minutes 0 --require-walk <folder>
python -B tools/fg_report.py --replay-ms 4 --real-hz 30 --require-walk <folder>
```

### Offline evidence, 27 December 2026

Across 14 earlier recordings on five builds, 200 of 35,846 complete displayed intervals exceeded 20.83 ms. The [display's 48 Hz specification](https://gzhls.at/blob/ldb/d/8/3/8/f7f93c2584cc32a0e4f05745098b942b6290.pdf#page=15) provides a reference interval. The driver's repeat threshold was unknown. Of those 200 intervals, 199 touched a transition between hardware composed independent flip and independent flip, and 197 contained a blank wait wake-up more than 2 ms from both ends. Only 1,898 intervals touched a transition overall. The association cannot establish which event came first or the number of physical scans.

| Historic input | Real entry gaps | Gaps over 34.33 ms | Model with 4 ms | Worst gap, recorded → model |
| --- | ---: | ---: | ---: | ---: |
| Six completed indoor circuits with manual generation, roughly 38–39 real FPS | 3,218 | 10 | 2 | 39.85 → 39.79 ms |
| Earlier 30 FPS proxy recording, timed view | 1,800 | 10 | 2 | 58.00 → 54.01 ms |

In that proxy recording nine of ten late returns overlapped long displayed intervals. Entry to return took at most 1.04 ms for those nine. Eight late entries recovered to within 0.25 ms of the two-frame budget over the next gap. Matching wall times cannot map a return to its own flips. The model adds nearly 4 ms of average entry delay and does little for successive misses. No driving capture, GPU stability result or live improvement for 2026.12.27.4 follows from this replay. Keep the experiment off by default.

## CSV semantics

The [header and writer](../../crates/vint-gpu/src/perflog.rs#L158) and [meter](../../crates/vint-gpu/src/host.rs#L16846) define the columns. Rows are emitted on a present after at least one second, so a stall can lengthen a row. `unix_ms` is write time, `seconds` starts with the log. Use interval-level data for whole-run tails.

| Fields | Meaning and failure mode |
|---|---|
| `fps`, `frame_ms`, `present_p50_ms`, `present_p95_ms`, `present_p99_ms`, `present_max_ms` | Counted title presents and their interval distribution in this window. Generated display frames are a separate population. Averages of row percentiles do not recover a run percentile. |
| `preparing_ms`, `gpu_wait_ms` | [Submission counters](../../crates/vint-gpu/src/host.rs#L16891) per frame. Late preparation [subtracts timed settles](../../crates/vint-gpu/src/host.rs#L12840) and starts [after early blocking](../../crates/vint-gpu/src/host.rs#L12403). Wait includes [CPU relay waits](../../crates/vint-gpu/src/host.rs#L7112) and [synchronous elapsed time](../../crates/vint-gpu/src/host.rs#L12967). It cannot measure all GPU work or all GPU dependencies. |
| `copy_ms`, `copy_mb`, `copyback_ms`, `copyback_mb` | [Preparation counters](../../crates/vint-gpu/src/host.rs#L15680) and [landing accounting](../../crates/vint-gpu/src/host.rs#L11241). Bytes use decimal MB. Copies are part of preparation. Back work can overlap. Compare the separate `cpu profile3` buffer sends in [MiB](../../crates/vint-gpu/src/host.rs#L17310). |
| `card_busy_pct`, `card_idle_ms`, `card_idle_behind_vint_ms`, `card_idle_title_ms` | [Busy](../../crates/vint-gpu/src/host.rs#L1794) is derived from the time neither tracked queue had work outstanding. Without live tracking, zero idle produces **100% busy**. Behind means overlapping measured submitter work. Title is the residual, which can include pacing. No field measures shader occupancy. |
| `submit_stood_ms`, `card_both_queues_ms`, `graphics_waits_compute_ms`, `compute_waits_graphics_ms` | [Queue clock](../../crates/vint-gpu/src/host.rs#L1474) tracks submitter waits, potential concurrency and mutual waits. Inspect the actual copy queue independently. |
| `process_cpu_pct`, `thread1_pct`, `submit_pct` | [Process share](../../crates/vint-gpu/src/overlay/threads.rs#L3) uses all logical processors. Thread shares use one. Missing samples may default to zero. |
| `ram_private_mb`, `ram_commit_mb`, `pc_free_mb`, `vram_used_mb`, `vram_budget_mb`, `shared_used_mb` | MiB despite suffix. Track local headroom and nonlocal growth over time. Treat unavailable budget queries as missing. [Placement and residency](streaming.md) need supporting evidence. |
| `pipelines_making`, `shader_cache_hits`, `shader_cache_misses`, `draws`, `dropped`, `indirect` | Pipeline count is a snapshot. Difference cumulative cache counts between rows. Draw and drop rates are per frame. [Indirect](../../crates/vint-gpu/src/list.rs#L2951) counts dropped indirect executions. |

## Repeatable motion

[benchfly](../../crates/vint-hle/src/benchfly.rs#L1) describes a scripted route. [Launcher benchmark mode](../../launcher/Benchmark.cs) configures one lap at 45 m/s, 3 m above the route with a 35 s settle. Its [fixed preset](../../launcher/Benchmark.cs) selects Series X, 1440p, FSR 4 Native AA, no generated frames and adaptive caching. This differs from the Quality runs in the [private lab](lighting.md). Record route completion, speed, loading and respawns.

Stage a plain copy of the desired save under `bench/save` outside the checkout. The [save helper](../../launcher/Benchmark.cs) requires a title ID and nonempty seed, prepares a unique data root under `bench-data` and copies existing settings before applying the preset. These copies persist. [bench-watch.ps1](../../release/bench-watch.ps1#L6) checks PID, process name and start time before waiting on that child. It expects a single new performance log. Its lows are percentiles of **per-second FPS rows**. Use the raw frame series for acceptance. Run the [synthetic launcher checks](../../tools/test-launcher.ps1) without starting the game.

## Raw frame and texture timing

The local bench extension requires both `VINT_PERF_LOG=1` and `VINT_FRAME_CSV=1`. Use a fresh working directory outside the checkout for each run. [Sample](../../crates/vint-gpu/src/perflog.rs#L400) creates `frames-<pid>.csv` there with exclusive creation. Check for creation and write warnings. [Flush](../../crates/vint-gpu/src/perflog.rs#L388) runs with the one-second report. Allow time for another report after the scored segment.

- `unix_us` is the sample's wall time for alignment with input logs. Use `interval_us` from the [monotonic present meter](../../crates/vint-gpu/src/host.rs#L16855) for frame-time statistics. Exclude the first interval and any interval crossing a phase boundary.
- [Texture counters](../../crates/vint-gpu/src/perflog.rs#L371) accumulate complete [texture_send](../../crates/vint-gpu/src/host.rs#L9170) calls between samples. `calls` includes empty calls. The four nanosecond columns cover mip submission and operation collection, event collection, shared processing through submission and cleanup, then descriptor slots. Sum the four for CPU elapsed time inside the measured region. The third stage includes command recording and driver calls. It does not measure DMA duration.
- The counter lock and buffered writes add cost. Compare with an uninstrumented release control. The text report's broader `tex` stage also includes open-buffer work. Inspect it separately.

For dependency attribution, add frame tokens, submission IDs, queue and fence values, reason, producer and consumer to a separate trace. Neither CSV identifies the producer that blocked a frame.

## Indexed buffer pass totals

The bench [per-second accumulator](../../crates/vint-gpu/src/perflog.rs#L134) adds six columns to the right of the existing queue fields. Each completed pass is assigned once at its end. Sum the columns over complete intervals inside the case. Divide `pick_total_us` and `pick_slots` by `pick_passes` to obtain the elapsed microseconds and slots per pass. `pick_worker_passes` counts passes that handed off their CPU indexes and received them back. `pick_join_us` measures elapsed time for the final flush and return including any remaining publication. Divide by worker passes only. Zero worker passes makes that rate unavailable. `pick_unowned` is the total number of spans on the individual refresh path before any within-frame skip. Elapsed time includes scheduling and may overlap GPU work. Never add join time to the pass time. See the [worker experiment](idle.md).
