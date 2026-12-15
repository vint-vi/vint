---
id: "flight"
title: "High-speed streaming and sustained frame time on the RX 9070 XT"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["profiling","high-speed","streaming","compute","preload","texture","traversal","graphics","hitches","priority-3"]
symbols: ["VINT_COPY_ON_GRAPHICS","VINT_STREAM_TRACE","VINT_DRIVE_SPEED","Host::texture_send","wait_for"]
---

# High-speed streaming and sustained frame time on the RX 9070 XT

**The long freezes point to first-use compute pipelines. For sustained FPS, the strongest software lead is the burst of CPU work when streaming textures become visible.** Keep the default copy routing for now. The queue change helped some sections and left the main burst cost in place.

Across five traced laps, all 16 intervals of at least one second included same-key compute creation overlapping the wait. These matched spans covered **150.553 of 151.281 seconds (99.52%)**. Even the least covered gap was over 96% matched. All 54 distinct compute keys with waits of at least 250 ms were absent from their respective startup usage histories. This finding concerns these captures only.

| Traced lap | Max render | Full FPS | FPS below 100 ms | p50 / p95 / p99 ms | ≥1 s gaps | Worst ms | Mean texture CPU ms |
|---|---|---:|---:|---|---:|---:|---:|
| metro 1 | 1712×960 | 13.13 | 26.84 | 34.59 / 61.23 / 92.82 | 5 | 11,968 | 5.45 |
| metro 2 | 1712×960 | 20.45 | 27.16 | 34.86 / 57.38 / 85.05 | 3 | 15,373 | 5.43 |
| pixels | 1280×720 | 21.43 | 29.44 | 32.81 / 49.10 / 60.73 | 2 | 16,109 | 3.49 |
| reference | 1712×960 | 19.18 | 24.55 | 38.86 / 61.84 / 79.04 | 3 | 13,254 | 6.37 |
| graphics | 1712×960 | 18.42 | 24.60 | 39.18 / 61.08 / 83.82 | 3 | 15,856 | 6.61 |

Full FPS divides frame count by the sum of title present intervals. The diagnostic column excludes intervals ≥100 ms from both numerator and denominator. It isolates ordinary throughput imperfectly. Rare gaps are easily missed by p99. `graphics` alone enabled `VINT_COPY_ON_GRAPHICS=1`. The last blocked present in `reference` ended 7 ms after the final hook. Include its 8,178 ms interval because most of it was within the lap.

## Workload and controls

December 13, 2026. Use the [PC baseline](baseline.md) host, title and settings, and the [streaming trace runbook](trace.md). Ryzen 9 5950X, 32 GB, RX 9070 XT, driver 32.0.32029.2010. Release profile with bench features and local probes on the revision above. Rust 1.100.0, traced executable SHA256 `62b885191306deeef43e660078d8cc899131c8f5721fce5cac786b67b5593e22`. Series X mode, borderless SDR, 2560×1440 reported to the title, FSR 4.1, 60 target, frame generation and mods off, direct feed, async compute off, eight storage workers. Keep the output and all other flags fixed. Resolutions below are maximum internal sizes in the log.

Each process got a new copy of the same saved world. All shared one accumulating **test copy** of the pipeline cache. Both usage history and driver cache can evolve. Runs measure successive visits, not identical cold starts. Pilot used the earlier bench executable with card timing, without the new event stream. It had 20 intervals of at least one second over two laps. This rules out the new trace as a prerequisite for the freezes. It does not measure the trace's cost.

Use the six-point 4,698.6 m loop at 45 m/s (162 km/h) three metres above the path at frozen noon. Allow 35 s to settle after moving to the first point. The route goes north from (-690.2,170.8) via (-709.2,514.6) to (-747,1199), east to (-150,1200), south to (-150,-600), west to (-650,-600) and back. Use lap timestamps in the log. A clean lap takes about 104.4 s. This stresses streaming without vehicle physics. In `metro`, focus separation reached 692 m because the route advanced during a freeze. Do not assume identical assets or geometry across passes.

## Multi-second stops

In `metro` the eight intervals ≥1 s totalled **74.568 s**. The union of compute pipeline waits within those intervals covered **74.190 s (99.49%)**. The remaining 378 ms are unassigned. Worker I/O overlapped 424 ms and CPU texture processing totalled 95 ms. These scopes overlap and cannot be subtracted again. Join each event to the interval ending at the raw frame timestamp. Clip and union simultaneous waits, including multiple waiters for the same key.

- Frame CSV line 3990 covers 11,919.886 ms. Two compute keys starting `0f21b01d82e10c5a` and `76c135ea536f430d` account for 11,881.38 ms of sequential waiting. Line 5453 covers 15,373.265 ms, with 15,264.043 ms waiting. Its neighbour 5452 took 54.214 ms with zero measured compute wait despite 448 completed storage jobs.
- Across both laps 46 waits ≥250 ms matched 30 different compute keys. Each wait overlapped creation of the same key for at least 99.997% of its duration. None of the 30 were in the first 3,098 entries of the append-only usage list at launch. Prefixes were unique in the list. In the next process all 30 were made during preload in at most 17.982 ms each. New keys still blocked that run.
- Independent on-foot check in `car2`, line 4506, before entering a vehicle. An 8,975.44 ms interval contained 8,947.052 ms of compute waits and 0.888 ms of worker I/O. Both keys were new. This check is excluded from the flight comparisons.

