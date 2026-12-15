---
id: "memory"
title: "Which copy owns the bytes?"
kind: "source"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["uma","shadow","gpu-upload","write-watch","coherent","copyback","readback","aliasing"]
symbols: ["Shadow::update","ask_once","gpu_writes","merge_piece","store_runs","plan_card_order","direct_wanted"]
---

# Which copy owns the bytes?

A title GPU address can also be a CPU address. Identify the actual backing and the next reader before attributing a delay to memory. One address can be covered by multiple host objects. A mapped upload heap still involves data movement.

## Follow a buffer range

1. [Shadow](../../crates/vint-gpu/src/shadow.rs#L1) associates a title range with host storage. [Raw address translation](../../crates/vint-gpu/src/memory.rs#L1) points shaders into the same copies, including windows outside ordinary buffers. Inspect the buffer identity, title interval, offset and backing, not just the resource handle.
2. [Write tracking](../../crates/vint-gpu/src/watch.rs#L1) journals 4 KiB write-watch pages so overlapping copies see changes even after a query clears kernel state. Section views instead use first-write protection on 64 KiB blocks. [Remapping](../../crates/vint-gpu/src/watch.rs#L1513) invalidates old assumptions. Check guard faults, query cost and remap waits separately.
3. [AskOnce](../../crates/vint-gpu/src/host.rs#L11778) spans refreshes per shadow and includes sources of planned GPU work. [ask_once](../../crates/vint-gpu/src/watch.rs#L218) batches queries. [Shadow::update](../../crates/vint-gpu/src/shadow.rs#L3171) refreshes ranges. [Cold skipping](../../crates/vint-gpu/src/shadow/cold_skip.rs#L29) defaults on. If this stage is hot compare `VINT_COLD_SKIP=0` with default in separate processes. Measure bytes requested, span covered, pages examined, dirty bytes and time. Sparse spans can be expensive even with little copied.
4. [GPU write declarations](../../crates/vint-gpu/src/shadow.rs#L2529) keep overlapping in-flight ranges closed. [plan_card_order](../../crates/vint-gpu/src/host.rs#L5968) can arrange on-card copies, including [aliased refreshes](../../crates/vint-gpu/src/host.rs#L5815). When a source changes, [recheck and stale handling](../../crates/vint-gpu/src/host.rs#L11836) may wait and query again. A wait after a dirty scan can be a real dependency.
5. The [relay](../../crates/vint-gpu/src/host.rs#L10641) merges results, releases each flight and only then advances title-visible completion. [merge_piece and store_runs](../../crates/vint-gpu/src/shadow.rs#L716) preserve intervening CPU writes by storing changed runs. [Texture readback](../../crates/vint-gpu/src/copyback.rs#L1) can instead expose a dedicated buffer to a title reader. Its cost need not appear as a shadow copy-back.

## When a cold chunk can be skipped

The [write snapshot](../../crates/vint-gpu/src/watch.rs#L74) copies the changed pages and their chunk marks under one journal lock. Sampling them separately can hide a write when two views of the same storage refresh in different orders. Each [shadow history](../../crates/vint-gpu/src/shadow/cold_skip.rs#L57) advances independently. A chunk contains 32 pages of 64 KiB. Only an unchanged **whole** chunk covered by the request is eligible. A partial edge, a new write or missing history still requires page checks. Compare two overlapping copies against a full page walk, including a dirty run ending exactly where a chunk is skipped.

## Graphics heap and staging

[Heap events](../../crates/vint-gpu/src/heapfeed.rs#L625) announce written ranges. With staging they are copied into upload memory for a subsequent send. [Arena reuse](../../crates/vint-gpu/src/staging.rs#L1) depends on the last consuming submission finishing. The launcher [requests direct feed](../../release/vint.ps1#L621) alongside shader settings. The [runtime switch](../../crates/vint-gpu/src/heapfeed.rs#L1959) defaults off without that request, needs GPU upload heap support and can fall back. Verify the [actual allocation message](../../crates/vint-gpu/src/heapfeed.rs#L2129) and [write path](../../crates/vint-gpu/src/heapfeed.rs#L2136). This affects the fed heap only.

Test `VINT_FEED_DIRECT=1` versus `0` with the shader options held fixed. Compare caller time, upload traffic, copy waits and time to the first consuming draw. Lower queued bytes with higher caller time may just move the bottleneck. Use `VINT_HEAP_CHECK=1` in a separate [diagnostic run](../../crates/vint-gpu/src/heapfeed.rs#L265) where applicable.

## Regression cases for memory changes

- Two aliases of the same range see a CPU write after one queried it. Repeat across a page boundary and a remap.
- Two flights write overlapping bytes. Landing one must leave the other protected. Intersect with a CPU edit in a gap and compare the final bytes.
- Read a result immediately after its title fence. Verify the readback, descriptor lifetime and resource reuse with at least two frames in flight.
- Keep the conservative path when producer identity or alias coverage is unknown. Test a narrower dependency against the original output before considering removal of a wait.

See [queue dependencies](queues.md) for wait reasons and [counter definitions](capture.md) for coverage limits.
