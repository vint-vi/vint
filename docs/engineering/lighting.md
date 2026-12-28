---
id: "lighting"
title: "VINT lighting and copy experiments"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["lighting","gpu","wave64","shadows","synchronization","fsr","quality","profiling","throughput"]
symbols: ["VINT_CASCADE_WAVE64","VINT_SKIP_UNUSED_COMPUTE_WAIT","CopyOrder","Host::copies_behind_queues","WaveActiveAnyTrue","sync_profile","Host::object_send","VINT_RT_FAST_TRACE"]
---

# VINT lighting and copy experiments

## Performance goal

Reduce sustained software overhead until independent GPU and CPU evidence shows hardware throughput dominates. Keep 2560×1440, FSR 4 Native AA or Quality, no generated frames and full image quality. Never turn a missing draw, shader precision change, altered dependency or incomplete lap into a performance gain. Compare within a single scale. A GPU timer includes software-generated instructions. Core counts, GPU generation and queued time alone cannot establish a hardware ceiling.

## Cascade shadows

The [previous study](gpupasses.md) identified an existing replacement. The [wave64 variant](../../shaders/replace/191ecaed66eea3b1.compute.hlsl#L269) uses four waves of 64. After one group barrier each leader claims a different logical block. A wave broadcast and lane index cover all 256 pixels once, independently of host thread mapping. Both [first vote](../../shaders/replace/191ecaed66eea3b1.compute.hlsl#L3493) and [second vote](../../shaders/replace/191ecaed66eea3b1.compute.hlsl#L6125) run at the top level with the original live and VCC predicate. Pixel math, sample counts, tile addressing and stores are unchanged. A different register allocation or instruction schedule can still affect performance.

Use the stock [build flags](../../apps/vint/build.rs#L193) with the 10.0.28000.0 SDK compiler. The [tests](../../tools/test_cascade_wave.py) cover every block assignment order, lane boundaries, bindings and exchange counts. Set `DXC` to the compiler's full path to include shader compilation. The default is the original shader, with SHA256 `50c7020a59ab9bde88eb0ac50845b41d0b2f34ce672648dc95ac6b3e28915e45`. For the experiment only, copy the complete replacement folder outside the repository and recompile that single program with `-D VINT_CASCADE_WAVE64=1`. Select the copy with `VINT_SHADER_REPLACE` on a wave64-capable device. Verify the active BLAKE3 prefix changes from `4ffff2c9550fc227` to `2cfdf8774105ba1c`. Confirm three group barriers became one and wave votes rose from one to three. Remove the folder override to roll back. Arithmetic tests alone cannot establish image parity.

## Copy queue experiment

The first stock flight counted 24,970 reverse waits per host queue and no timed compute lists. The [compute queue](../../crates/vint-gpu/src/queues.rs#L122) can receive work even with `VINT_ASYNC_COMPUTE=0`. The [opt-in switch](../../crates/vint-gpu/src/host.rs#L2601) `VINT_SKIP_UNUSED_COMPUTE_WAIT=1` therefore tracks actual use.

The [state](../../crates/vint-gpu/src/host/copy_order.rs#L1) belongs to a single host. Under the submission lock, the [reverse wait loop](../../crates/vint-gpu/src/host.rs#L11822) may omit only the never-used compute queue. The first dependency, submission or regular signal on it permanently restores the ordinary path. Retain both queues for CPU wait diagnostics. Preserve graphics, copy visibility, sparse tile and relay ordering. Any future new path sending compute work must mark use before enqueue. Unset and restart for the control. Count reverse events and check for reduced post-send gaps alongside sustained FPS. Removing fence calls can have zero measurable effect on the critical path.

## Lighting measurements

Run `python -B lab/lighting7.py lit1stocktimed lit1nativetimed lit1wavetimed lit2stocktimed` from the parent of the checkout with fresh run numbers. The lab used the [previous GPU profiling executable](gpupasses.md) for both arms to isolate the shader from the rebrand. The comparison retained the same GPU and driver, 69 prewarmed keys, adaptive cache, fast descriptors, 3,635-key history, copied save, noon settle, 45 m/s flight and capture flags. The `lit1nativetimed` diagnostic kept the stock shader. FSR reported maximum render 2560×1440 at Native AA and 1712×960 at Quality, both upscaling to at most 2560×1440. The actual swap chain was 3840×2160 in both cases. The [presenter](../../crates/vint-gpu/src/host.rs#L17531) uses the largest supplied plane dimensions by default. Maximum context sizes do not prove every dispatch's render size.

| Profiled lap | FPS | p95 ms | Lighting ms | Cascade ms | Other lighting compute 39f0 ms | Final gather ms | Gaps ms | Flagged buckets |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Quality stock A | 26.73 | 51.51 | 8.47 | 0.808 | 0.696 | 0.359 | 11.46 | 4/102 |
| Native AA stock | 25.22 | 59.44 | 11.35 | 1.396 | 1.145 | 0.629 | 10.19 | 2/102 |
| Quality wave64 | 27.89 | 50.28 | 8.23 | 0.759 | 0.687 | 0.368 | 10.76 | 3/103 |
| Quality stock B | 27.23 | 52.23 | 8.45 | 0.746 | 0.683 | 0.357 | 10.86 | 6/103 |

The cascade dispatch occurred approximately once per present in all four laps. Its 0.018 ms improvement against the Quality control mean is within the 0.062 ms control spread. It cannot explain the 0.90 FPS difference. Mean draws varied from 6,419 to 6,761 in the controls. Flags indicate dropped draws or indirect misses. The full lighting phase grew by 2.89 ms at native size, of which the three named programs explain about 1.38 ms. Keep the default byte-identical shader and investigate the larger group of lighting programs with resource counters. The wave variant remains a diagnostic build option. No hardware limit or release speedup is established.

## Shadow quality checks

Two separate unscored Quality runs recorded the game's own 1920×1080 previews. Road shadows, foliage, reflections and building outlines appeared in both start views. The character faced different ways and the camera and traffic varied. Ten stationary nearest-time comparisons had median absolute luma difference 22.89 on a 0–255 scale, versus 6.07 and 5.89 between successive captures within each run. Nineteen moving pairs differed by 61.84. These comparisons use file write times with a two-second tolerance, covering only the opening portion of the route. They cannot certify shadow parity. Use the same saved input buffers and a shadow-output comparison before considering any shader change for release.

## Driver cache after the rename

The release bench build of `vint` has SHA256 `0391e7457f5c5a7edbb74a5ae4edc9ecad0e6ab6a6d3e61febe3cbe45e014ddf`. The [driver cache probe](../../crates/vint-gpu/src/pipeline/blobs.rs#L602) averaged 525.8 ms across the first 256 compute pipeline creations from blobs with `vint.exe`. The first launch was stopped before gameplay. In the same isolated directory a byte-identical copy under the legacy name `jaxe.exe` averaged 0.5 ms and reported `cold=false`. Use the same filename for both arms and verify the probe on every launch. Treat driver warmth and Vint's own cache as separate variables. Retaining existing cache directories does not guarantee a warm driver cache. Do not overwrite a user's installation.

## Copy scheduling diagnostics

The diagnostic pair used that byte-identical VINT build at Quality. Both runs logged 69 matched prewarm keys, zero measured compute lists, no lost marks, no missing sends and calibration p99 below 14 µs. A development build check overlapped the first six seconds of the first diagnostic. Reserve FPS comparisons for separate timing-off runs.

| Profiled arm | Presents | Graphics reverse waits | Compute reverse waits | Active ms | Gap ms | Copy ms | Through incomplete ms | Pre-send ms | Mean draws |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Control | 2,911 | 26,043 | 26,043 | 25.03 | 10.75 | 5.41 | 3.27 | 3.45 | 6,778 |
| Skip unused | 2,867 | 26,397 | 0 | 25.14 | 11.19 | 5.47 | 3.28 | 3.82 | 6,171 |

The skipped side averaged nine fewer signal/wait pairs per frame. Neither the measured copy interval nor its portion through a CPU observation of incomplete work shrank. The latter is a visibility bound. These probes cannot distinguish the copy engine from the graphics dependencies ahead of it. Keep the switch off. A useful next copy trace would pair actual packet timestamps with first-consumer ranges and upstream graphics fences. Preserve all data visibility, sparse mapping, alias and readback dependencies.

## Producer readiness after sync

Run `python tools/sync_profile.py <capture-directory>` after the [normal capture checks](gpupasses.md). The [reader](../../tools/sync_profile.py) partitions the interval before a new send sample by clipped CPU stages on that sender. It excludes gaps inside one send and times after the sample. [Tests](../../tools/test_sync_profile.py) cover clock boundaries, overlapping stages, other threads and same-send groups. Adjacent event names refer to the nearest recorded stages, which omit sub-microsecond work. The earlier [sync command](../../crates/vint-gpu/src/host.rs#L12570) must still run.

| After a repeated sync list, ms per frame | Control | Skip unused |
|---|---:|---:|
| Total before next send | 2.190 | 2.224 |
| Before first recorded CPU stage | 1.674 | 1.703 |
| Sweep stage | 0.292 | 0.284 |
| Begin stage | 0.140 | 0.155 |
| Queue stage | 0.076 | 0.074 |
| Same interval grouped by next list being a texture-object upload | 2.184 | 2.220 |

The last row overlaps the others. Nearly all these gaps had the same sending thread on either side. The control showed 1,214 unmarked prefixes with median 3.16 ms and p95 11.01 ms per occurrence. The trial showed 1,177, median 3.25 and p95 11.00. Most unmarked time fell between [queue calls](../../crates/vint-gpu/src/queue.rs#L693) (1.28 and 1.34 ms per frame), followed by the interval between the end of a flight-count check and the next queue stage (0.39 and 0.37). No causal split between producer work and scheduling follows from this alone.

The [video-plane object send](../../crates/vint-gpu/src/host.rs#L9797) runs in Begin. Its [send sample](../../crates/vint-gpu/src/cardzones.rs#L755) occurs at instrumentation close, before list close and execution. GPU marks for those objects averaged 0.17–0.18 ms. The repeated sync mark itself averaged 0.0008 ms. The later [texture submission stage](../../crates/vint-gpu/src/host.rs#L12673) overlapped less than 0.001 ms of these specific pre-send intervals in both runs. Next, timestamp the final list close, first queue entry, held-list release and fence completion on the same frame. Check thread ready versus running time before attributing these gaps to title work.

## Barriers and ray tracing

Global barrier [coalescing](../../crates/vint-gpu/src/barriers.rs#L935) was already enabled. In the two VINT diagnostics 14.5 of 841.5 and 15.4 of 838.3 calls per frame immediately followed another barrier. These counters cover 2,852 and 2,807 frames in complete reporting windows. Barrier marks over the full laps were 1.44 and 1.47 ms, including 0.82 and 0.84 ms in post effects. Check preceding dispatches and scope overlap there before merging anything. Adjacency alone does not imply redundancy.

Phase 78 acceleration structure marks averaged 1.18 and 1.24 ms, about 4.1 stretches per frame. A stretch may contain multiple builds. Both runs used [the existing fast-trace policy](../../crates/vint-gpu/src/rtfast.rs#L8) `VINT_RT_FAST_TRACE=1`. Compare the title's original build flags (`report`) against that policy with identical geometry and include downstream lighting time. Faster builds can make traversal slower.

## Sustained FPS at Quality

The VINT timing-off tests hold the warm executable, flight, 35 s settle, 45 m/s, 3 m height, full detail, adaptive caching and prewarm history fixed. The GPU profile and card marks were off. Frame intervals, performance logs and the queue clock remained on. The run order was skip, control, wave. The two experiments are mutually exclusive. Only one of 86 replacement binaries differed for the wave test, SHA256 `bb8dacd2876a27186ce04efe4ad9881ae78f016878d757210579ab14ae003295`. Treat these as single-pair screening runs with changing traffic, atmosphere, draw counts and driver state. Use the [acceptance protocol](plan.md) before adopting any change.

Skip versus control was +0.18 FPS overall. In 20 equal-distance sectors, reject any sector touched by a frame of at least 100 ms, flagged for dropped draws or indirect misses, or with mean draws differing by more than 15% relative to the smaller count. Of 12 eligible sectors, six were faster and six slower. The median paired change in mean interval was −0.018 ms and in p95 was +1.43 ms. The independent idle clock rose from 3.77 to 3.88 ms. There is no evidence of a reliable gain.

**Frame tails.** For the 146 slowest control frames, mean texture submission was 12.16 ms against 3.24 ms elsewhere. With the wait change it was 11.37 ms in the slowest 147 against 3.18 ms elsewhere. On the worst skip frame, 42.57 of 92.38 ms coincided with texture work. On the worst control frame, only 4.84 of 193.35 ms did. The slowest 5% group is selected by total frame interval, so this comparison shows association. Texture stages overlap GPU work and cannot be subtracted from the frame wholesale.

| Timing off | Frames | FPS | Mean ms | p50 ms | p95 ms | p99 ms | Worst ms | Draws | Flagged buckets |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Skip unused compute wait | 2,940 | 28.16 | 35.52 | 34.41 | 49.72 | 60.43 | 92.38 | 6,596 | 2/102 |
| Stock control | 2,921 | 27.97 | 35.75 | 34.35 | 50.14 | 60.32 | 193.35 | 6,665 | 4/103 |
| Wave64 cascade | 2,910 | 27.86 | 35.89 | 34.62 | 49.93 | 60.71 | 101.09 | 6,692 | 6/103 |

The wave64 shader won three of six eligible sectors, with median paired mean interval +0.70 ms. Neither candidate warrants enabling. No full lap had a respawn or frame lasting one second. Draw anomalies remain. A single flight per timing-off arm cannot rule out rare hitches or establish image parity. Do not infer hardware saturation from the measured active fraction.

## Evidence and next work

All five VINT flights reported warm driver probes of 0.3–0.5 ms. Reproduce the scoring from the parent workspace with `python -B lab/queue_score7.py order2basetimed order2skiptimed order2skipclean order2baseclean order2waveclean`. The private `lab/STEP7.md` covers the helper scripts and capture flags. Run `python -B lab/archive8.py --prior` to check 457 files and the previous 102-file manifest with the original host snapshot. The SHA256 of `evidence7.json` is `7290d448fcae6a19e743de761006dfc4147b45d8870854f6186ef07704ab60d1`. Original saves (15 files) and the seed (16) matched before and after. Only the isolated runner launched gameplay. The PowerShell preset and its save helper were checked separately with synthetic data.

1. Trace the producer and submission thread across the 1.7 ms unmarked region. Test earlier preparation only for work whose inputs are already final.
2. Match copy packets and complete fence chains to actual resource consumers. Check graphics dependency delay before attempting any further wait reduction.
3. Profile post-effect barriers, phase 78 builds, and register pressure and memory access in the rest of lighting. Preserve the byte-identical stock cascade, sample counts, precision, ray tracing and output settings.
4. For any positive result, repeat timing-off in reverse order, obtain a fixed-input render comparison, resolve missing draws and validate a long stream before changing defaults.

## Follow-up

The [recording trace](producers.md) resolves the prefix after repeated synchronization. The [copy probe](copy.md) measures the copy lists and rendering misses under the previous smooth-compiles preset.

A matched pair of instrumented flights compared `VINT_RT_FAST_TRACE=1` (`pre1basetimed`) with the same geometry using title flags (`report`, `pre1reporttimed`). The existing policy showed 1.182 ms of build marks and 7.997 ms of lighting over 2,949 presents. The original flags showed 1.160 and 8.106 ms over 2,911. The small build difference does not support switching policies. The draw populations varied and both had missed-work buckets. This comparison neither proves a traversal speedup nor establishes the cost of a single ray.

## Strict, trained flight preset

Runs 4–6 used the release bench build `3bc98938b9eb5dc2…`, warm driver identity, 69 selected compute states, eight recording workers, async compute off, adaptive caching, full lighting, FSR 4.1.2 Quality at 2560×1440 and generation off. The title still creates a 3840×2160 presentation plane. Use `VINT_PIPELINE_SMOOTH=0` with the watchdog fed and no wait budget override. This permits a wait for a missing pipeline instead of dropping its commands. Check the render audit on each diagnostic. Waiting can cost an entire hitch.

With unchanged history, `pre4stricttimed` recorded 2,867 presents at 27.45 FPS with 6.71 ms of card idle and no missed commands during the flight. The trained preset replaces drawn and hot lists with 2,766 entries, adding 320 keys observed during 41 previous completed flights. It keeps the original 3,635 used keys. `pre4hottimed` recorded 2,716 presents at 26.01 FPS with 8.06 ms of idle. The 23.39 ms of graphics execution included 7.25 ms of lighting. Of 14.97 ms between marked lists, 7.59 ms preceded submission and 5.40 ms had a copy-only wait. Compare with [the timing-off flights](copy.md). These two diagnostic runs do not establish a benefit for training.

## First use and post effects

During `pre4obj2048timed`, the frame ending about 42.14 s into the route took 1,155.27 ms. The longest graphics gap was 1,124.76 ms with 1,123.62 ms before the send and no leading copy wait. A cache miss, one 1,074 ms mesh build and a new cached blob within 9 ms of the end of this frame are consistent with a pipeline stall. The blob and the runtime state use different keys. One new state matched a quad variant of a known parent. An exact connection to the stall remains unproven.

The [selective prewarm](../../crates/vint-gpu/src/pipeline/make.rs#L1512) trial used `VINT_PREWARM_SEEN_QUADS=1` to queue mask variants of recorded graphics parents. Current builds enable this automatically. Set `VINT_PREWARM_SEEN_QUADS=0` for the earlier control. It leaves the broader `VINT_QUAD_PREWARM_ALL` opt-in independent. Check the recorded set, variants actually queued, startup, runtime pipeline waits and missed submissions separately. Restart after changing the switch.

The [FSR dispatch markers](../../crates/vint-gpu/src/fsr.rs#L675) separate runtime commands from adjacent barrier intervals in bench traces. Query placement matters when attributing the final gap after the post-effects draw. Recompute the barrier histogram with both markers present before considering any change to the transitions.

With the new scopes, `pre7hottimed` measured 0.657 ms per present under FSR and 0.058 ms in post-effect barriers. All title barriers totalled 0.661 ms. The older `pre3basetimed` charged 0.841 ms to post-effect barriers, including 0.772 ms in a single interval reaching the end of a list. The finer markers change attribution, so preserve the transitions. This comparison uses different builds.

The same `cfbb8e36eb94e60a…` build recorded 235 non-ready pipeline path calls on the control, including 228 mesh mask variants and 21 mesh calls longer than 8 ms. The wall-time union was 0.301 ms per present. Prewarming 607 variants in `pre7quadtimed` left seven calls, six longer than 8 ms, none of them mesh mask variants. Their union was 0.034 ms per present. Both processes listed 93,792 base states and the driver probes were warm. There were two mesh omissions in a single frame on the second flight. Both processes reported the same AMD driver exclusion for that key. Do not switch off the crash workaround for a score. These diagnostics establish fewer waits, without establishing parity or a throughput gain.

## Inspect the translated compute shaders

[AMD Radeon GPU Analyzer](https://gpuopen.com/rga/) can report compiled resource use and ISA for DX12 compute programs. The private lab uses the [portable Windows release](https://github.com/GPUOpen-Tools/radeon_gpu_analyzer/releases/tag/2.15) with its published SHA256 checked before extraction. The installed analyzer lists RX 9070 XT under `gfx1201`.

For a bench capture only, set `VINT_ANALYSE_COMPUTE` to a comma-separated list of 1 to 32 distinct lowercase 16-digit program hashes from a local GPU report. The [collector](../../crates/vint-gpu/src/pipeline/analysis.rs#L58) writes one translated DXIL file and a matching serialized root signature per selected compute state in a fresh `compute-<pid>` directory in the working folder. The output policy applies. Keep that folder, local code objects, ISA and derived files outside every repository. Existing files are never replaced. No setup is active with the variable unset.

Use `rga.exe -s dx12 --offline -c gfx1201 --cs-blob <program.dxil> --rs-bin <program.rootsig> -a <stats.csv> --isa <code.txt> --livereg <live.txt>` with absolute private paths. Check the compiler identifier, generated files, target and matched state. Compare the bundled driver against the installed driver in separate analysis folders. Static register counts and instruction mix guide candidate selection. Only marked flights can measure a change on this machine. Exclude compiler analysis from all scoring windows.

## Timing-off check for recorded mesh variants

Six flights on `cfbb8e36eb94e60a…` tested both orders as described in the [upload comparison](copy.md). With the regular control and 607-variant prewarm respectively, pre8 measured 28.187 vs 28.071 FPS, p99 58.061 vs 56.992 ms, maximum 130.289 vs 87.760 ms. Pre9 measured 27.859 vs 27.537 FPS, p99 59.555 vs 59.479 ms, maximum 100.849 vs 83.367 ms. Idle time changed by −0.393 and +0.171 ms per present. All four laps had zero flagged submission buckets. The reduced wait count in marked runs did not translate into higher sustained FPS. The two lower maxima merit more tail samples before making a stability claim. The trial kept `VINT_PREWARM_SEEN_QUADS` off by default. The later [startup policy](pipeline-counts.md) enables bounded replay to limit recurring first-use interruptions. No FPS improvement is attributed to it.