The [preload filter](../../crates/vint-gpu/src/pipeline/make.rs#L1353) in those runs skipped compute keys absent from a nonempty usage history even with `VINT_LAZY_COMPUTE=0`. The [current policy](pipeline-counts.md) also admits manual profiles, learned keys, opening history and earlier slow compute keys. A [required pipeline](../../crates/vint-gpu/src/pipeline/make.rs#L711) can force the caller to [create it inline or wait](../../crates/vint-gpu/src/pipeline/make.rs#L918). A disk blob does not guarantee short driver creation. The trace includes the entire creation path. It cannot separate driver compilation from internal driver cache work.

**First intervention** — collect full keys across representative routes, validate against the same translation options, build and driver, then prepare those known slow compute pipelines during loading using the existing usage path. Keep first-use correctness for unknown keys. Measure startup cost, new keys and whole-lap tails on withheld routes and after a driver change. Avoid enabling `VINT_COMPUTE_ALL` globally. These runs establish the stalled path, with no guarantee that every historical freeze had this cause.

## Streaming load away from the long stops

In `metro` lap 2, 474,300 requests represented 33,688 MiB of declared output. Queue age p95 was 75.884 ms, worker service p95 1.411 ms, read 0.863 ms, inflate 0.624 ms, BCpack 11.988 ms and store 0.502 ms. Status publication p95 was 59.182 ms, maximum 313.638 ms. The 198,828 detiles covered 13,002 MiB of source at 0.258 ms p95. The longest measured relay and meter took 13.578 and 4.545 ms respectively. Queue age is parallel backlog. No direct first-use wait follows from it.

The median report showed roughly 250 mip operations per frame versus 34 on the deck walk. Raw texture CPU time rose from 0.472 ms walking to 5.43 ms here. Of that, 0.011 ms went to taking mip work, 0.007 ms to collecting events, 5.123 ms to the shared submission section and 0.286 ms to slots. Mip recording alone measured 1.67 ms in a median report, inside a broader scope. The split points to recording and submission before lock acquisition. CPU time can overlap GPU work.

## Priority 3 experiments

1. **Texture submission.** Group intervals under 100 ms with zero recorded pipeline wait by lap and 1/20th of route distance. Compare median frame times within each sector for ≤50 versus ≥500 publication events, requiring five samples of each. These are event counts, including repeated handles. All 12 eligible `metro` sectors slowed, with median paired increases of 18.69 ms per frame and 18.67 ms in texture CPU work. The same comparison gave +19.03 / +18.19 ms in 11 of 11 `reference` sectors and +20.11 / +20.53 ms in 9 of 9 `graphics` sectors. This is an association with a heavier workload. It does not promise 19 ms of savings. On `reference` line 6065, 3,498 publications accompanied 87.17 ms of texture work in a 150.50 ms interval with no compute wait. The previous frame logged 675 publications and 23.08 ms of texture work in 70.09 ms.
2. **Buffer copy routing.** The default `reference` lap enqueued 14,006 copy waits (6.92/frame) and recorded 36,726 reverse dependencies. These events disappeared in `graphics`. Median report time between submitted lists following a copy wait went from 5.12 ms to no such group. Median active graphics queue time rose from 24.95 to 31.50 ms, which now includes the rerouted work. [Texture sends](../../crates/vint-gpu/src/host.rs#L9075) already execute on graphics. Five of six matched sectors improved with the switch, median paired change −3.36 ms (+1.89 FPS), but the diagnostic full-route rates differed by only 0.05 FPS. There is insufficient evidence for a global switch.
3. **Render cost.** Median active graphics time was 23.19 ms at lower resolution versus 24.95 ms on return to reference. All five matched sectors improved, with median paired change −2.11 ms (+1.62 FPS). The reduced pass had less texture work too. Even at that setting active graphics time alone exceeds a 16.67 ms budget. Treat this as a diagnostic, with no quality change recommended.

For the last two comparisons, align 20 equal wall-clock sectors, reject any interval ≥100 ms, any reported drop or indirect miss, or mean draw counts differing by more than 15% relative to the lower count. Compare `reference` against each variant. There were zero qualifying three-way matches across `metro` lap 2, `pixels` and `reference`. A single pass per variant, evolving caches, world state, different skipped distances and occasional reported drops make the paired results directional. No flight respawns, trace losses or GPU mark losses were observed. The aborted loading attempt and failed road setup were excluded.

**Next sustained-FPS experiment** — split [texture work](../../crates/vint-gpu/src/host.rs#L8681) around operation preparation, [recording](../../crates/vint-gpu/src/host.rs#L8992), list close/execute, handle publication and retirement. Measure resource creation, barriers, bytes and generations. Isolate repeated work on the same generation within one ordered batch and time first shader consumption before trying to merge it. Verify aliases, draw counts, image quality and tails with alternating controls. Run the [validation plan](plan.md) before adopting changes.

This trace reaches storage, decode, detiling, publication, submission, fence dependencies, pipeline creation and present. It does not connect each title request to its first shader read, quantify OS paging or isolate individual GPU wait durations. VRAM usage samples peaked at 10,581 MiB across the traced flights. The headroom and short worker times do not exclude brief residency or scheduling stalls. The local lab retains the raw logs, paired sectors, per-stage counts, worst frames with neighbours and 55 file hashes. SHA256 of the digest manifest was `c82b492e47e079e112538bdb5580a3c57c9081dcce5d2d09f15a6c8dbd764ae2`.
