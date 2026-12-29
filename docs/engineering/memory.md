---
id: "memory"
title: "Which copy owns the bytes?"
kind: "source"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["uma","shadow","gpu-upload","write-watch","coherent","copyback","readback","aliasing"]
symbols: ["Shadow::update","ask_once","gpu_writes","merge_piece","store_runs","plan_card_order","direct_wanted","share_pool","VINT_ALIAS_SHARE","VINT_MIP_REUSE","VINT_UPLOAD_RECLAIM","VINT_NATIVE_OWNER","native_owner_roundtrip","unchanged_ahead"]
---

# Which copy owns the bytes?

A title GPU address can also be a CPU address. Identify the actual backing and the next reader before attributing a delay to memory. One address can be covered by multiple host objects. A mapped upload heap still involves data movement.

## Recovering local video memory

Press **Ctrl+Shift+F9** once to request recovery. The [input handler](../../crates/vint-hle/src/modules/gameinput.rs) queues it for the next [submission sweep](../../crates/vint-gpu/src/host.rs). F9 reports recovery in the memory section. [Automatic recovery](../../crates/vint-gpu/src/cardmem.rs) starts when process-local DXGI usage exceeds the smaller of the Windows budget and a configured cap. `VINT_OVERBUDGET_RECLAIM=0` disables automatic purging. The shortcut remains available. Bench runs can request a single purge at or after `VINT_PURGE_FRAME`.

The sweep drops unused [retained textures](../../crates/vint-gpu/src/mips.rs), unowned and unreferenced [shadow copies](../../crates/vint-gpu/src/shadow.rs), the cached upscaler runtime and empty buffer heaps. [Ray Regeneration](ray-regeneration.md) switches to game lighting at the frame boundary and drops private targets and contexts. Recorded lists retain resources until retirement. Live title allocations, saves, pipeline history and shared texture heaps with live placements stay intact. Purging can stall streaming or change reflections temporarily.

The refill hold lasts at least five seconds. Only a sweep can resume the provider. It waits for the usage sample to reach the target or lower while a budget is available. Persistent overruns can trigger another purge after five seconds. Compare the following sweep's DXGI usage against the initial reading in `VRAM recovery follow-up`. Cache references removed and empty heap sizes cannot be added to infer the change in residency. A live working set larger than the budget can still require lower settings.

### Radeon observations on 26 December 2026

The original play log reached 13,802 MiB against a 13,711 MiB Windows budget. VINT returned one empty 128 MiB heap. In the LMB fork, the card memory worker offers cold texture copies, shadow buffers and mips in tiers. VINT uses the existing submission sweep. It excludes live title texture copies because its ownership path lacks the fork's re-creation and invalidation checks.

In a 1440p Quality indoor bench test, removing 881 MiB of retained texture references without releasing active denoising contexts left reported usage at 9,708 MiB, up from 9,702. With temporary native lighting and Full Beer enabled, a separate forced purge removed 928 MiB of retained references and one empty 128 MiB heap. Usage fell from 10,045 to 9,630 MiB a second later. Both providers were recreated after the hold. These were different scenes under budget. Neither measurement establishes a guaranteed reduction or long-session recovery.

An 8192 MiB runner cap triggered automatic recovery at 8865 MiB. Usage was still 8607 MiB at the next sweep. The timer initially let the provider restart for one frame before the next overrun sample. The recovery flag now stays latched between sweeps. The repeat walk completed with 15 automatic purge attempts, no provider restart and 9136 MiB at the last follow-up. Windows allowed 15,419 MiB. This tested the internal limit and sustained fallback without inducing actual OS paging.

## Follow a buffer range

