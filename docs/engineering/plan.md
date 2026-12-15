---
id: "plan"
title: "Five steps to isolate frame-time losses on the RX 9070 XT"
kind: "plan"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["rdna4","root-cause","performance","experiment","profiling","acceptance","xbox"]
symbols: ["Host::texture_send","copies_behind_queues","relay_wait","VINT_COPY_ON_GRAPHICS","VINT_FEED_DIRECT"]
---

# Five steps to isolate frame-time losses on the RX 9070 XT

Start with a fresh [indoor walk](walking.md) and a separate deep profile. The sustained target is 60 FPS at 2560×1440 with FSR 4 Quality or Native AA, full visual quality and frame generation off. Rank candidates using their measured duration, overlap and the share a change could realistically recover. Draw count, GPU clocks and visibility matter when comparing runs. The [earlier idle analysis](idle.md), [GPU queue analysis](gpupasses.md) and [lighting trials](lighting.md) describe the previous campaign.

**What delayed the next frame?** Distinguish submission work, queue dependencies, GPU rendering, title work and deliberate pacing. The [deck measurements](baseline.md) establish a warm PC baseline. The [45 m/s flight](flight.md) covers the streaming investigation in step 2, the copy routing and texture probes in step 3 and a resolution diagnostic. The best-supported explanation for the multi-second gaps is compute pipeline creation at first use. Continue investigating sustained throughput separately. Keep the [historical captures](observations.md) separate from the current build.

## 1. Establish a repeatable comparison

Use the warm PC runs on `7f9a303` as the reference. Keep earlier team builds separate. Record executable hashes, actual compiler and features, OS and driver, CPU, RAM, GPU, GPU upload support, console mode, worker count, shader options, effective queue types, cache state and resolved launch options. Use a clean test data copy. Disable frame generation, mods, overlays and discretionary logging. Hold Anti-Lag, sync, display mode, output size and render scale fixed. Check actual internal resolution and dynamic scaling in each scene where available.

Record one clean [indoor walk](walking.md) before changing performance code. Then collect a separate diagnostic walk from the same build. Give each process its own new copy of the same save. Keep setup outside the measured circuit. Use historical controls only to describe variability. Label load transitions and interruptions. Separate cold starts from warm runs. Follow [capture guidance](capture.md) and record title intervals independently of displayed frames.

Xbox traces are unavailable. Use paired PC deltas and variation between warm PC controls as the acceptance criteria. Hold the PC target at 60 Hz (16.67 ms) and track intervals over 33.33 ms independently. Keep an uncapped diagnostic pass separate. Retain absolute frame times so an improvement is visible even if both versions miss the budget on every frame.

**Exit** — a run manifest and frame series with per-scene p50/p95/p99, worst interval, budget misses, >2× budget events per minute and longest consecutive miss streak. Use a 0.5 ms timing tolerance for paced budget misses. Compare instrumented and release timing on equivalent populations.

## 2. Trace the producer that delayed each slow frame

Use the current [indoor ranking](indoor.md) and test one hypothesis at a time. Earlier [deck runs](baseline.md) motivated these diagnostic checks.

1. For hitches, time per-second collection and file flushes on the presenting thread. Capture scheduler descheduling, locks and waits over the same interval. Repeat without the optional logging under an independent present trace. Move sampling or writes off-thread only if this shortens repeated gaps.
2. For sustained losses, time long GPU passes, idle gaps and their producers. Use the observed dispatches, draws and pixel workloads to separate GPU cost from CPU recording or queue delay. Trace copy fences directly before changing queue policy.
3. For historical high-speed freezes, consult the archived [streaming trace](flight.md). Capture asset demand, reads, decompression, mip work, pipeline first use, residency and first consumer together. The deck workload cannot test this failure. Verify which work delays the consumer before batching or caching it.

