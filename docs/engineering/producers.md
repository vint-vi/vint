---
id: "producers"
title: "VINT command recording and queue readiness"
kind: "runbook"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["producer","scheduling","command lists","gpu","wait","queue","timeline","bench","flight"]
symbols: ["VINT_PRODUCER_PROFILE","QueryThreadCycleTime","producer_profile","queue::execute","list::close","release_held","framewaits::reached","VINT_SUBRENDER_WORKERS","peer_tail","VINT_CPU_PROFILE"]
---

# VINT command recording and queue readiness

The [initial sender analysis](lighting.md) found about 1.7 ms per frame between a repeated sync mark and the next timed CPU stage. Test whether the next batch was still being recorded, whether its sender was waiting, and how this compares with other pre-send gaps. A GPU marker can tell us where a gap begins. The next CPU call and its inputs are needed to understand why.

## Capture

Use a VINT release build with `bench` and the [profiled flight settings](gpupasses.md). Set `VINT_PRODUCER_PROFILE=1` along with `VINT_GPU_PROFILE=1` and `VINT_CARD_TIMES=1` only in a fresh diagnostic process. The [writer](../../crates/vint-gpu/src/producer.rs) creates `producer-<pid>.tsv` next to the GPU records. It sends fixed-size rows over a bounded channel. Drain the normal post-roll and reject drops, writer failures and incomplete laps. Use a separate process for timing-off comparisons. The hot path adds timing and tracing work and the capture is unsuitable for scoring a release improvement.

From the checkout, check the ordinary GPU trace first and then run `python tools/producer_profile.py <capture-directory>`. The [reader](../../tools/producer_profile.py) uses the GPU file's calibrated clock and matches the process ID. Run `python -m unittest discover -s tools -p test_producer_profile.py` for the [synthetic trace checks](../../tools/test_producer_profile.py).

## Row dictionary

After the `vint-producer-v1` header, each row contains an end or point time in Unix microseconds, Windows thread ID, kind, key, value and detail. Resource and handle tags use a per-process random hash key. Match them only within the same capture. Pointer reuse remains possible. Discard stale closures on reset. Wall times on different threads may be enqueued out of order.