1. [Shadow](../../crates/vint-gpu/src/shadow.rs#L1) associates a title range with host storage. [Raw address translation](../../crates/vint-gpu/src/memory.rs#L1) points shaders into the same copies, including windows outside ordinary buffers. Inspect the buffer identity, title interval, offset and backing, not just the resource handle.
2. [Write tracking](../../crates/vint-gpu/src/watch.rs#L1) journals 4 KiB write-watch pages so overlapping copies see changes even after a query clears kernel state. Section views instead use first-write protection on 64 KiB blocks. [Remapping](../../crates/vint-gpu/src/watch.rs#L1617) invalidates old assumptions. Check guard faults, query cost and remap waits separately.
3. [AskOnce](../../crates/vint-gpu/src/host.rs#L12408) spans refreshes per shadow and includes sources of planned GPU work. [ask_once](../../crates/vint-gpu/src/watch.rs#L218) batches queries. [Shadow::update](../../crates/vint-gpu/src/shadow.rs#L3177) refreshes ranges. [Cold skipping](../../crates/vint-gpu/src/shadow/cold_skip.rs#L29) defaults on. If this stage is hot compare `VINT_COLD_SKIP=0` with default in separate processes. Measure bytes requested, span covered, pages examined, dirty bytes and time. Sparse spans can be expensive even with little copied.
4. [GPU write declarations](../../crates/vint-gpu/src/shadow.rs#L2529) keep overlapping in-flight ranges closed. [plan_card_order](../../crates/vint-gpu/src/host.rs#L6288) can arrange on-card copies, including [aliased refreshes](../../crates/vint-gpu/src/host.rs#L6135). When a source changes, [recheck and stale handling](../../crates/vint-gpu/src/host.rs#L12471) may wait and query again. A wait after a dirty scan can be a real dependency.
5. The [relay](../../crates/vint-gpu/src/host.rs#L11149) merges results, releases each flight and only then advances title-visible completion. [merge_piece and store_runs](../../crates/vint-gpu/src/shadow.rs#L721) preserve intervening CPU writes by storing changed runs. [Texture readback](../../crates/vint-gpu/src/copyback.rs#L1) can instead expose a dedicated buffer to a title reader. Its cost need not appear as a shadow copy-back.

## When a cold chunk can be skipped

The [write snapshot](../../crates/vint-gpu/src/watch.rs#L74) copies the changed pages and their chunk marks under one journal lock. Sampling them separately can hide a write when two views of the same storage refresh in different orders. Each [shadow history](../../crates/vint-gpu/src/shadow/cold_skip.rs#L57) advances independently. A chunk contains 32 pages of 64 KiB. Only an unchanged **whole** chunk covered by the request is eligible. A partial edge, a new write or missing history still requires page checks. Compare two overlapping copies against a full page walk, including a dirty run ending exactly where a chunk is skipped.

## Native ownership experiment

`VINT_NATIVE_OWNER=1` enables the first [H1](../superpowers/plans/2026-12-27-native-runtime.md#L43) path. It defaults off. A [registered mirror](../../crates/vint-gpu/src/shadow.rs) of at least 128 KiB in a [committed, non-remappable heap](../../crates/vint-gpu/src/regions.rs) keeps a single [proof of complete pages](../../crates/vint-gpu/src/bufobj/native_owner.rs) per allocation. The first ordinary refresh records its write-watch generation. Partially covered boundary pages are excluded unless the refresh includes every byte of that page in the mirror.

For a contained read the [submission journal](../../crates/vint-gpu/src/watch.rs) must have sampled the whole request. Every intersecting 2 MiB chunk must have a last write no newer than the proof, including writes observed through another alias. This avoids allocating a journal page snapshot and scanning the pages again. A write elsewhere in a boundary chunk can cause an unnecessary fallback. Exact reads, final-range updates and GPU write declarations invalidate the proof. Pending writes, failed tracking, missing coverage or a new allocation use ordinary coherence. The allocation's existing submission holds, queue waits, upload and readback work remain in force. The proof holds no resource reference and dies with that mirror.

The second path covers the existing 128 KiB to 4 MiB [CPU-owned upload class](copy.md) with console-page upload spans. Under the journal lock, test every intersecting chunk against that copy's last published upload generation. When all are unchanged, the [lock-close sample](../../crates/vint-gpu/src/watch.rs#L447) computes the first and last dirty 64 KiB pages while it publishes the fresh kernel writes for other readers. This skips the second search through historical page entries. A missing generation, a write already consumed by an alias or a dirty neighbour requires the ordinary bounds search or full upload. The existing overlap rejection, clipping, minimum transfer, staging, fencing and generation publication stay intact. The 4 KiB mode stays on its existing path.

`native owner upload bounds` reports direct and ordinary decisions for successful console-page samples. Neither counter includes failed kernel calls. The shutdown line `native owner mirror refreshes` counts successful skips, bytes covered by those requests and failed attempts for eligible mirrors. Covered bytes measure scan coverage. They cannot establish fewer transferred bytes or a frame-time gain. Compare the same 4K walk with and without this switch while holding lighting, caching and frame generation fixed. Check queue waits, rechecks, bytes staged and time to first consumption before considering a broader class.

Run the [device replay](../../crates/vint-gpu/src/host/native_owner.rs) in a fresh process. It verifies unchanged, dirty, reset by alias and clipped upload spans. It uses private write-watch memory, two aliases, CPU edits across a page edge, GPU writes and copy-back, fenced graphics and compute readbacks and repeated allocation at the same title address. It does not simulate device loss or a streaming pressure event.

```powershell
$env:VINT_NATIVE_OWNER = "1"
$env:VINT_ONE_QUEUE = "0"
$env:VINT_UPLOAD_SPANS = "1"
cargo test --locked --profile iterate -p vint-gpu --lib --features bench -- native_owner --include-ignored --test-threads=1
```

The separate [constant buffer cache](hybrid.md#constant-buffer-cache) shares matching deferred fills within one list. It preserves the original read phase and never retains a previous list's constant contents. It does not require native buffer reuse.

## Graphics heap and staging

[Heap events](../../crates/vint-gpu/src/heapfeed.rs#L631) announce written ranges. With staging they are copied into upload memory for a subsequent send. [Arena reuse](../../crates/vint-gpu/src/staging.rs#L1) depends on the last consuming submission finishing. The launcher [requests direct feed](../../launcher/LaunchPlan.cs) alongside shader settings. The [runtime switch](../../crates/vint-gpu/src/heapfeed.rs#L1965) defaults off without that request, needs GPU upload heap support and can fall back. Verify the [actual allocation message](../../crates/vint-gpu/src/heapfeed.rs#L2135) and [write path](../../crates/vint-gpu/src/heapfeed.rs#L2142). This affects the fed heap only.

Upload arenas in system memory that a burst leaves behind go back to the host once they have been idle for as long as an empty heap is kept. [Staging](../../crates/vint-gpu/src/staging.rs) never releases the current arena, one with a waiting piece or one the card has not finished with. [The idle pass](../../crates/vint-gpu/src/heaps.rs) covers the buffer uploads and the fed heap. Arenas in the card's memory have their own cap and stay. Two scored indoor walks per build on 29 December 2026 ended with a mean 9.03 GB of private memory in use against 9.15 GB before the cleanup that added this. That covers every change in the cleanup and is within reach of run variation, so it does not isolate this pass.

Test `VINT_FEED_DIRECT=1` versus `0` with the shader options held fixed. Compare caller time, upload traffic, copy waits and time to the first consuming draw. Lower queued bytes with higher caller time may just move the bottleneck. Use `VINT_HEAP_CHECK=1` in a separate [diagnostic run](../../crates/vint-gpu/src/heapfeed.rs#L265) where applicable.

[Partial buffer uploads](copy.md) can reduce writes into those arenas for [CPU-owned buffer objects](../../crates/vint-gpu/src/bufobj.rs#L222) with `VINT_UPLOAD_SPANS=1`. Keep the title memory authoritative. A successful [kernel observation](../../crates/vint-gpu/src/watch.rs) belongs to a particular card copy. Rechecking the shared journal preserves observations across overlapping readers. Partial sends end permanently before [the directory exposes its address](../../crates/vint-gpu/src/memory.rs#L366) or when the object leaves its read-only class. Submitted crops must refer to the exact bytes captured in the same send lock as the update, including closes observed during an open lock.

## Regression cases for memory changes

- Two aliases of the same range see a CPU write after one queried it. Repeat across a page boundary and a remap.
- Two flights write overlapping bytes. Landing one must leave the other protected. Intersect with a CPU edit in a gap and compare the final bytes.
- Read a result immediately after its title fence. Verify the readback, descriptor lifetime and resource reuse with at least two frames in flight.
- Keep the conservative path when producer identity or alias coverage is unknown. Test a narrower dependency against the original output before considering removal of a wait.

See [queue dependencies](queues.md) for wait reasons and [counter definitions](capture.md) for coverage limits.

## Reusing completed texture loads

`VINT_MIP_REUSE=1` enables a [second lookup](../../crates/vint-gpu/src/mips.rs#L2768) for a streamed texture that missed the cache when its change opened. Another handle may have finished the same level set by the time the last read lands or this change reaches the front of its queue. Only a completed store entry with the same content path hash, index, first level and complete description qualifies. CPU-readable and unnamed textures, failed host allocations and `VINT_KEPT_CHECK` verification bypass reuse. The existing publication and release paths preserve held references. Already queued copies keep their original resources.

The [acquisition](../../crates/vint-gpu/src/mips.rs#L2722) removes a revived texture from the cold list and charges the new owner once. A late hit remains one initial miss in the ordinary counters. Bench logs report powers of two separately before detiling and at publication. The [lifetime tests](../../crates/vint-gpu/src/mips.rs#L4187) exercise cancellation, retained bytes and mismatched keys. For upload buffer lifetime see [partial uploads](copy.md).

## Shared render memory

On the [16 GB launcher setting](launcher.md) the [alias pool](../../crates/vint-gpu/src/poolheap.rs) allows two allocations to overlap only when the title maps a physical page into both resources. Neither transitive neighbours nor non-overlapping passes alone qualify. Resource lifetimes, placement generations, heap tiers, alignment and fallback to committed allocations remain in force. The [first-fit search](../../crates/vint-gpu/src/poolheap/packing.rs#L20) visits spans by start offset. Each conflict rules out candidates until its end. This finds the original lowest aligned offset in a single scan. Tests compare the offsets with exhaustive search across 1,024 sharing graphs.

`VINT_ALIAS_PACK` tried other packing orders. It was removed on 28 December 2026 because it saved 11.6 MiB on one early layout and nothing on the later ones in the [indoor trial](indoor.md). First fit is the only planner.
