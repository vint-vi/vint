---
id: "queues"
title: "Locate a wait on the frame timeline"
kind: "source"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["fences","queue","relay","flight","sdma","async-compute","sweep","synchronisation"]
symbols: ["Host::submit","relay_wait","blocked_by","Host::settle","copies_behind_queues","behind_copies","late_line","lander","queue_overlap","VINT_ASYNC_COMPUTE"]
---

# Locate a wait on the frame timeline

A **flight** is work sent ahead for later completion. A **settle** waits for outstanding work to land. A CPU condition wait, a queue waiting on a GPU fence and the title waiting for its next frame require different evidence. Start from the late frame's next blocked consumer and walk back to the last producer.

## CPU submission and completion

[Host::submit](../../crates/vint-gpu/src/host.rs#L11642) holds `submitted` across shared planning and preparation. Trace `Lock → Plan → Blocked → Sweep → Begin → AskOnce → Steps → Preludes → Flush → Snapshots → PiecesSend → TextureSend → SmallSend → CardBefore → Execute` using [submitzones](../../crates/vint-gpu/src/submitzones.rs#L71). The `blocked/sweep` text field combines Plan, Blocked, Sweep and Begin. Separate them in a trace.

[late_blocked](../../crates/vint-gpu/src/host.rs#L6424) checks pending written ranges against deferred work. [blocked_by](../../crates/vint-gpu/src/host.rs#L6511) gives a general step priority over a read. `WHY_READ` can wait only for conflicting writes to clear. [Host::settle](../../crates/vint-gpu/src/host.rs#L11605) drains the line. Both use [relay_wait](../../crates/vint-gpu/src/host.rs#L6797), which accumulates time by reason. Start with [late_line](../../crates/vint-gpu/src/host.rs#L6980) at debug level and find `by what settled`.

| Reason | Check before changing the path |
|---|---|
| `WHY_READ` / `WHY_STALE` | Identify the reader, outstanding writer, alias, precise range and whether the CPU changed it. Compare the [recheck](../../crates/vint-gpu/src/host.rs#L11836) with a successful on-card plan. |
| `WHY_RUN` / `WHY_SYNC` | Find the deferred CPU operation, synchronous submit, present or sweep. Determine why a full drain was necessary. |
| `WHY_MOST` | Inspect [list pressure](../../crates/vint-gpu/src/host.rs#L11490) against [256 lists](../../crates/vint-gpu/src/host.rs#L4809) and the separate [results capacity check](../../crates/vint-gpu/src/host.rs#L11975). Do not infer the cause from the shared label. |
| `WHY_VALUE` / `WHY_FENCE` | Follow the title's value or fence signal to its producer. Distinguish a pending GPU write from a late CPU wake. |

[relay_worker](../../crates/vint-gpu/src/host.rs#L6851) and [relay_land](../../crates/vint-gpu/src/host.rs#L10604) handle completion. [lander](../../crates/vint-gpu/src/host.rs#L6718) recycles lists on another thread. A large `land` value measures recycling work. Look for a dependent thread waiting for lists, slots or locks before charging that time to a frame.

A periodic hitch has a specific test. If work stays in flight, [the sweep branch](../../crates/vint-gpu/src/host.rs#L11684) can force `WHY_SYNC`. [sweep_settle_ms](../../crates/vint-gpu/src/host.rs#L5663) and [ram_idle_ms](../../crates/vint-gpu/src/host.rs#L668) select 60 s at ≥4 GiB available physical RAM or unknown, 15 s at 2–4 GiB excluding 4, and 5 s below 2 GiB. Natural idle sweeps reset the timer. Match actual sweep timestamps and [diagnostic counters](../../crates/vint-gpu/src/host.rs#L7052) to spikes. Regular spacing alone is weak evidence.

## GPU queue dependencies

The current default [copy_send_raw](../../crates/vint-gpu/src/host.rs#L8206) sends nonempty batches whose first class is not Heap through [copies_behind_queues](../../crates/vint-gpu/src/host.rs#L11201) on the separate copy path. Normally the copy queue waits on freshly signalled graphics and compute fences. [behind_copies](../../crates/vint-gpu/src/host.rs#L8556) then orders consuming host queues behind outstanding copy work. This can form a graphics → copy → graphics chain even if CPU `gpu_wait_ms` is tiny. [copy_line](../../crates/vint-gpu/src/host.rs#L549) counts sends by class and incomplete waits, not stall durations.

This path changed since the [historical run](observations.md). `git log -S'fn copies_behind_queues' -- crates/vint-gpu/src/host.rs` points to `251ce4f`. `7f9a303` adds [copy_send_on_graphics](../../crates/vint-gpu/src/host.rs#L8085). Compare default with `VINT_COPY_ON_GRAPHICS=1` to test routing. The latter still orders against compute and changes batching and overlap. Preserve ordering for overlapping destinations, tile mapping and resource lifetime. The [source rationale](../../crates/vint-gpu/src/host.rs#L11190) cites a concurrent-write error, so bypassing fences would invalidate the test.

## Two controls that are easy to conflate

- [Launcher RDNA4 logic](../../release/vint.ps1#L581) sets `VINT_ASYNC_COMPUTE=0`. Despite the comment, [compute_type and for_kind](../../crates/vint-gpu/src/queues.rs#L84) retain a second direct queue unless `VINT_ONE_QUEUE=1` routes compute submissions to graphics. The copy queue is separate.
- [Recording workers](../../apps/vint/src/subrender.rs#L746) default to the title's five on ≤12 available logical processors and can expand up to eight otherwise. A successful expansion reports [async compute off](../../apps/vint/src/subrender.rs#L837). Host queue type alone says nothing about actual title compute traffic. Keep workers fixed when comparing queue types. Skip a comparison if neither run submits compute lists.

## Did native asynchronous compute hide rendering time?

The first counted flight used release bench `4884f3c1b96b6b62…`, the [trained settings](lighting.md), five original recording workers and `VINT_ASYNC_COMPUTE=1`. GPU, copy, producer and render traces were on. The host reported a hardware compute queue. The 4,698.6 m flight had 2,609 presents in 104.418 s, 24.98 FPS, 54.19 ms p95, 62.60 ms p99 and 127.78 ms maximum. The audit observed 2,608 evaluations at 1712×960 to 2560×1440 with FSR 4.1.2 Quality, generation disabled and no missed commands. The audit and present windows use different markers. Keep this diagnostic separate from timing-off pairs.

Run `python -B tools/queue_overlap.py <private-flight-folder>`. The [reader](../../tools/queue_overlap.py#L63) validates send order and calibration and [partitions](../../tools/queue_overlap.py#L17) wall time by which list timestamps cover it. Overlapping intervals on the same queue count once. Missing copy queries leave the copy totals unknown. On this flight p99 calibration residuals for graphics, compute and copy were 10.00, 6.25 and 9.75 µs respectively.

| Observed list spans | Lists | Covered ms per present |
|---|---:|---:|
| Graphics | 621,373 | 18.501 |
| Compute | 67,802 | 4.044 |
| Both graphics and compute | | 0.937 |
| Either graphics or compute | | 21.608 |
| Copy | 45,043 | 2.408 |
| Copy only | | 2.373 |
| No timestamp span | | 16.042 |

Only about 23% of marked compute time overlapped graphics. Commands can stall within a list. Unmarked time can include fence waits, work without timestamp queries and submission delays. The separate graphics and compute empty-queue counter averaged 8.30 ms per present in complete telemetry buckets. The [producer partition](idle.md) for graphics alone cannot classify all async work. This configuration changes the recording width and the queue type together. There is no evidence here to replace the eight-worker preset or to remove a wait.
