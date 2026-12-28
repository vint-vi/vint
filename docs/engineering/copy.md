---
id: "copy"
title: "Copy queue timestamps and per-frame render checks"
kind: "runbook"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["gpu","copy","fence","upload","profile","render","quality","flight","vint"]
symbols: ["VINT_COPY_TIMESTAMPS","VINT_RENDER_AUDIT","Host::probe_batch","Host::behind_copies","Host::copies_behind_queues","audit_drop","copy_profile","VINT_LOCAL_UPLOAD_MIB","VINT_GRAPHICS_UPLOAD_KIB","VINT_GRAPHICS_PIECES_KIB","copy_route_device_replay","VINT_UPLOAD_PROFILE","VINT_UPLOAD_SPANS","VINT_UPLOAD_RECLAIM","VINT_UPLOAD_MATCH","upload_changes","upload_watch","VINT_PIECES_SHARED_GRAPHICS","VINT_PIECES_COPY_CPU_WAIT","shared_piece_queue_replay","shared_piece_uav_replay","submit_runs"]
---

# Copy queue timestamps and per-frame render checks

The [GPU profile](gpupasses.md) groups gaps between graphics lists using the next send's wait mask. A copy-only mask can include scheduling, unmarked work and delays after the copy queue finishes. Use this probe to locate time within each such gap. Use the [producer trace](producers.md) for the period before a send.

## Reading cold-skip results

Compare `VINT_COLD_SKIP=0` with the default in separate processes. The switch affects the [shadow journal scan](memory.md) for a 2 MiB chunk. It leaves copy queue routing independent. Keep the routing, source ranges and cache history fixed. Check the copied bytes and both overlapping readers as well as the page count.

## Collection

In a private bench flight, enable `VINT_CARD_TIMES=1`, `VINT_CARD_CLOCK=1`, `VINT_GPU_PROFILE=1`, `VINT_RENDER_AUDIT=1` and `VINT_COPY_TIMESTAMPS=1`. Use a control with only the last flag off. Keep all GPU marks and these two VINT flags off for scored FPS comparisons. Use the same warm driver checks, isolated saves and workload for both arms. See [capture settings](capture.md).

