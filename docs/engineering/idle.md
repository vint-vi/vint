---
id: "idle"
title: "Sustained FPS and the cost of late command lists"
kind: "observation"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["frame time","throughput","idle","recording","critical path","flight","worker","scheduling","budget"]
symbols: ["idle_budget","producer_profile","peer_tail","with_state","card_sent","VINT_CPU_PROFILE","VINT_PRODUCER_PROFILE","QueryThreadCycleTime","VINT_PIPELINED_PICKS","pick_worker","pick_total_us","VINT_PICK_DELTAS","update_holds","VINT_RECORDER_SIBLINGS","graphics_reset","pre_reset","job_siblings","VINT_EARLY_PICKS","VINT_PICK_CHECK"]
---

# Sustained FPS and the cost of late command lists

The current priority is 5–10 additional sustained FPS at unchanged quality. From 28.7 FPS the frame interval must shrink by 5.17–9.00 ms. Eliminating all observed idle alone cannot reach the lower end. Look at what the graphics queue is doing and waiting for in the rest of the frame. The [queue clock](../../crates/vint-gpu/src/host.rs#L1473) tracks Vint's outstanding graphics and compute work. The copy queue, driver waits and other processes fall outside its definition. Use the [GPU timeline](gpupasses.md) to explain the remainder.

## How much time could we recover?

Three post-reset controls on `4e2335d7e81649d7…` used the [strict trained preset](lighting.md) and the same warm executable name, fresh save copies and 4,698.6 m route at 45 m/s. No pass or producer profiling, no missing-work buckets. All intervals count. `pre12hotclean`, `pre15hotclean` and `pre16hotclean` averaged 27.461 FPS (range 27.162–27.727) and 36.418 ms per frame. Their frame-weighted queue idle averaged 3.849 ms using the fractions of each telemetry bucket within the flight and its reported FPS. With only this idle removed, the three separate reciprocals average 30.705 FPS. This calculation holds all other delays constant. Neither this estimate nor the utilization percentage establishes the hardware limit.

The same 20 equal-distance sector means had pairwise correlations of 0.80–0.93. Grouping the five fastest and five slowest sectors by their three-run mean gives the following descriptive comparison. This ranking uses the observations themselves. Future flights must test any prediction on new data.

| Per-sector mean | Fastest five | Slowest five |
|---|---:|---:|
| Frame interval, ms | 30.68 | 42.58 |
| Empty-queue estimate, ms | 2.79 | 5.41 |
| Remaining interval, ms | 27.89 | 37.16 |
| CPU preparation, ms (overlapping) | 4.52 | 9.16 |
| Draws per present | 5,431 | 6,875 |
| Whole-device graphics MHz | 2,659 | 1,921 |

The `pre15hotclean` reference came after an excluded compilation-overlap flight. Its own flight had no concurrent compile job. Compare with the other two alone as a sensitivity check. Driver clocks changed around a [device reset](gpupasses.md). A longer hardware interval can hide producer lateness. Reject changes that only shift time between the two quantities.

## Check the clock alignment

For a graphics-only walk use `python -B tools/idle_budget.py <folder> --bound-unpaired --clock-sensitivity` after checking orphaned windows. The raw result remains available. A small calibration residual allows a constant difference between the clocks. The [bounds](../../tools/idle_budget.py#L198) require that a list starts after submission and its final timestamp precedes observed completion at the start of a matched idle period. The [reader](../../tools/producer_profile.py#L503) replays both endpoints by shifting list timestamps together. The sensitivity check rejects conflicting bounds, missing pairs and mixed host queues.

For the [539-present Mixed walk](indoor.md), 10,478 sends and 597 matched idle intervals constrained a possible offset to 13,838.5–13,916.5 µs. At those endpoints the unsent portion of the graphics gaps measured 2.300–2.395 ms per present. The independent clock saw 2.269 ms of idle. About 1.050 ms overlapped the last peer, 0.608 ms fell elsewhere before the sender's first stage and 0.518 ms overlapped subsequent preparation. Reducing measured callbacks by 20% could cover about 0.417 ms of that idle, assuming the next submission could advance accordingly. This is a sensitivity estimate. The absolute cause of the clock discrepancy remains unknown. List durations and gaps between consecutive GPU timestamps are unchanged.

## Join the two timelines

First check [the producer records](producers.md), [GPU marks](gpupasses.md) and [render audit](copy.md). On a bench release use `VINT_CARD_CLOCK=1`, `VINT_GPU_PROFILE=1`, `VINT_CARD_TIMES=1`, `VINT_RENDER_AUDIT=1` and `VINT_PRODUCER_PROFILE=1`. To time [list callbacks](../../crates/vint-gpu/src/list.rs#L165), also set `VINT_CPU_PROFILE=1`. Run `python -B tools/idle_budget.py <private-flight-folder>`. Where required, check the unpaired windows with the [producer reader](../../tools/producer_profile.py) before using `--bound-unpaired`. Require nonzero observations and verify the clock union. The [budget reader](../../tools/idle_budget.py) and [synthetic tests](../../tools/test_idle_budget.py) use the same gap boundaries.

The primary partition uses **only time inside the observed empty intervals**. First isolate time before the next send. Separate the prefix before the sender's first stage from later time before sending. Within the prefix require a complete, fresh execute group with at least two distinct peers besides the sender and the final closer. Charge only the time between the last two peer closes up to entry. Other prefixes include unmatched and ineligible groups. The queue may be waiting for additional prerequisites. A held release can serve earlier work. The other tables are views of these same intervals.

| ms per present | Earlier control | DRED verification | CPU diagnostic |
|---|---:|---:|---:|
| Observed idle | 6.162 | 4.240 | 4.109 |
| Between the last two peer closes | 2.947 | 1.788 | 1.860 |
| Other time in prefixes | 1.142 | 0.792 | 0.758 |
| After prefix and before send | 1.849 | 1.475 | 1.332 |
| Outside pre-send gaps | 0.223 | 0.185 | 0.159 |
| Of the peer interval, last member at index 4 or 5 | 2.460 | 1.525 | 1.311 |

The first two are `pre10hotreadytimed` and `pre13dredreadytimed` on `4e2335d7e81649d7…`. The last is `pre18cpureadytimed` on `3e1f678662e55cb1…`. Indices are zero-based in the [enclosing title call](../../crates/vint-gpu/src/producer.rs), with a variable number of members. Do not infer a shader or render phase from the index. The correspondence recurs with different workers and amount of GPU work.

## Inside the last recording window

The diagnostic had 2,809 presents, 2,809 successful evaluations at 1712×960 → 2560×1440, zero generated frames, zero observed missed submissions and 11.75 µs p99 calibration residual. The main-thread timer had one replacement in the lap, with no observed idle in the 0.00063 ms per frame before replacement. The profiled flight took 37.174 ms per frame. Of that, 25.780 ms was marked graphics work, 0.090 ms was probe time, and 11.304 ms fell between lists. The gaps include 5.288 ms associated with copies and 4.116 ms before sends. **Never add these gaps to the clock idle above.**

There were 1,260 matched pairs. Compare the last worker with the preceding peer of the same call. Across all their member lists the median elapsed interval from first reset to last close was 16.164 versus 3.660 ms. The union of open windows was 15.570 versus 3.297 ms. Thread-local callback estimates within the enclosing interval were 12.930 versus 0.744 ms. The measurements can include overlapping work on other lists and time descheduled inside a callback. Medians are calculated separately.

As a sensitivity check exclude a pair if **either final list** overlapped any recorded non-ready pipeline interval, even on another thread. Retain 1,155 pairs. For their final lists alone the median span was 15.012 versus 1.890 ms and the median share inside state callbacks was 84.5% versus 9.1%. The processor changed between endpoints in 90% versus 32% of cases. Longer spans allow more migration. The [Windows cycle counter](https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-querythreadcycletime) is a relative check, insufficient for calculating exact preemption time.

The non-ready screen leaves 1.375 ms per present with the final member open and the queues empty. Given whole-list callback time C, list length W and intersected time T, the possible callback overlap lies between max(0, C − W + T) and min(C, T). Summed across events the interval is 0.688–1.326 ms per present. A sensitivity model advancing just that worker's close by 10%, 20% or 50% of its callback time covers 0.456, 0.794 or 1.264 ms of these observed gaps. It holds all other milestones fixed. An earlier close need not advance the send, and changes to earlier batches can propagate. These scenarios cannot predict a release speedup.

The first diagnostic (`pre17cpureadytimed`) averaged 33.70 FPS. Streaming focus reached 128 m from the player and draw counts diverged during the second half. Exclude it from performance comparisons. A 731 ms mesh variant wait coincided with a 756 ms frame. The repeat had mean and maximum focus distances of 2.2 and 17.1 m, and an 804 ms mesh variant wait during an 816 ms frame. The variants differed. Keep all hitches in primary scores and measure [cold pipeline stalls](streaming.md) separately.

## Decision

Measure CPU work on the identified list positions, including the render phase, binding, table construction, root processing, state locks and call counts. Compare those same lists when no gap is present. The aggregate 71.1 ms across recording threads includes overlapping work. It cannot tell us how much table construction delayed submission. Favor a change that removes repeated invariant work inside a dominant callback while keeping dynamic input reads and ordering. A lower queue counter, better average cost per call, or a single fast lap is insufficient. Require the predicted delay to fall, full-flight throughput to rise beyond control variation and a repeatable improvement in comparable sectors. Keep the [full validation gates](plan.md) including image checks before promotion.

## Opt-in recording breakdown

Add `VINT_RECORD_DETAIL=1` to a producer flight with `VINT_CPU_PROFILE=1`. Confirm the startup message about the recording breakdown. The [bench-only recorder](../../crates/vint-gpu/src/producer/record.rs) snapshots thread-local counters at reset and close. It keeps up to 64 pending resets per thread and replaces stale generations. Cross-thread closes, short lists under 500 µs and windows without a state callback have no detail. The extra reads and trace rows can perturb timings.

Six rows immediately precede the close's D row on that thread. Check the same timestamp and list tag in every row. Times other than the reset timestamp use elapsed timestamp-counter ticks. Compare with the pair of D records and retain missing coverage.

| Row | Value | Detail |
|---|---|---|
| D0 | Reset timestamp in Unix microseconds | [Recorded phase](../../crates/vint-gpu/src/cardzones.rs#L523) of the final host part, 256 if unknown and 257 if mixed |
| D1 | State callback count | Elapsed time acquiring state locks |
| D2 | [Bind count](../../crates/vint-gpu/src/draw.rs#L4648) | Time in binds excluding table list calls |
| D3 | Bind header time | Root processing time |
| D4 | Stage [table list](../../crates/vint-gpu/src/draw.rs#L7369) calls | Time in these calls |
| D5 | Table build time | Table work time |

The header and root scopes overlap D2. The build and work scopes describe parts of D4. Count state callback time only once. A cut may split the title list into multiple host lists. Phase labels describe only the final part with markers. A named phase provides context for CPU recording and says nothing about the cost or quality of the GPU shading itself.

In the budget report, the [recording comparison](../../tools/record_budget.py) groups observed final-list delays by phase and index. Check the excluded time before interpreting concentrations. It removes pairs where the window crosses the flight start, either list is unmatched or touches a recorded pipeline event, counters are missing or membership is ambiguous. Time in the D rows covers the full final window and can include another list on that thread. The frame-wide and per-list counters use the same existing scopes.

For each qualifying delayed list with one named phase, select the nearest unused comparison by end time. It must also have finished last among the peers of a complete fresh call, with no observed empty-queue time between their last two closes. Require identical phase, index, group size and agreement within a factor of 1.1 on callback, bind and stage counts. The matched deltas compare elapsed time and cycle rates across paired lists. They are descriptive because exposure to idle depends on the completion time itself.

`cut_20_ms` uses the same hypothetical idle intersection for each component in turn, across qualifying exposed calls including unknown and mixed phases. A component's overlap for the full flight and its median elapsed cost for a matched list have different denominators. Do not sum these counterfactuals. The tests cover the count and phase restrictions and a pending pipeline before idle.

## The dominant root window

`pre19detailcpureadytimed` used the same setup with the breakdown enabled, build `8d87324bfb495f71…`. It had 2,830 presents and evaluations, unchanged dimensions, no frame generation, zero observed misses, 13.5 µs p99 calibration error and one replaced join in the lap with zero observed idle before replacement. Focus distance averaged 2.2 m, maximum 17.4 m. The 27.096 FPS diagnostic includes the instrumentation. Queue idle was 3.945 ms per present. The last peer accounts for 1.667 ms, including 0.156 ms excluded by the pipeline screen and 0.027 ms without detail.

Of 1.484 ms with detail, **1.267 ms fell on phase 65**, the G-buffer depth prepass. The 894 delayed final lists from that phase had a median of 665 binds and 10.886 ms inside the [root loop](../../crates/vint-gpu/src/draw.rs#L4978). In the 1,042 pairs across all named phases, the median paired difference was 3.524 ms in total duration, 2.433 ms in roots, 0.077 ms in table lists and 0.001 ms acquiring state locks. A 20% cut in the root window alone intersects 0.697 ms of current queue idle in the sensitivity model. The same estimate is 0.101 ms for tables and 0.005 ms for locks. These are alternative experiments.

Across the lap, 2,819 of 133,292 complete measured windows had over 2 ms of root time, including 2,366 in phase 65, 127 in phase 84 and 112 in phase 58. No two of those complete measured windows overlapped on the same thread. The [buffer view pass](../../crates/vint-gpu/src/draw.rs#L5405) runs on the first eligible bind each frame and can therefore fall on different phases. Check its cost and placement directly before changing any root setters or validity checks. Refreshing less often has previously produced stale streaming data. Preserve the pass frequency, every dynamic lookup, the covered memory, ordering and all required lifetime holds.

## Indexed buffer views

The [bench-only pass timer](../../crates/vint-gpu/src/producer/heap.rs) runs with the recording breakdown. In the producer file `K0` through `KA` belong to one elapsed interval. Their timestamp, thread and frame number must agree. They do not contain title addresses. The [reader](../../tools/producer_profile.py) rejects incomplete groups and impossible durations. Use the `recording.heap` object from [idle_budget.py](../../tools/idle_budget.py).

| Pair | First | Second |
|---|---|---|
| K0 | Whole pass, µs | Setup and logs, µs |
| K1 | Collection through unique slots, µs | Joining changes and [watch intersection](../../crates/vint-gpu/src/draw.rs#L2903) within collection, µs |
| K2 | Resolving slots, µs | [Publishing](../../crates/vint-gpu/src/draw.rs#L2837) and holding the batch, µs |
| K3 | Entry log length | Change log length |
| K4 | Written slots | Added for ended entries |
| K5 | Added for memory changes | Count after full invalidation |
| K6 | Unique slots visited | Nonempty records resolving identically |
| K7 | Copies held in a batch | Other spans visited |
| K8 | Sampled removal ticks | Sampled mirroring ticks |
| K9 | Sampled lookup ticks | Sampled comparison and insertion ticks |
| KA | Publication rebuilt | Slots empty before and after |

The residual after setup, collection, slots and publication includes refresh requests, skips and unlock. Log lengths are zero for unavailable logs. K4 and the first count of K5 precede deduplication. Sample one slot in sixteen by iteration order, rotating with the frame. Tick percentages are relative shares of those samples. They include scheduling and probe overhead and omit some loop work. Do not add them to the full timings.

The [pass comparison](../../tools/heap_budget.py) requires exactly one complete pass inside an eligible delayed final window on its own thread. `delayed_tail_ms` covers all the matching peer delays. `intersect_ms` restricts that to actual overlap with the pass. An earlier pass can still delay later commands. `cut_20_ms` advances the final close with each component reduced separately. The [interval tests](../../tools/test_heap_budget.py) include a pass that ended before the last idle interval. Report a sensitivity estimate separately from any measured gain.

### What the pass costs

`pre20detailcpureadytimed` used `e06fc1d017e0df12…`, same switches as the preceding diagnostic. It scored 26.740 FPS under profiling, 2,792 presents and successful evaluations, original dimensions, zero generated frames, zero observed misses, 13.25 µs p99 calibration residual and no unpaired main waits in the lap. The streaming focus averaged 2.1 m from the player, maximum 15.2 m. There were 2,790 complete passes in distinct frames. The analysis only retains whole passes inside the flight.

| CPU pass stage | ms per present |
|---|---:|
| Setup and logs | 0.023 |
| Collection, including 0.249 ms watch intersection | 0.295 |
| Resolving the affected slots | 8.665 |
| Publication and hold | 1.217 |
| Remaining refresh requests and unlock | 0.001 |
| Whole pass | 10.200 |

The 3.950 ms of observed queue idle included 1.552 ms in final peer delays. Of 1.372 ms with unambiguous detail and no pipeline overlap, 1.255 ms were on lists containing a pass. The pass itself overlapped 0.560 ms. The sensitivity estimate for shortening the pass by 20% was 0.650 ms. For the 915 matched delayed windows, the median pass took 10.807 ms, the median slot count was 1,597 and the sampled ticks split 30.3% removal, 50.3% mirroring, 5.7% lookup and 13.7% reinsertion including probe comparisons. The last peer is usually in phase 65. This evidence raises indexed buffer maintenance above ordinary binding and descriptor table work on this specific CPU path.

Across all complete passes, 1,526,495 of 5,094,851 visited slots retained identical nonempty records and 917,615 were empty before and after. The pass rebuilt its shared data 2,704 times. It held a median 6,218 copies as a batch, with zero individual refresh requests at the 99th percentile of span counts. The [hold path](../../crates/vint-gpu/src/host.rs#L15114) only needs object identity and lifetime. The [other path](../../crates/vint-gpu/src/shadow.rs#L2041) needs exact refreshed ranges. Preserve the distinction and require matched tests with each kind of copy.

### Counted lifetime holds, retired after validation

The experimental 8i binary had a switch `VINT_INDEXED_HOLDS=1` to replace two ordered endpoint maps with a live view count for immutable [held copies](../../crates/vint-gpu/src/shadow.rs#L2075). Every slot still retained the range, watch and table entry. The candidate kept maps for all other copies, preserving individual refresh ranges. Synthetic mixed-copy tests used duplicate endpoints, changing slots, different allocations with equal contents and an older batch still alive.

Both arms of that binary had simplified publication. They collected just the references the batch needs for lifetime and sorted pointer membership, without the diagnostic sum of bytes. They also changed the decrement of the diagnostic view count. The cross-build control below tests that shared change. The current [publication path](../../crates/vint-gpu/src/draw.rs#L2837) and [batch](../../crates/vint-gpu/src/host.rs#L4373) are back to the pre-experiment implementation. The switch and experimental code were removed from the checkout. The private 8i archive includes the code and tests.

### CPU time saved versus time to present

The instrumented flights `pre21detailcpureadytimed` and `pre21helddetailcpureadytimed` used `892210537c708fe0…`. Only the second used the membership counter. Both were 45 m/s isolated flights with the same warm history, Quality, adaptive cache, no generation, full producer and GPU marks and the same detail probes as pre20. The focus distance averaged 2.0 m for both and peaked at 17.0 and 15.3 m. There were 2,879 and 2,857 successful evaluations at 1712×960 to 2560×1440 and no observed misses. Evaluation and present counts use the same wall window with different event boundaries.

| Full flight | Ordered endpoints | Count for holds |
|---|---:|---:|
| Presents | 2,878 | 2,857 |
| FPS under profiling | 27.569 | 27.356 |
| Mean frame interval, ms | 36.272 | 36.555 |
| Whole pass on CPU, ms per present | 9.186 | 7.766 |
| Marked graphics work, ms per present | 25.396 | 25.554 |
| Copy-associated gaps, ms per present | 5.205 | 5.203 |
| Queue idle, ms per present | 3.719 | 3.778 |
| In the last peer interval | 1.416 | 1.250 |
| In other prefix time | 0.741 | 0.845 |
| Between first stage and send | 1.400 | 1.496 |
| Outside pre-send gaps | 0.162 | 0.187 |

Only the last four rows partition idle. The pass itself directly intersected 0.400 and 0.289 ms of idle on qualified delayed lists. Looking at the same gaps by the preceding list, time in the prefix following a sync fell from 1.669 to 1.435 ms, while that after other lists rose from 0.489 to 0.660 ms. The late worker finished sooner in many cases. That alone did not advance the entire pipeline.

A separate comparison paired 1,547 complete passes without replacement. Require at most 750 ms of separation along the route, slot counts within a ratio of 1.10, held counts within 1.05 and both identical and empty fractions within eight percentage points. The median separation was 9.04 m. Across these pairs the mean duration fell from 8.642 to 7.351 ms, with 1,071 faster and a median change of −1.117 ms. The slot loop accounted for the reduction. Publication averaged 0.545 and 0.547 ms. Neither lap exercised the individual refresh path. This is evidence for a CPU saving in the tested population. Matching does not control for scheduling or make a pass an independent flight. Require sustained FPS with the detailed probes off before adopting a change.

On senders waiting after lists other than sync, the two profiles had 0.436 and 0.586 ms of idle after a single logged fence reach inside the wait and the prefix. Before that reach the respective figures were 0.038 and 0.053 ms. The producer trace does not link the wait's handle to a registered fence value. These are coincidences. Neither waking a particular thread nor shortening the relay has been shown to recover this time.

### Timing-off validation

Four interleaved flights on that executable kept the strict trained settings and the queue clock. Turn off GPU timestamps, audit and producer probes. The table reports all flight presents. Empty time and draw counts use complete one-second intervals weighted by their estimated frame counts. No missing-work buckets or multi-second intervals were observed. Focus averaged 2.0–2.5 m away, with maxima at most 17.7 m. These flights did not test image equivalence.

| Flight | Holds | Presents | FPS | Mean ms | p95 ms | p99 ms | Idle ms | Draws |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| pre22hotclean | maps | 3,041 | 29.117 | 34.344 | 47.65 | 58.14 | 3.296 | 6,274 |
| pre22heldclean | counts | 2,966 | 28.406 | 35.204 | 49.36 | 57.81 | 3.387 | 6,639 |
| pre23heldclean | counts | 2,991 | 28.639 | 34.917 | 47.28 | 53.98 | 3.296 | 6,608 |
| pre23hotclean | maps | 2,946 | 28.217 | 35.440 | 49.86 | 59.74 | 3.631 | 6,168 |

The counts changed FPS by −0.711 and +0.422. They won 7 of 16 and 7 of 13 comparable sectors, with median changes of +0.205 and −0.227 ms. Sector matching removes 100 ms hitches, flagged work and draw ratios over 1.15. Draw counts varied on both pairs. The lower p99 values on counts need more observations. **Do not adopt the counted approach.** On the two control laps, even removing all measured empty time with nothing else changing gives only about 31.8 FPS. Larger improvements require changes that affect time outside those empty intervals as well.

### Shared publication control and rollback

The final 8i control above also begins the build comparison. Use two intervening 8h launches then a final 8i control. Both executables retained endpoint tracking. Both were bench releases with identical warm name, sidecars and training. The changes were isolated to the indexed buffer path in Rust, but recompilation and GPU clock differences remain confounders. Timing and exclusions are as above. Focus distance averaged 2.1–2.4 m and never exceeded 17.9 m. Zero flagged buckets.

| Flight | Build | Presents | FPS | p95 ms | p99 ms | Idle ms | Draws | Mean GPU MHz |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| pre23hotclean | 8i | 2,946 | 28.217 | 49.86 | 59.74 | 3.631 | 6,168 | 2,295 |
| pre24hotclean | 8h | 3,111 | 29.786 | 46.01 | 54.67 | 3.058 | 6,353 | 2,488 |
| pre25hotclean | 8h | 3,057 | 29.273 | 46.99 | 56.17 | 3.183 | 6,805 | 2,451 |
| pre26hotclean | 8i | 3,041 | 29.124 | 48.33 | 58.72 | 3.311 | 6,212 | 2,374 |

The 8i build lost 1.569 and 0.149 FPS, winning 2/15 and 6/12 comparable sectors. The strongest difference coincided with a 193 MHz clock difference. This is insufficient to attribute a slowdown to the source edit. It also gives no reason to carry the change forward. **Restore 8h's rendering code**, even on the common path, and retain the evidence. For a 5–10 FPS goal prioritize causes that can affect many workloads at once. The 8i control profile spent 13.386 ms in dispatches and 8.151 ms drawing. The 8.113 ms of lighting is a phase split of that same work. The largest single compute label covered 0.844 ms. No single program measured here offers enough time by itself.

## Pipelining the CPU index update

Three previous instrumented flights have enough detail to check processor locality. [Processor numbers](../../crates/vint-gpu/src/producer.rs#L154) are stored plus one, with zero reserved. On this host Windows reports two L3 groups, processors 0–15 and 16–31. Compare a worker's final member of a complete, fresh execute group with at least two peers, a recorded index pass inside its window, and no overlap with a measured pipeline event. Exclude the sender and final closer. In pre20, pre21 control and pre21 counted, median pass times on different physical cores in the same group were 8.88, 8.12 and 6.70 ms. Across groups the corresponding medians were 8.91, 8.21 and 7.03 ms. Endpoint observations miss intermediate migrations and workloads vary. These observations give little reason to pin workers by cache.

`VINT_PIPELINED_PICKS=1` on a bench build enables [one worker](../../crates/vint-gpu/src/draw/pick_worker.rs#L78) for incremental passes of 256–8,192 slots. Default off. The diagnostics feature, full rebuilds, detailed recording probes and passes outside those bounds use the serial implementation. The recording thread keeps the heap lock, resolves each descriptor and looks up each copy in the original order. The [worker](../../crates/vint-gpu/src/draw/pick_worker.rs#L33) alone updates entries, watches and span endpoints using those values in sequence. The [join](../../crates/vint-gpu/src/draw/pick_worker.rs#L136) restores the complete state before the recorder attaches the batch and requests individual refreshes. It changes no GPU fences or render settings. See the [pass counters](capture.md).

The [local replay](../../crates/vint-gpu/src/draw/pick_worker.rs#L283) uses a D3D12 buffer and synthetic views. Run `cargo test --locked --offline -p vint-gpu --lib --features bench -- pick_worker_device_replay --ignored --nocapture --test-threads=1` with a private cache. It compares the serial and worker indexes across 81,000 slots and 6,200 identities including individual refreshes, released slots and retained old batches. It cannot establish visual equivalence of a play session.

### Incremental view indexes

Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`. `VINT_PICK_DELTAS=1` is independent of the worker switch and off by default. The recorder still resolves every selected slot against the current mirror in order. Both the serial and worker paths [compare each resolved record](../../crates/vint-gpu/src/draw.rs#L2410) by watched range, entry, shadow identity and copied span. An exact match leaves the indexes in place. A changed record takes the usual update path. Count each live view once, even when several share a copy.

The first changed extent of each copy is kept until [publication](../../crates/vint-gpu/src/draw.rs#L2654). Unchanged identities and outer extents allow the entire publication to be reused. The old publication keeps its objects alive throughout this comparison. Inner range counts and reverse indexes still reflect all updates. The device replay moves the last view between slots without changing the extent, retires it, then checks both batch replacement and old-batch lifetime. Compare `index_ms` and `join_ms_per_worker_pass` alongside frame times and work in the [indoor measurements](indoor.md).

For a heap containing only layer-owned copies, a list retains each copy by identity. With deltas enabled, [publication](../../crates/vint-gpu/src/draw.rs#L2657) can reuse that ownership even when a view's bounds change. The pass still updates the span endpoints. A change in membership updates the sorted hazard keys and copies only the affected [groups of references](../../crates/vint-gpu/src/host/holds.rs). Older lists keep their own references until reset. More than 64 membership edits or any individually refreshed copy on either side takes the full publication path. The threshold limits work on a large edit. It has no effect on which buffers are retained.

Run `pick_worker_device_replay` with an isolated adapter and cache as above. It checks sparse replacements, the transition to and from individually refreshed copies, dense retirement and a full comparison against serial publication. The CPU test `sparse_holds_preserve_old_lists_and_exact_sorted_keys` verifies key order, reference sharing and release after the old list goes away.

## Archived index worker results

| Timing off | Control FPS | Worker FPS | Index pass ms, control to worker | Idle ms, control to worker | p99 ms, control to worker |
|---|---:|---:|---:|---:|---:|
| Indoor walk | 35.36 | 35.71 | 2.13 to 1.41 | 3.01 to 3.08 | 34.87 to 36.01 |
| Historical flight | 28.89 | 29.31 | 9.42 to 6.65 | 3.57 to 3.52 | 56.11 to 61.38 |

The worker ran first indoors and second outdoors. Indoors it handled 470 passes for 485 presents and returned in 0.36 ms on average. The serial control had 467 passes and 482 presents. Seven of eight indoor sections were faster but all eight recorded fewer draws. The worker averaged 8,520 draws and 2,972 MHz versus 8,676 draws and 2,920 MHz. Neither pair establishes repeatable benefit. Keep this trial disabled. No per-pixel comparison was captured in this campaign. The [new indoor protocol](walking.md) measures a fresh baseline and profiles it separately.

## Looking at buffer views before the recorder needs them

Reviewed at base `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local changes. `VINT_EARLY_PICKS=1` starts a [helper](../../crates/vint-gpu/src/draw/early_picks.rs) at each present. It takes the slots named so far from the same logs, under the same lock, and repeats about every millisecond until the recorder's pass. It stops at the next slot when a recorder wants the lock and leaves the rest for it. The [recorder's pass](../../crates/vint-gpu/src/draw.rs) still runs at its original place, looks at everything named since, and alone holds and refreshes copies. Off by default and absent from diagnostics builds.

`VINT_PICK_CHECK=1` on a bench build compares every kept slot with a fresh look after each 256th pass and logs an error for a difference nothing named. It is slow and unsuitable for timing. One city flight and its loading gave 23 comparisons of 33,898 to 105,157 slots with no unexplained difference. No images were compared.

Release bench SHA-256 `ba34d287f4b933ecc313da2c5c8523ae5cb99016cd600c3bf7c125ac7aa2aa6e`, RX 9070 XT, 1440p Quality, PS5 Pro profile, 60 FPS cap, no generated frames. The flights are the 4,698.6 m route at 45 m/s. Order off, on, on, off, then walks, then off, on.

| Run | Early | FPS | p95 ms | Idle ms | Draws | Recorder's pass ms |
|---|---|---:|---:|---:|---:|---:|
| Flight 1 | off | 34.58 | 39.38 | 2.60 | 6,613 | 5.01 |
| Flight 2 | on | 35.59 | 37.61 | 2.32 | 6,720 | 0.51 |
| Flight 3 | off | 34.21 | 40.89 | 2.74 | 6,380 | 5.23 |
| Flight 4 | off | 36.16 | 37.82 | 2.40 | 6,269 | 4.63 |
| Flight 5 | on | 35.44 | 38.46 | 2.48 | 6,310 | 0.57 |
| Walk 1 | off | 42.72 | 26.33 | 1.91 | 8,199 | 1.14 |
| Walk 2 | on | 43.68 | 25.53 | 1.42 | 8,302 | 0.21 |
| Walk 3 | off | 42.85 | 25.72 | 1.75 | 8,298 | 1.08 |

A sixth flight with the helper on scored 42.44 FPS with 5,418 draws and about 0.9 GB less video memory. Its load took 65 s and its first sectors drew 4,222 against about 7,650. It is excluded as a different workload. The second walk with the helper on failed at the sofa. Removing 90% of the pass from the recorder left idle nearly unchanged, so an earlier close of that list did not advance the frame by the same amount. The flight difference lies within control variation. Keep the switch off. Retest it if graphics work falls enough for recording to limit the frame. Reject flights whose first quarter differs in draws by more than 10%.

## Distinguishing recording workers from their helpers

The [indoor walk](indoor.md) uses eight recorders. In an earlier detailed profile, 93 of 134 late phase 67 and 76 lists began on logical processor 16 or 18, against 141 of 850 peers. The late workers accumulated fewer thread cycles per elapsed microsecond and often finished on a different processor. Neither observation establishes preemption. The hypothesis is that other title threads sharing the same affinity mask contend for the same logical processors.

With `VINT_RECORDER_SIBLINGS=1`, the [split policy](../../crates/vint-hle/src/modules/placement/domains.rs#L199) starts the recording pool on the sibling threads of the second L3 domain. A [graphics list reset](../../crates/vint-gpu/src/list.rs#L1263) identifies a recorder. The [placement callback](../../crates/vint-hle/src/modules/placement/domains.rs#L144) checks for the exact helper mask and moves that thread into the shared primary mask. Another title placement requires a fresh check. This leaves the job pool and priorities intact and requires the supported topology with the split and primary policies enabled. Leave this option off by default. Check the helper mask and number of promoted threads in the log alongside the final peer delay and total pre-send gap.

## Work before a late reset

In detailed recordings the [producer parser](../../tools/producer_profile.py#L176) pairs a worker's immediately preceding close with its next reset. A valid interval needs positive, increasing thread-cycle stamps, a complete recording and both endpoints inside the walk. Any intervening close or reset breaks the pair, even if the list never reaches a submission. The [recording report](../../tools/record_budget.py#L29) groups the latest eligible members by phase. Exclude repeated groups, missing detail, pairs without two peers and overlaps with pending pipeline work. Use `recording.pre_reset` at each clock bound. A delayed member is the final worker where its excess overlaps observed idle. Others have no matching requirement for workload.

On the earlier detailed trial, 172 delayed phase 78 intervals had a median of 9.607 ms before reset at 3,382 thread cycles per elapsed microsecond. The other 381 had 8.941 ms at 3,387. The interval can include unrelated work or spinning. It does not measure recoverable idle. Submitting from Close would be unsafe because command list order and membership arrive at Execute.

The [job-domain option](../../crates/vint-hle/src/modules/placement/domains.rs#L37) sets `VINT_RECORDER_SIBLINGS=2` to try reducing simultaneous multithreading contention on the recording cores. It assigns helpers the secondary processors in the job domain and leaves the full job mask available to ordinary jobs. Only the exact helper mask can be promoted to the recording domain. The [comparison](indoor.md) checks job delays as well as time waiting for phase 78.