Use the [bench counters](capture.md) to locate bad segments. Repeat a short segment with Tracy and a queue timeline. If correlation is missing, add a bounded event buffer at [frame counting](../../crates/vint-gpu/src/host.rs#L15945), [submission](../../crates/vint-gpu/src/host.rs#L11619), [relay waits](../../crates/vint-gpu/src/host.rs#L6797) and [landing](../../crates/vint-gpu/src/host.rs#L10604). Include CPU thread, timestamp, frame, submission, queue, fence value, wait reason and the next consuming list. Keep reason tags for sweep versus other sync and list versus results pressure. Record lost events.

For the worst ten intervals and matched normal neighbours per scene, trace back from present through wait, producer and last runnable work. Attribute only time that delayed the next frame. Do not sum overlapping stage averages. Check the prior frame for work still outstanding.

| Trace signature | Next test |
|---|---|
| Empty queues while submitter is active | Split texture preparation, write-watch, descriptor binding and lock contention in step 3. |
| Graphics waits for copies, or CPU blocks for a pending writer | Test routing and range dependencies in step 3. |
| Queues starved while submitter is idle | Check title sleeps, workers, pipeline waits and pacing in step 4. |
| Long GPU zones with little idle or fence delay | Compare pass costs and render scale in step 4. |
| Periodic drain or worsening nonlocal usage | Match sweep events, budget headroom and paging in steps 3–4. |

**Exit** — ranked, non-overlapping critical delays in milliseconds per slow frame, each linked to a trace range and a counterexample. Retain an unknown category for gaps.

## 3. Test memory and synchronisation independently

The [compute and texture trials](tuning.md) covered a fixed retained-mip ceiling, the read-state probe and measured preload coverage. The [adaptive cache flights](adaptive.md) measure reuse and pressure. The [descriptor comparison](descriptors.md) found lower made-slot acquisition time and little registry lock time in [hold](../../crates/vint-gpu/src/texevents.rs#L2316). It also found few redundant effective views in [the mirror queue](../../crates/vint-gpu/src/texevents.rs#L1732).

The earlier [flight](gpupasses.md) found 8.19 ms of lighting, 5.15 ms after copy waits and 3.53 ms before submission. The [indoor profile](indoor.md) has a different distribution. Use the accepted indoor queue policy for further trials. Trace when it becomes ready, the destination ranges of copies, the corresponding queue dependencies and the first consumer before changing scheduling. The [copy probe](copy.md) separates marked copy intervals from other delays. Recheck device stability, draw losses, residency and texture equivalence before changing defaults.

Run only experiments consistent with the trace. Change one variable per process, repeat the same route, and verify that each change reached the intended code path.

| Hypothesis | Discriminating experiment | Conditional change and falsifier |
|---|---|---|
| Texture operations delay the submitter | Split [texture_send](../../crates/vint-gpu/src/host.rs#L8681) into MIPS lock/trim, OPS drain, recording, execution and descriptor work. Compare the same route at similar draw counts and track mip ops, bytes, slot rebuilds and time to first use. | If lock time dominates, move independent work outside the critical section. If repeated transitions or rebuilds dominate, coalesce within a safe batch. Preserve handle generations and visibility order. Reject if work overlaps an already busy GPU without delaying consumers. |
| Buffer uploads serialise queues | Compare default with `VINT_COPY_ON_GRAPHICS=1`. Measure both edges of [the queue chain](queues.md), affected batches, overlap lost and end-to-end tails. | If the chain shortens and frames improve, prototype routing by measured batch size or tracking the last relevant writer conservatively. Preserve ordering for unknown aliases. Reject if waits were already satisfied or equally expensive elsewhere. |
| CPU coherence work or readback stalls | Compare `VINT_FEED_DIRECT=1` with `0` only if supported. Separately test cold skipping when [refresh scans](memory.md) dominate. Trace `WHY_READ`, `WHY_STALE`, requested versus dirty bytes and first consumer. | Narrow overbroad spans or extend existing ordered GPU copies only where ownership is proved. Retain true CPU reads. Reject if savings are off the critical path or visibility changes. |
| Residency churn or forced sweep | Compare headroom and eviction traces over a long loop. Independently vary a bounded kept-mip ceiling with constant quality. Match `WHY_SYNC` to [actual sweep events](../../crates/vint-gpu/src/host.rs#L11688). | Tune cache retention only if churn and stalls move together. For confirmed sweep spikes, prototype incremental retirement gated by completed fences. Reject if memory grows without bound, quality falls or hitches lack matching events. |

**Exit** — for each tested path, show whether both its predicted intermediate signal and frame-time distribution moved. A correlation or lower byte count alone is insufficient.

## 4. Challenge the result against competing explanations

- **CPU recording and title scheduling.** Compare busy threads, ready-to-run delays, frame-event sleeps, recording locks and draw binding with submission idle time. Profile storage workers separately. Test recording worker counts with care because [expanded workers also affect async compute](queues.md). Hold the count fixed for a queue-type test and require real compute traffic. If CPU-bound, target measured lock or redundant descriptor work.
- **Pipeline creation.** Repeat cold versus warm, align pipeline waits and drops with first use, and keep the compile policy fixed. If causal, prewarm only demonstrated misses or adjust worker scheduling. Check that all required draws still run.
- **GPU rendering and pacing.** Keep the Quality or Native AA target fixed within a comparison. Inspect translated draw, dispatch and barrier zones, swap-chain time and frame-event delays. If expensive passes scale with pixels, inspect the hot programs and state transitions. If pacing dominates, reconcile the cap and presentation path first.

**Exit** — a ranked list of supported, rejected and unresolved explanations for sustained slowdown and for hitches separately. Choose the smallest change with measurable recoverable time.

## 5. Validate one fix and guard against regression

Write a failing check or replay for the demonstrated dependency. Implement one reversible change, rerun [focused tests](runtime.md) and compare it against the accepted baseline. Allow at most three trial launches for that optimisation. Reject an isolated win, a workload mismatch or a result explainable by ordinary clock variation. Only a repeatable, quality-preserving improvement becomes the next baseline. Profile that baseline afresh before selecting the next candidate.

A proposed acceptance rule is an improvement in the primary scene's p99 or miss rate beyond observed control variation, with the predicted critical delay reduced, no repeatable p50 or other-scene tail regression and no deterioration over the long loop. Check visuals at fixed landmarks, draw drops, aliases, CPU readback, slot reuse, load transitions, memory growth, hangs and device removal. Run diagnostic correctness checks outside scored captures. Revert on stale data, missing draws, instability or an unexplained change in quality.

**Exit** — publish the revision pair, run manifests, trace references, per-scene changes, correctness evidence and rollback switch in the internal experiment record. Limit claims to the measured PC configurations.