The [copy probe](../../crates/vint-gpu/src/host/copy_probe.rs#L156) checks device support and logs a warning on failure. It adds two timestamps and one resolve to each [copy list](../../crates/vint-gpu/src/host.rs#L8695). It uses a separate heap and mapped readback ring. Read a pair only after the existing [copy queue signal](../../crates/vint-gpu/src/host.rs#L9045) covering its list has completed. No extra queue wait or signal is issued by the probe. A pair is never reused while in flight. Loss invalidates a capture. A missing timestamp capability or no copy traffic leaves no measurements. The extra query commands and resolves can change scheduling and list time.

Run `python -B tools/gpu_profile.py <folder>` and `python -B tools/copy_profile.py <folder>`. The [reader](../../tools/copy_profile.py) expects a complete single lap with pre-roll and post-roll. Check profile loss, calibration p99, sends, completion coverage, device health and excessive inversions. Reconcile the sum of the split copy gaps against the graphics queue's copy-only gap total.

## Optional Z rows

The [profile writer](../../crates/vint-gpu/src/gpu_profile.rs#L291) appends these records to the same TSV. Values are integers. Times ending in µs use the CPU wall clock. Calibrate timestamps on each GPU queue independently.

| Type | Fields after the subtype |
|---|---|
| K | Copy tick, ticks per second, CPU time before and after sampling in µs |
| T | Batch ID, enclosing submission, next copy fence value, list count, CPU time immediately before submission in µs |
| D | Batch ID, list index, copy fence value, class mask, range count, bytes, start and end copy ticks |
| V | CPU time in µs, frame, render width and height, upscale width and height, generated count setting, title reset flag |
| E | CPU time in µs, frame, missed command class, base pipeline state, high and low halves of the pipeline key |

The D class bits are 1 for fed heap, 2 for object, 4 for taken buffer and 8 for pieces. Counts refer to ranges after overlap pruning and before adjacent copies merge. More than one batch can precede a signal. The reverse-wait grouping uses the [host queue signals](../../crates/vint-gpu/src/host.rs#L11786) observed between successive groups of packets. This associates queue operations by time. It does not identify which resource was read.

The copy interval starts at the later of the previous graphics list end and the next send sample. The split includes earlier outstanding copies before the target fence's first marked list (`prior`), uncovered time before that first mark (`before`), the union of the target lists (`marked`), holes between them (`between`) and time after the final mark (`after`). The final mark precedes the resolve and signal. Relative clock error matters at short durations. Timestamp coverage measures elapsed intervals, including possible stalls. Cross-check CPU fence observations and independent queue activity before inferring a critical dependency.

## Rendering audit

A [successful FSR evaluation](../../crates/vint-gpu/src/fsr.rs#L706) records the dimensions actually dispatched. Compare evaluations, unique frame IDs and presents using the same wall-time interval. They have different boundaries. Check the runtime version, frame generation configuration and swap chain separately.

The [miss record](../../crates/vint-gpu/src/pipeline.rs#L755) samples the [base pipeline state](../../crates/vint-gpu/src/pipeline/make.rs#L376) without requesting compilation. States 0 through 5 mean null, ready, unresolved, refused, translation failed and intentionally left out. Kinds 0 through 6 cover skipped dispatch, builder dispatch, missing dispatch pipeline, failed dispatch binding, mesh, direct and indexed draws. Kind 8 covers invalid indirect arguments or signature. For indirect execution add 16 to the PC argument kind. The state can change between the miss and the observation. A ready base does not guarantee a ready variant, valid resources or a matching signature. Compare with aggregate drop counters and startup exclusions. The audit alone cannot establish pixel parity.

## RX 9070 XT flight measurements

In `pre3copytimed`, 20,175 graphics gaps had only a copy wait recorded after the send. All had complete list timestamps. Clock p99 residuals were 10.0 µs on copy and 13.25 µs on graphics. No final copy mark was more than 50 µs after the next graphics start. The 2,836-present flight showed 5.497 ms of copy-associated gaps per present.

| Part of the graphics gap | ms per present |
|---|---:|
| Before the first copy timestamp | 1.907 |
| Inside marked copy lists | 2.353 |
| Between lists covered by the same signal | 0.058 |
| After the last copy timestamp | 1.179 |
| Earlier outstanding list overlap before first mark | 0.000 |

Across all execution, the copy marks covered about 2.56 ms per present. Lists containing both objects and taken buffers averaged 20.66 MB and 1.67 ms, pieces averaged 5.68 MB and 0.65 ms and object-only lists averaged 2.86 MB and 0.24 ms. The adjacent graphics scopes included start of draws (1.32 ms of gaps), replayed waits (1.04 ms) and lighting (0.66 ms). A particular next scope does not prove that it consumes every byte covered by the fence.

For fences covering only objects or taken buffers up to 2 MiB, 1.032 ms of gaps contained 0.120 ms of marked copies. For pieces alone at that size, 0.489 ms contained 0.050 ms of marked copies. These sizes are after overlap pruning. The second run, `pre3basetimed`, had the same flags with copy probes off. It showed 5.374 ms of copy gaps over 2,856 presents. Both trials include card marks and the render audit.

All 2,836 and 2,857 FSR calls in the two wall-time windows used 1712×960 → 2560×1440, generation count 0. Some calls shared the current title frame number. The first run missed 110 commands on 9 frames (14 pipeline keys), the second 13 on 6 (10 keys). All base states were unresolved. Neither run is a fidelity reference. The eight-millisecond budget can drop a draw while its pipeline is being made. Separately test the [wait policy](../../crates/vint-gpu/src/pipeline/make.rs#L688) with `VINT_PIPELINE_SMOOTH=0`, no explicit wait budget and the watchdog active. Keep the 69 compute keys and 3,635-entry used history fixed. For a second test, extend only drawn and hot membership using 320 additional keys from 41 earlier complete flights. All observed misses from these two traces are represented. Only [eligible graphics pipelines](../../crates/vint-gpu/src/pipeline/make.rs#L237) use that residency change. The existing low-commit guard and cap still apply. This is a trained history. Check independent runs for unseen draws.

## Experimental small uploads

Both [limits](../../crates/vint-gpu/src/host/copy_route.rs#L18) default to zero. With `VINT_COPY_ON_GRAPHICS=0`, set `VINT_GRAPHICS_UPLOAD_KIB=2048` to test small object and taken batches. Independently, `VINT_GRAPHICS_PIECES_KIB` controls geometry pieces. Reject a whole batch if empty, over budget, mixed between pieces and other classes, or behind unsignalled copy work. The predicate uses the original size before pruning. It never splits a batch. The fed heap has a separate send path. Invalid limits disable the corresponding route.

The [hybrid send](../../crates/vint-gpu/src/host.rs#L8997) first orders graphics behind previous copy signals. It then uses the [existing graphics upload path](../../crates/vint-gpu/src/host.rs#L8530) and its compute dependencies, leaving sparse mappings and later reverse waits intact. A Z U record reports CPU time in µs, submission number, class mask, range count and original bytes for each diverted batch. Compare copy gaps, extra graphics-list cost, idle time and complete timing-off flights. Disable both limits and restart to roll back.

## 2 MiB object routing result

Run 4 used the [strict, trained flight preset](lighting.md) and a warm driver. Diverting small object batches reduced the copy category from 5.396 to 4.378 ms per present. The diverted graphics lists took 0.118 ms. Mean card idle stayed at 8.06 ms. The trial included a 1,155 ms frame with 1,124 ms before the next send. This was a different bottleneck from the copy queue.

Runs 5 and 6 used the same release bench executable (SHA256 prefix `3bc98938b9eb5dc2`) in both orders. GPU pass timestamps and render auditing were off. Each row covers one 4.7 km, 45 m/s flight and includes all long frames. All four had zero flagged submissions. Count every draw even where workload varies.

| Order | Route | FPS | p95 ms | p99 ms | Maximum ms | Mean idle ms | Draws per row frame |
|---|---|---:|---:|---:|---:|---:|---:|
| 5A | Copy | 28.712 | 47.886 | 56.745 | 84.315 | 6.534 | 6,426 |
| 5B | Graphics up to 2 MiB | 28.024 | 48.947 | 57.681 | 147.574 | 7.326 | 6,696 |
| 6B | Graphics up to 2 MiB | 28.244 | 50.406 | 58.923 | 84.321 | 7.229 | 6,473 |
| 6A | Copy | 27.705 | 51.492 | 61.641 | 119.315 | 7.082 | 6,895 |

The two paired FPS changes were −0.688 and +0.539. Both trials increased idle time. In comparable distance sectors, the graphics route won 7/17 and 6/12. The medians of matched sector frame-time changes were +0.390 and +0.026 ms. There is no consistent throughput gain. Leave both switches off. Read-only ADLX samples over the flights averaged 76.5–78.0% whole-device utilisation, 2.80–2.84 GHz graphics clock and 130–133 W board power. These samples do not identify the process or the limiting GPU unit.

## GPU-local staging experiment

`VINT_LOCAL_UPLOAD_MIB=128` asks for up to eight 16 MiB [arenas](../../crates/vint-gpu/src/staging.rs#L34) shared across staging users. The [allocator](../../crates/vint-gpu/src/staging/local.rs#L28) requires GPU upload heap support and room for a whole arena plus 1 GiB under the local memory budget when growing. It falls back to ordinary upload memory. Standalone large allocations retain the old path. The cap defaults to zero and values above 512 disable it. Only the staging source changes. All destination copies, transitions and lifetime fences remain. [AMD's GPU upload heap guidance](https://gpuopen.com/learn/using-d3d12-heap-type-gpu-upload/) explains the trade between PCIe writes, write combining and device memory pressure.

Run the [device replay](../../crates/vint-gpu/src/host/copy_route.rs#L131) in a fresh process for each setting with `VINT_COPY_ON_GRAPHICS=0` and a private cache. Use `cargo test --locked --offline -p vint-gpu --lib --features bench -- copy_route_device_replay --ignored --nocapture --test-threads=1`. On the RX 9070 XT, system and local staging each passed with routing off and with both limits set to 2048. Each test verified 67,108,864 bytes across 16 snapshots, reporting 32 copy signals with routing off or 16 with routing on. This validates synthetic bytes and ordering for the tested workload. Flight stability and full render comparisons are separate requirements.

## Owned upload measurements

Two marked release flights on `cfbb8e36eb94e60a…` used the same 2560×1440 Quality mode. `pre7hottimed` staged 23.59 MB in 84 writes per present for 3.60 ms of CPU time. `pre7local128timed` allocated 96 MiB locally. All 23.89 MB across 84 writes per present went through those arenas in 3.66 ms. Copy-only gaps changed from 5.253 to 3.622 ms, pre-send gaps from 6.556 to 7.461 ms and the independent idle counter from 6.953 to 7.802 ms. Neither flight reported missed submissions. GPU pass marks were on in both.

For per-write attribution, enable `VINT_UPLOAD_PROFILE=1` in addition to `VINT_RENDER_AUDIT=1` and the GPU trace. [Z O records](../../crates/vint-gpu/src/shadow.rs#L4465) contain completion time in µs, thread, elapsed ns, bytes, heap location, read classification, object flags and upload reason. Z A counts are attributed when the batch is taken. [Acquisition timers](../../crates/vint-gpu/src/shadow.rs#L4356) produce Z W rows with time, submission number and three pairs of count and elapsed ns. These cover first use while holding the map, later writes and the submitter. [Read the report](../../tools/copy_profile.py) for overlap with the pre-send window. Acquisition includes the uncontended cost. The write time includes the source read, destination write and bookkeeping inside the timed scope.

Use `VINT_UPLOAD_PROFILE=2` to add [4 KiB page comparisons](../../crates/vint-gpu/src/shadow/span.rs) for 128 KiB through 4 MiB CPU-written objects. The diagnostic keeps up to 128 MiB of previous bytes in ordinary memory, keyed by weak copy identity. With just the diagnostic enabled it compares the same bytes that it writes and uploads the full contents. It never reads the mapped write-combined destination. Z B holds completion µs, length, previous-sample hit, changed bytes rounded to pages, enclosing span bytes and disjoint regions. The final page is clipped. A miss charges the entire copy. `changed_per_present` includes totals and a breakdown by size. Keep this extra CPU work out of timing comparisons.

During the [25 December guided indoor control](indoor.md), 527 presents averaged 80.734 writes and 24,717,979 bytes per present on local upload heaps, zero on system upload heaps. Large CPU-owned objects were the largest source. The timing of these writes overlaps other work. This placement result covers only the owned staging path.

### Exact partial buffer uploads

`VINT_UPLOAD_SPANS=1` enables an experiment for 128 KiB to 4 MiB [uploaded buffer objects](../../crates/vint-gpu/src/bufobj.rs#L222). First use sends the full object. GPU-written, taken and readback buffers use the old path. Once the object is [published to the address directory](../../crates/vint-gpu/src/memory.rs#L366) or leaves its class, never trim it again. Neither the title address nor a hash establishes identity.

Each eligible card copy keeps a generation. Under the [existing send lock](../../crates/vint-gpu/src/shadow.rs#L4465), take a fresh [write-watch sample](../../crates/vint-gpu/src/watch.rs) from one committed heap. Use [GetWriteWatch with reset](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-getwritewatch) in the same call. Publish all dirty pages to the shared journal, including edges, so clearing kernel bits cannot hide writes from another copy. A busy journal, a submission snapshot covering any part of the range, an unknown heap or a failed sample forces a full upload and clears this copy’s generation. Never wait for the journal from the send lock. No view protection or remap is involved.

Stage a single clipped range from the first to the last 64 KiB page dirtied since this copy’s previous observation. Read only that range into the front of the reserved upload piece. Send at least 4 KiB even when unchanged to retain the queue and fence path. If the partial read fails, retry the whole object, retain the all-zero fallback and invalidate the generation. This can transfer more than the 4 KiB comparisons suggest when a store repeats an existing value.

With `VINT_UPLOAD_PROFILE=2` and spans on, or in a diagnostics build with spans on, independently read and compare complete CPU images. Check both omitted ranges byte for byte, including unaligned edges. A mismatch forces a full copy, invalidates the generation and issues a warning once. Missing history also sends the full object. Ordinary journal-only uploads have no history buffer. The optional large rewrite comparison below uses a separate, smaller limit. Bench Z Q records completion µs, logical, proposed and staged bytes, successful kernel sample, prior generation present, missed change and successful CPU read. The [reader](../../tools/copy_profile.py) pairs them with Z B by time and length and reports total misses and failures alongside per-present traffic.

Submission retains the original requested lengths for [queue selection](../../crates/vint-gpu/src/host/copy_route.rs#L50). It uses the transferred ranges for overlap pruning and physical byte counts. Open-lock submissions and successive updates share the same ordering. The default reserves full pieces and retires them with the same submission. Logical object counters and diagnostic hashes cover the entire object. Z A, Z O and Z U report the bytes staged or requested from the GPU after trimming, before overlap pruning. Z B reports logical lengths and comparison results. With the experiment off, the extra sampling of `VINT_UPLOAD_PROFILE=2` alone leaves all transfers intact.

The optional [4 KiB kernel bounds](../../crates/vint-gpu/src/watch.rs#L447) (`VINT_UPLOAD_SPANS=2`) narrow the fresh kernel sample. Prior journal writes still count at 64 KiB. With `VINT_UPLOAD_RECLAIM=1`, [staging](../../crates/vint-gpu/src/staging.rs#L237) returns the unused aligned tail of the most recent reservation after the partial read or its full fallback finishes. The original prefix remains live until the same fence. Large standalone allocations and stale cuts cannot return space. Cumulative returned bytes measure reservation reuse opportunities. They do not measure physical VRAM saved.

Where the journal still requests a whole tracked 1–4 MiB CPU object, `VINT_UPLOAD_MATCH=1` [compares the previous complete write](../../crates/vint-gpu/src/shadow/span.rs#L79) in ordinary CPU memory. It checks both edges on 4 KiB boundaries and stages one nonempty span. An identical rewrite keeps the first page and the original fence. No GPU upload mapping is read. An initial write, lost tracking, partial interval or failed read invalidates the saved image. The cache holds weak references to copy identities and at most 32 MiB of images plus a reusable 4 MiB scratch buffer. At capacity new identities use the ordinary path. Use level 1 profiling for actual transfers. Level 2 retains its separate full-image oracle and bypasses this experiment. The bench counter reports cumulative bytes removed from the journal proposals before pruning.

Use the [copy replay](../../crates/vint-gpu/src/host/copy_route.rs#L149) with the experiment enabled under the default, 2048 KiB and disabled graphics routing thresholds. Compare against CPU snapshots through the last fence. The 2048 KiB case checks that shrinking part of a 4 MiB object does not move it to the other queue.

On 25 December, both the image-comparison prototype and the later real kernel write-watch replay ran on the RX 9070 XT. All four configurations per version with partial uploads enabled matched 83,886,080 bytes across 20 snapshots per process. Local staging with 16384/0 and 2048/2048 KiB graphics limits for objects/pieces gave 20 copy signals apiece. System staging gave 20 with 16384/0 and 36 with 0/0. The replay checked the resource heap type and exact signal counts. It included an unchanged update, three overlapping closes before one submission and a final-byte write. This verifies the synthetic workloads only.

## Paired flights with GPU timing off

The same `cfbb8e36eb94e60a…` binary ran control, local upload and mesh prewarm, then the reverse order. Each lap used strict waits, eight recording workers, trained hot keys, adaptive residency and 1440p FSR 4 Quality. The pre8 control and local pair had 28.187 and 28.099 FPS, with p99 frame times of 58.06 and 61.93 ms. The pre9 control and local pair had 27.859 and 27.958 FPS, p99 59.56 and 57.60 ms. No flagged submission buckets on these six laps. Whole-lap FPS includes hitches. Both local runs showed **more** idle time, by 0.898 and 0.707 ms per present. ADLX graphics clocks also averaged 62 and 89 MHz lower. The opposite FPS deltas and lack of evidence for less idle time favour keeping the original staging source.

A separate synthetic test with rotating 256 KiB transfers measured about 21 GB/s to system upload heaps and 10–11 GB/s to GPU-local upload heaps. It checked the data after GPU copy and tested the regular copy and vector and streaming store alternatives. Neither sample included title memory contention or scheduling. Time the real source reads, lock spans and their overlap with a late submission before changing copy instructions.

The idle deltas above use equal weights per telemetry row. Rechecking the six timing-off flights with complete one-second intervals weighted by estimated frames per interval gives 6.718 and 6.807 ms idle per present in the controls. Local staging increases it by 0.726 and 0.799 ms. Recorded mesh variants change it by −0.417 and +0.201 ms. See the [event-level cross-check](producers.md). Directly timed frame intervals and the staging decision are unchanged.

## Shared geometry and overlapping uploads

[Copy recording](../../crates/vint-gpu/src/host.rs) groups uploads into disjoint destination runs. [Submission](../../crates/vint-gpu/src/host/copy_route.rs) sends each run in its own ExecuteCommandLists call when later writes may overlap earlier ones. Independent writes remain grouped. The existing batch signal, one probe submission, timestamps and retirement account for the whole batch. The debug replay with the graphics upload limit at 0 and 16384 KiB compared 80 MiB across twenty snapshots per route, using 36 and 20 copy signals respectively.

Independent issue on a 4K debug startup with the optional lighting passes disabled, release bench `6e4e0a20fde30d0b` at the revision above. With `VINT_D3D12_DEBUG=1` and `VINT_NAME_OBJECTS=1`, the layer reported 13 messages of ID 1047. Each named a shared 256 MiB geometry buffer, still referenced by graphics writes when the copy queue submitted another write. `VINT_PIECES_COPY_CPU_WAIT=1` removed the messages during the equivalent startup. Both debug runs failed to establish a stable starting pose and provide no FPS evidence. A CPU stall can obscure a race. It also changes what the debugger sees.

The diagnostic `VINT_PIECES_SHARED_GRAPHICS=1` routes batches touching shared geometry buffers onto the graphics queue, without changing the size threshold for other pieces. The [sparse replay](../../crates/vint-gpu/src/host/piece_replay.rs) delays a graphics writer with a fence, maps two ranges, submits overlapping uploads and checks queue order, copy signals and all 4,096 final bytes. Run `shared_piece_` with ignored tests enabled, one test thread, both graphics upload thresholds at zero and the debug layer on. In fresh processes with the switch off and on, both the copy and UAV writers passed. A first combined test aborted on its second fixture until its sparse retirement followed the real submission lifetime. Neither offscreen route reproduced ID 1047. Keep the diagnostic off by default pending gameplay evidence.

On a second pair using release bench `b4eed8c1ba205e5c`, use the [4K configuration](indoor.md#28-december-2026-native-history-rejection-wave-rounding-and-constant-packets) with the b13 packet, grouped reads, history rejection, normal blur, early mesh allocation and the usual eight workers. Retain the debug layer, object names, native diagnostics and `VINT_LIGHTING_PROFILE=2`. The [shared graphics route](../../crates/vint-gpu/src/host/copy_route.rs) recorded zero error or corruption messages. The same binary and settings with only the route off recorded 16 instances of ID 1047, including both large shared geometry resources. Neither debug run reached a stable sofa or deck, so this comparison covers loading and early gameplay only. Both save checks passed. The original route remains the default pending broader stability and timing evidence.
