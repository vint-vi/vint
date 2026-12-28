---
id: "descriptors"
title: "Descriptor mirroring and sustained frame time"
kind: "observation"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["streaming","descriptors","profiling","registry","synchronization","lock","throughput","adaptive","flight"]
symbols: ["VINT_DESCRIPTOR_FAST","MadeKeys","Slots","HostHeap::make_from","texevents::hold","desc_registry","desc_reused","HostHeap::staged_shift","USER_TABLE_SHIFT","VINT_TABLE_RECORDS","VINT_ROOT_SPANS","matches_fill"]
---

# Descriptor mirroring and sustained frame time

## Persistent descriptor lists

The [persistent slots](../../crates/vint-gpu/src/draw.rs#L1509) allocate a boxed table on first access and track each occupied index once. [Borrowing a table](../../crates/vint-gpu/src/draw.rs#L8542) must preserve its index. [Reset](../../crates/vint-gpu/src/draw.rs#L1538) visits occupied slots, invalidates their contents and evicts idle entries. A table left in the cache after reset still needs to be rebuilt before reuse.

A mirror sweep can inspect more descriptors than a shader consumes. When investigating a warning, match the actual root table, slot view, list and fence to the draw or dispatch. Report both counts separately. A warning alone cannot identify the resource read at the point of a device fault.

## Experiment

Use `VINT_DESCRIPTOR_FAST=1` on the child process. The [policy](../../crates/vint-gpu/src/texevents.rs#L799) is read once. Unset it and restart to restore one lock, ordered slot lookup and the ordinary write path. The option is independent of [adaptive sizing](adaptive.md). Both arms of this experiment enabled adaptive sizing. The changes are grouped to test the effect on sustained throughput. The design does not isolate each change's contribution.

- [MadeKeys](../../crates/vint-gpu/src/descriptor/host.rs#L21) splits the heap's record keys into 64 stripes. Slot `i` takes lock `i % 64` and element `i / 64`. One-stripe mode uses element `i`. [Record writes](../../crates/vint-gpu/src/descriptor.rs#L1913), mirrors, remakes, [expired slots](../../crates/vint-gpu/src/descriptor/host.rs#L1284) and reclamation use the same mapping. Keep the read, judgement and update together under the slot's lock. Do not acquire a second stripe.
- [Slots](../../crates/vint-gpu/src/texevents.rs#L809) uses the existing fast hash for exact handle and written-key lookup. Address ranges and release processing retain their order. [Hold](../../crates/vint-gpu/src/texevents.rs#L2372) passes the same registry entry to [find_at](../../crates/vint-gpu/src/texevents.rs#L1982) and the residency decision. Missing entries and clamping failures still have distinct handling.
- [Equivalent views](../../crates/vint-gpu/src/texevents.rs#L2521) require a current registry slot, the same Hosted object, address, resource key and [all ten effective SRV words](../../crates/vint-gpu/src/texevents.rs#L2086) after clamping. [Write suppression](../../crates/vint-gpu/src/descriptor/host.rs#L2271) additionally checks the old made key was live and that the slot still holds the same D3D12 resource. A stale key, release, null or failed lookup goes through the ordinary handling. Keep the title record, generation, lifetime, hold decision and registry updates. Avoid rewriting an identical view and replacing its resource reference. No queued handles are discarded.

## Reading the comparison

Use `python -B tools/texture_profile.py <folder>` and the [counter dictionary](trace.md). Keep `bench` and `VINT_STREAM_TRACE=1` identical across arms. Both arms include the new effective words in the registry, the stripe abstraction and additional timing probes. Compare within this build. Check the control against older [adaptive results](adaptive.md) for drift.

A frame at the earlier 26.44 FPS averages 37.82 ms. The earlier 54.27 ms was a mean of two p95 values. Compare mean texture elapsed time with mean frame time. For slow frames, select frames by interval and use texture timings from those same frames. CPU elapsed time can overlap GPU activity and includes waits. The change in elapsed texture time and the change in FPS answer different questions.

## Measured flights with tracing

December 13, 2026. Same RX 9070 XT, 5950X, 32 GB, driver 32.0.32029.2010, Series X, 2560×1440 borderless SDR, FSR 4.1 up to 1712×960, 60 target, frame generation and mods off. Use the [4,698.6 m flight](flight.md) at 45 m/s, 3 m up and noon frozen after a fresh launch and 35 s settle per lap. Each process used a separate copy of the same save seed. Reuse the isolated pipeline cache, restore text metadata including 3,635 ordinary keys and keep the [64-key profile](adaptive.md) fixed. Default copy routing, `VINT_KEPT_MIPS_ADAPTIVE=1`, no fixed cap, combined mip reads off. Release with `bench`, Rust 1.100.0, executable SHA256 `3c332d5bae4a56da529b58d4a4e603d5f5c1cf259850c9c7a2c09874352bfcde`.

| Run in order | Presents | Full FPS | FPS under 100 ms | p95 ms | p99 ms | Max ms | Texture ms | Mirror ms | Descriptor µs/call | Flagged buckets |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| A1 Control | 2,712 | 25.96 | 26.20 | 55.29 | 64.93 | 1,020.70 | 5.50 | 2.97 | 7.27 | 2/102 |
| B1 Fast | 2,842 | 27.22 | 29.45 | 49.47 | 62.42 | 7,857.00 | 3.69 | 1.69 | 4.90 | 7/96 |
| B2 Fast | 2,855 | 27.33 | 27.43 | 53.00 | 64.51 | 118.66 | 4.42 | 2.04 | 4.84 | 1/103 |
| A2 Control | 2,447 | 23.43 | 26.40 | 56.11 | 73.29 | 11,645.63 | 5.97 | 3.12 | 7.07 | 1/91 |

FPS uses reciprocal mean interval, filtered FPS excludes entire intervals ≥100 ms. Flagged one-second buckets recorded dropped draws or indirect misses. In each comparison, exclude sectors with either flag, intervals ≥100 ms including spanning gaps or draws differing by more than 15% of the smaller count. Of 20 equal wall-time sectors in A1/B1, 8 matched and all improved, median −5.61 ms. Only 2 also matched texture region counts within 15%. In B2/A2 all 9 draw-matched sectors improved, median −1.25 ms. All 7 also matching texture region counts improved, median −1.05 ms (+0.76 FPS) with −1.15 ms in texture time. These sectors share the same lap conditions.

The equal-run mean under 100 ms rose 26.30 → 28.44 FPS. The interrupted B1 lap recorded fewer draws (5,642 vs 6,470 in A1) and fewer uploads. The wall-clock route can skip scenery during long freezes. Removing the interval does not fix the workload mismatch. Treat the 8.1% difference as descriptive. Minimum available budget above usage was 1,733 / 2,026 / 1,390 / 1,157 MiB. B2 and A2 both contracted to 512 MiB late in the run.

## What changed

- Mean immediate mirror time fell 3.05 → 1.87 ms/present. Across all drain paths descriptor time fell 7.17 → 4.87 µs/call, a 32% reduction even after accounting for fewer calls. Mean made-key lock acquisition fell 0.671 → 0.128 ms/present. The elapsed time inside hold excluding entry to the registry fell 1.23 → 0.82 ms. Registry acquisition itself was small (0.036 → 0.041 ms). Wait timings include scheduler time.
- The new equivalent-view path skipped just 0.16 writes per present out of 315 event calls on average. The existing equal-record path already handled 32–43 calls per present in the fast runs. Physical write suppression had little opportunity. Further speculative write elision risks stale views for little measured benefit.
- In the two controls texture time averaged 14.4–15.6% of intervals under 100 ms, increasing to 28.9–32.0% for intervals from p95 to under 100 ms. In the fast runs the same ranges were 10.9–12.0% and 24.2–26.3%. These are ratios of sums on the same frames. They are not estimates of recoverable frame time.

## Hitches

All four traced runs matched 64 selected keys before input and recorded no later wait for those keys. B1 line 4860 had 7,823.75 ms of matched creation for three other compute keys. A2 line 5637 had 11,609.57 ms for another two. Their raw frame texture times were 3.48 and 6.41 ms. These interruptions make whole-lap FPS a poor estimate of the descriptor effect.

A1 line 4206 had 8.88 ms of texture submission and no compute wait in 1,020.70 ms. Multiple worker [detile spans](../../crates/vint-gpu/src/mips.rs#L2226) overlapped for about 950–972 ms. These include [host resource creation](../../crates/vint-gpu/src/mips.rs#L2257) and [upload allocation](../../crates/vint-gpu/src/texevents.rs#L1377). They explain the long I/O envelopes without establishing a disk bottleneck or proving the main thread waited on them. Split those spans and correlate status completion and main-thread scheduling if this recurs.

## Lower-overhead validation

Run the same executable and route with `VINT_STREAM_TRACE=0` and the raw frame and graphics counters still on. Use the same profile for all four laps. This separate 69-key candidate adds only the five newly confirmed keys from B1 and A2. SHA256 `4cd8b15d8841d0ad6174626e8bdbce6f3bd84798e271f3823511651938bf9746`. Control ran first in the initial pair and last in the repeat. All matched 69 selected keys at launch. Do not pool these results with the four traced flights or attribute differences between the two series to tracing alone.

| Order | Presents | Full FPS | FPS under 100 ms | p95 ms | p99 ms | Worst ms | Texture ms | Flagged buckets |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Control 1 | 3,002 | 28.751 | 28.751 | 48.968 | 58.372 | 76.916 | 4.066 | 2/102 |
| Fast 1 | 2,968 | 28.426 | 28.452 | 48.155 | 56.832 | 128.715 | 3.361 | 6/102 |
| Fast 2 | 3,012 | 28.844 | 28.866 | 47.858 | 58.907 | 113.892 | 3.311 | 1/103 |
| Control 2 | 2,849 | 27.278 | 27.320 | 52.205 | 65.524 | 129.419 | 4.621 | 2/102 |

Mean texture CPU time fell 4.34 → 3.34 ms (−23.2%) and mean per-lap p95 fell 50.59 → 48.01 ms (−5.1%). Sustained FPS averaged 28.04 → 28.66 (+2.2%) with each lap weighted equally. In the first pair the optimized path lost 0.30 FPS and improved 5/10 comparable sectors (median +0.26 ms/frame). In the second it gained 1.55 FPS and improved 9/10 (median −2.49 ms/frame). Texture time improved in both sets of matched sectors (median −0.46 and −1.36 ms). The optimized laps averaged 4% more draws. Driver state and world activity varied. The data support lower CPU cost, with an uncertain sustained FPS effect. No interval exceeded 130 ms in this series. No per-event trace was recorded to assess individual prewarm hits.

## Priority and release decision

For intervals under 100 ms in the lighter optimized laps, average texture submission was 3.32 of 34.90 ms (9.5%). From p95 up to 100 ms it was 11.14 of 54.17 ms (20.6%). Texture work remains relevant in streaming bursts. For sustained FPS, prioritise active graphics work and delays between lists. Graphics reports in the optimized pair averaged 24.80 ms active per frame and 10.32 ms between lists. About 5.07 ms of those gaps followed a copy queue dependency and 3.42 ms preceded submission. These GPU report means sample different windows from CPU present intervals. Never add CPU texture time to the graphics timeline. A gap following a wait can include other scheduling. The earlier [queue routing trial](flight.md) did not establish that moving all copies improves FPS.

The [GPU pass study](gpupasses.md) varies internal resolution and copy routing separately. It links submission clocks to GPU starts and CPU observations of fence progress. Investigate selective scheduling only for delays that actually leave the GPU idle. Keep `VINT_DESCRIPTOR_FAST` opt-in pending more scenes, longer pressure runs and visual checks. Retain the unmodified 64-key control for reproducing the traced comparison.

All eight runs finished with verified save and seed hashes, no respawns, no reported device removal and no missing GPU marks. The four traced runs reported zero event loss. Static start views of the road, buildings and foliage were consistent where visible. The foreground app occluded much of both captures. This check cannot establish in-motion equivalence. Dropped draws and indirect misses still require investigation. The private lab retains the scripts and results, including a 136-file digest list with SHA256 `c41239203f646bdc24c41d852bcb7900812645ed44d491c53e3047990c90d7f4`.

## Recording costs on the later VINT build

The strict trained preset from [the lighting study](lighting.md) uses the same scale and keeps the mirror fast path. Counters from completed five-second reports in `pre7hottimed` averaged 11,701 transient and 111 persistent table builds per frame. They described 99,360 entries, including 32,220 entries named by their heap byte address. 28,500 entries were carried from earlier fills. Another 12,727 table binds required no work on the selected entries, including 5,875 with no outstanding work anywhere. Another 6,858 binds of a standing list made 32,278 entries readable. These are counts at different stages and can overlap.

With `VINT_CPU_PROFILE=1`, `pre7cputimed` reported 78.67 ms inside list-state callbacks across recording threads, with 1.50 ms acquiring their state locks and 45,717 calls per frame. Descriptor table handling was 35.90 ms, including 19.40 ms building lists, 5.53 ms on further walks and 7.64 ms elsewhere in staging. Root argument processing was 14.10 ms. These totals are nested and parallel. That build used contended diagnostic counters. The current [counter implementation](../../crates/vint-gpu/src/prof.rs#L1) separates writers. Repeat with GPU marks off before estimating CPU cost. The marked run was 25.96 FPS against 27.42 for the same marked build without CPU counters.

## Rebuilding descriptor lists in one pass

[Shape lookup](../../crates/vint-gpu/src/descriptor.rs#L676) mixes the address-independent resource and view descriptions in parallel. Both the local cache and the shared index still compare the entire shape, including the unordered flag. A collision can increase probing. It cannot identify a record. The numeric buckets are transient and are unrelated to the disk cache. In an isolated release microbenchmark on the 5950X, hashing 256 synthetic inputs in varying test order took a median of about 26 ns each before and 6 ns after. This measures the arithmetic, excluding probes, copies and GPU work.

The [entry walk](../../crates/vint-gpu/src/draw.rs#L10270) maintains the pending-read count and mask when writing each descriptor, including carries and byte views. It no longer needs to rescan every entry after building or retaking a list. On [resource changes](../../crates/vint-gpu/src/draw.rs#L10281), add work for entries whose previous read expired. Never clear a pending read just because another stage skipped it. The same submitted read and successful preparation still discharge the work. The list, mask and counter are usable only after a complete build. The [table counters](../../crates/vint-gpu/src/tablefill.rs#L484) skip the byte-mask popcount with diagnostics and card timing off. Dropped entries and unknown layouts are always counted.

## Ready table experiment

`VINT_TABLE_REUSE=1` tests a shorter route through [table staging](../../crates/vint-gpu/src/draw.rs#L7406). A slot must already refer to a valid build in the same list, list part, live serial, view heap and persistent write sequence. Preserve all [invalidation checks](../../crates/vint-gpu/src/draw/reuse.rs#L28). Decline on a changed count, unfinished rebuild, reads beyond the saved words, half-view handling, possible conversion of byte-addressed entries to slots, or any named or selected entry that needs work. The [read check](../../crates/vint-gpu/src/draw/reuse.rs#L38) uses the same bit positions as the full walk. Common scratch chunk reconciliation, view bindings and root constants still run. Unset the flag and restart for the control.

Use `VINT_CPU_PROFILE=1` to count directly reused tables per frame. Compare the timing-off flight without this diagnostic. Exercise changed fills, writes, object openings, selected entries, empty bitsets, odd sizes and long runs with list reuse. An unchanged GPU handle alone cannot establish that a resource is current.

### Compute root constants

The optional [shader table-word pass](shader-translation.md) keeps the list path above. It reads only the final CPU words for this stage after any view substitutions, null extension and chunk changes. A [checked lookup](../../crates/vint-gpu/src/draw.rs#L1768) requires a matching slot and byte offset, a whole descriptor and an in-range index. If any check fails, the uniform fallback reads the list on the GPU. An active bit is written for every bind. This experiment does not enable table reuse. Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`.

## Reuse measurements and a failed launch

On `4e2335d7e81649d7…` the two CPU profiles with GPU marks disabled measured 27.352 and 28.089 FPS, respectively, for the control and reuse path. In completed five-second reports, parallel callback time changed from 69.479 to 67.126 ms per frame across 45,568 and 43,984 calls. Both averaged about 1.525 µs per call. Table handling went from 31.55 to 30.20 ms with about 10,990 direct tables per frame on the second flight. Frame-weighted draw counts differed by about 5%. This does not establish faster recording.

The first timing-off pair (`pre11hotclean`, `pre11tablesclean`) was 26.831 and 23.783 FPS. Two [cold compute creations](streaming.md) overlapped the long frame in the second arm. The reverse-order candidate `pre12tablesclean` exited with device removal during settling before the lap. No score was recorded. The comparison remains incomplete. Keep reuse off.

The second option resolves the raw view's [byte offset](../../crates/vint-gpu/src/draw.rs) at bind time. If bit 31 marks an address in the fed heap, shift the word left four places in 32-bit arithmetic, exactly as in the shader. Otherwise require an immutable staging slot in the bound heap's own [region](../../crates/vint-gpu/src/descriptor/stage.rs#L237) and a known [CPU mirror](../../crates/vint-gpu/src/descriptor/host.rs) of 0, 4, 8 or 12 bytes. Reject foreign heaps, title-writable slots, ray structure markers, unknown offsets and missing tables. The mirror uses 255 for offsets that do not fit so a large offset cannot look like zero.

The [lowering](../../crates/vint-shader/src/emit/table_words.rs) emits a second entry in the same uniform branch for each requested offset. Direct and fallback paths meet before any resource operation. The normal descriptor, preparation, root SRV, queue and lifetime requirements remain in force. With `VINT_RENDER_AUDIT=1` in a GPU profile, Z J contains the bind time in microseconds, promoted words, requested offsets and whether the group resolved in full. See `tables_per_present` in the [profile reader](../../tools/copy_profile.py).

## Recording repeated table fills and root constants

Both experiments default off. The [indoor trials](indoor.md) use them together. Neither permits skipping resource preparation or keeping a view alive across a generation change.

* `VINT_TABLE_RECORDS=1` checks the [current layout](../../crates/vint-gpu/src/tablefill.rs#L122) against the previous walk under the existing carry conditions. Slot order, range, count and class must agree. Ignore the per-walk flags. Compare the new descriptor contents even when the layout matches. The [captured words](../../crates/vint-gpu/src/draw.rs#L1559) can satisfy a later read of the same immutable transient fill. A new fill at the same address invalidates that build. Persistent or missing entries still use live memory. The [decoder](../../crates/vint-gpu/src/descriptor.rs#L1781) extracts a reference. The [reader](../../crates/vint-gpu/src/draw.rs#L8194) still resolves it against the live generation and staging state.
* After preparing the table, the same switch checks the [static and constant-selected reads](../../crates/vint-gpu/src/draw.rs#L1618) against byte-addressed descriptors and the slot conversion mask. With adequate extent, no conversion, no half twins and no reflection, [place the existing words](../../crates/vint-gpu/src/draw.rs#L7661) without borrowing scratch vectors. Chunk reconciliation still runs. Diagnostics retain the full walk.
* `VINT_ROOT_SPANS=1` [plans](../../crates/vint-gpu/src/pipeline/host.rs#L500) contiguous copies from the same constant parameter only for strictly ordered destinations. Missing or short sources fall back to the full loop. Dynamic words are still read on each bind. For a [known block of the same length](../../crates/vint-gpu/src/draw/root_spans.rs#L128), one [root write](../../crates/vint-gpu/src/draw.rs#L3406) covers the first through last changed DWORD. Unknown or resized blocks receive all words.

## Staged slot release diagnostics

In a separate diagnostics-enabled run on 27 December 2026, [object destruction](../../crates/vint-gpu/src/shows.rs) reported 57 staged slots. The writers were 37 placed texture views, 11 shader views, seven unordered views and two buffer views. The log contained no subsequent bind naming a stale descriptor. It cannot establish whether those slots were still owned when destruction occurred. A bench-only build omits this check.

The diagnostics build now records the CPU frame just before the [individual slot](../../crates/vint-gpu/src/descriptor/stage.rs#L286) or [set of slots](../../crates/vint-gpu/src/descriptor/stage.rs#L498) returns to the free list. The marker stays with the descriptor until the next write. The [record](../../crates/vint-gpu/src/shows.rs#L225) retains its object counts, destruction errors and stale-bind detection even after release. This marker says nothing about GPU fence completion. On a repeat, inspect unmarked destruction events and every stale bind first. No descriptor writes or lifetime extensions are added.

### Staged slot follow-up

Two later 1440p Native AA depth-of-field checks in an iterate build with diagnostics and bench enabled recorded the CPU release marker on all 54 and 61 destruction reports respectively. Neither log contained a subsequent bind naming a stale descriptor. These checks support a released-slot explanation for those runs only. They do not establish GPU completion or retroactively classify the earlier unmarked reports.