| Kind | Key | Value | Detail |
|---|---|---|---|
| R, C | Title list tag after [reset](../../crates/vint-gpu/src/list.rs#L1293) or [close](../../crates/vint-gpu/src/list.rs#L1248) | Current thread cycles, zero if unavailable | Logical processor within the group plus one, zero in earlier captures |
| D | Same list tag and timestamp as the following R or C on this thread | Time stamp counter | Cumulative ticks spent in [list state callbacks](../../crates/vint-gpu/src/list.rs#L165) including lock acquisition |
| Q, X | Serial for entry to or return from [execute](../../crates/vint-gpu/src/queue.rs#L692) | List count on Q | Current thread cycles, zero on failure |
| M | Serial | Title list tag | Index within the call |
| B | Current execute serial or zero | GPU send ID | Host queue |
| L | Current serial or zero on [release of held work](../../crates/vint-gpu/src/queue.rs#L425) | Order length | Twice releaser ID plus forced bit |
| S, F | Title fence tag on [signal](../../crates/vint-gpu/src/framewaits.rs#L182) or [value reached](../../crates/vint-gpu/src/framewaits.rs#L197) | Fence value | Current serial or zero |
| W | [Single-object wait](../../crates/vint-hle/src/modules/waits.rs#L194) handle tag | Requested timeout in ms | Duration in µs |
| P | 0 | [Sleep](../../crates/vint-gpu/src/framewaits.rs#L284) request in ms | Duration in µs |
| H | Cumulative drops | 0 | 0 |
| J | Per-process hash of the [main-thread join site](../../crates/vint-hle/src/joinwake.rs#L228) | [Worker pools and world flag](../../crates/vint-gpu/src/producer.rs#L187) | Unfinished work and node count |
| j | Join site | [Cycles](../../crates/vint-gpu/src/producer.rs#L214) during the join, zero if unavailable | 0 |
| I | [Queue ending the idle period](../../crates/vint-gpu/src/host.rs#L9856) | Submission work in µs | [Elapsed idle time](../../crates/vint-gpu/src/producer.rs#L229) in µs |

Single-object waits are visible only with the existing nonzero spin option that installs the imports. W excludes polls with zero timeout. W and P include only calls lasting at least 20 µs on a thread that has recorded or submitted work. W also covers the main thread inside a tracked join. Other system calls, worker code, thread preemption and time outside these APIs are unobserved. The wait window includes existing spin and wake-up delay. Cycles per wall microsecond provide a relative activity check over the enclosing CPU intervals. Avoid interpreting them as a clock speed or exact running duration.

Use `VINT_JOIN_WAKE=1` and `VINT_CARD_CLOCK=1` for the join and idle extensions. The [reader](../../tools/task_profile.py) decodes the two 32-bit pool fields using 7 bits for workers, 7 for busy flags and 16 for queued jobs. The high bit of the whole value identifies the world join. The snapshot precedes any wake request for that pool. Job count alone does not show which jobs belong to this join. The two halves of detail are unfinished work and node count. The [synthetic tests](../../tools/test_task_profile.py) cover clipping, overlap, pool fields and malformed sequences.

For each observed idle interval, the card clock reports an aggregate time with a working submitter. The order of the work within the interval is unknown. Bound idle outside submission during a join by assuming that work first falls entirely inside the join, then entirely outside, subject to the observed lengths. Check the sum of intervals against their union and report any clock excess. Correlation with a join cannot establish that waking a worker earlier will advance a submission.

The default reader rejects an unmatched join. The main thread has one timer. A new entry can replace an open timer before the observed completion path ran. Use `--bound-unpaired` only to assess sensitivity to these missing end events. It excludes the replaced entries from measured joins and reports counts, time from each entry to replacement and the idle time in those windows. The window is an upper bound only if joins are sequential on that thread. Inspect the individual events for nesting. The option still rejects invalid ordering, missing starts, mismatched sites, a different main thread, an open last interval within the lap and dropped records. Keep affected traces separate from timing-off comparisons.

## Reading the result

The reader separates the [pre-send](../../tools/sync_profile.py) interval from time after the first send sample and removes gaps within one send. It clips the remaining interval at the first recorded stage on the sending thread. For each such prefix, match the next host send with B and use the enclosing Q's membership to find the last recorded close. A valid close of every list is necessary for matching. Held releases can run a different set of lists within the call, so match the enclosing call only. A close does not establish the readiness of non-list inputs.

The readiness and sender-wait tables are **overlapping views** of those same prefixes. A fence reaching a value during a prefix is incidental until its exact dependency is established. Count unmatched and out-of-call groups separately. On repeated calls, an old recorded list may be ready before this interval even begins. No queue ordering is changed by this instrument.

## Matched flight with recording events

The first VINT producer capture (`pre1readytimed`) covers 2,815 presents in the same isolated flight. The clock residual at p99 was 13 µs. Recording events add overhead. The profiled control without producer events ran at 28.24 FPS and the producer diagnostic ran at 26.95 FPS. Use the latter to localize delays. Do not treat either as a timing-off run.

| Window after a repeated synchronization list | ms per present |
|---|---:|
| Full interval before next send sample | 2.348 |
| Prefix before the first sender stage | 1.841 |
| Inside the sender's single-object wait | 1.834 |
| Before the last list was reset | 1.816 |
| From that reset to list close | 0.009 |
| From close to queue entry | 0.014 |
| Inside the last closer's single-object waits | 1.438 |
| Closer waiting with zero other open list windows | 0.0003 |

Each wait row overlaps the readiness rows. All 1,162 prefixes had complete list identities, a held release in the enclosing call and no repeated member. The gap median was 3.37 ms per occurrence, p95 12.47 ms. The final close was on a different thread and led queue entry by a median 30 µs, p95 55 µs. A single handle accounted for 1.371 ms per frame of the closer's waits. Only 0.019 ms of prefixes contained a recorded title fence reaching a value. These facts make the short close-to-entry handoff a poor primary target.

During 0.503 ms of the closer's waits, seven other threads had lists open. Six had lists open for another 0.237 ms. The [concurrency calculation](../../tools/producer_profile.py) merges overlapping reset-to-close windows per thread before counting overlaps. Open lists may include blocked threads and work for other calls. Test the number of recording workers with the same async-compute setting. Attribute worker costs before altering submission order.

The first send after the prefix was almost always a video-plane object upload (1.835 ms of prefixes). The CPU texture stage occurs later. In the other pre-send gaps, 0.511 of 0.515 ms per present of prefixes overlapped single-object waits and 0.510 ms belonged to prefixes with a title fence completion. These are separate populations. See the [copy queue and rendering audit](copy.md) for the post-send intervals.

## Does waking more workers help?

On build `4e2335d7e81649d7…` the isolated 4.7 km flight with eight recording workers used the trained hot keys, strict waits, adaptive cache and FSR 4 Quality at 2560×1440. Both flights had one evaluation per present and zero flagged submissions. CPU and GPU traces were on. These are diagnostic samples, with the usual variation in workload.

| Measurement | Wake for queue depth | Wake all |
|---|---:|---:|
| Presents | 2,873 | 2,777 |
| FPS with profiling | 27.505 | 26.590 |
| Clock idle ms per present | 6.162 | 7.219 |
| Main thread in joins ms | 22.296 | 23.055 |
| Idle during joins ms | 2.941 | 3.373 |
| Idle during joins entered with work and sleeping workers ms | 0.729 | 0.888 |
| Idle during joins outside submission work, lower to upper ms | 1.590 to 2.116 | 1.842 to 2.450 |
| Idle with no matched open lists ms | 0.437 | 0.547 |

The [timer](../../crates/vint-hle/src/joinwake.rs#L228) had 2 and 3 unpaired entries in the two laps, respectively. Their windows to the next join totalled 0.0012 and 0.0014 ms per present, neither overlapping any observed idle. The measured wall times exclude them. Neither a populated pool nor a join implies an opportunity to reclaim that full time. Keep the queue-depth policy in this benchmark.

The [reader](../../tools/task_profile.py) also partitions idle into times with no matched list, all recording threads inside observed waits, or one, two to four, or at least five other possible recording threads. It merges per-thread windows and clips the union of visible waits and sleeps. In the control, 3.190 ms of idle had at least five possible recording threads. Of that, 1.912 ms was outside a main-thread join. Waking extra workers cannot be assumed to solve the gaps. Measure the recording work and its scheduling. An open list may be unrelated to the next batch or on a descheduled thread.

Use complete one-second intervals and weight their per-frame counters by the number of frames in the interval, estimated from elapsed time and reported FPS if needed. The unweighted means of 6.615 and 7.560 ms give slow intervals more influence per frame. The estimates weighted by frame count are 6.158 and 7.213 ms, within 0.006 ms of the respective event unions. Retain precise frame timestamps for all throughput and percentile comparisons.

## Which list is late?

The [analysis](../../tools/producer_profile.py) retains the latest close per thread for the submitted list identities in each Q call. The last closer can be a coordinator. For the peers, exclude this closer and the sender. Use only complete matched calls. Report repeated lists and calls without peers separately. Split the idle prefix up to queue entry at the last two distinct peer closes, the final close and queue entry. Clamp each boundary to that prefix. Do not infer which thread caused a gap just because it was the last to close a list.

For `pre10hotreadytimed`, 2.669 ms per frame after repeated sync and 0.333 ms in other gaps fell between the final two peer closes. Another 0.0015 ms involved just one peer. The last peer's final reset-to-close window covered 2.657 and 0.294 ms in the two categories, with no observed long single-object waits or sleeps inside that overlap. Eight different threads finished last. This is narrower than counting all lists open during GPU idle. Some of those open lists belong to future submissions.

Use `last_peer_cycles_per_us` for the whole matched same-thread reset-to-close span. An endpoint processor change is evidence of migration on a single-group host. Equal endpoints do not exclude migration. Thread cycles vary with frequency. Treat them as relative activity, never as elapsed microseconds. Earlier captures have no list cycle data.

Two timing-off comparisons on `4e2335d7e81649d7…` used seven or eight recording workers with async compute disabled and the strict trained preset. The seven-worker arm lost 0.418 FPS in the first pair. In the reverse pair it lost 0.652 FPS, but a [device reset](gpupasses.md) intervened before the control. Average clocks differed by 498 MHz in that pair. The seven-worker arm won 2 of 10 eligible sectors in each comparison. Keep eight in the benchmark. Treat cross-reset comparisons as descriptive.

With `VINT_CPU_PROFILE=1` as well as the producer trace, the [writer](../../crates/vint-gpu/src/producer.rs) pairs D with the next R or C on that thread. The reader validates timestamp and list identity. For the last peer, `last_peer_state_share` is a distribution of callback ticks divided by elapsed ticks during the **entire** final same-thread reset-to-close interval. This includes work on other lists on that thread and preemption during a callback. It excludes the reset itself. Missing pairs have no ratio. Check `invalid_detail_delta`, which counts invalid TSC deltas, including any double counting of nested work beyond the measured span. Neither these ratios nor cycles per microsecond are weighted by the length of the idle overlap. Treat all such flights as instrumented.

## Does higher recorder priority help?

Two complete timing-off comparisons used `4e2335d7e81649d7…` after the [device reset](gpupasses.md). The only setting changed was `VINT_RECORD_PRIORITY=1`, which raised the priority of the frame and recording threads. The switch was removed on 28 December 2026 because of this result. All four flights kept strict waits, eight recording workers, the same trained profile, adaptive caching, 1440p FSR 4 Quality and generation off. No one-second bucket indicated dropped or indirect work.

| Order of measurement | Default FPS | Elevated FPS | Default idle ms | Elevated idle ms | Sectors faster with elevation |
|---|---:|---:|---:|---:|---:|
| Default then elevated | 27.727 | 26.449 | 3.608 | 4.308 | 2 of 13 |
| Elevated then default | 27.494 | 26.402 | 3.618 | 3.984 | 5 of 14 |

Idle uses the frame-weighted estimate over complete buckets. The primary FPS covers every interval. The secondary sector check excludes 100 ms hitches, flagged buckets and draw differences over 15%. In eligible sectors the median frame time change was +1.277 and +1.087 ms respectively. GPU clocks averaged 76 and 46 MHz lower with elevation. The second elevated lap also had about 10% more draws per frame. These comparisons give no case for enabling elevation. They do not isolate a scheduling penalty. A separate priority lap overlapped compilation and is excluded.

The lower absolute idle after the reset cannot establish a gain over earlier flights. A slower GPU can spend more of the same frame working and less of it waiting. Require higher sustained throughput and check activity, clocks, workload and visible output before accepting an idle reduction.

### Follow the worker through to its submission

For an eligible final peer, add `VINT_RECORD_DETAIL=1` alongside `VINT_CPU_PROFILE=1` and `VINT_PRODUCER_PROFILE=1`. The [detail reader](../../tools/record_budget.py) accounts for state locks, root binding, table lists and other callback time from D0 through D5. The [buffer pass reader](../../tools/heap_budget.py) joins complete K0 through KA groups to a worker by thread and enclosing interval. The pass can precede an idle gap and still delay a close. Conversely, an earlier close may not advance the next send. Use the [measured idle partition and pass comparison](idle.md) and check the following non-sync submissions before attributing a sustained gain.
