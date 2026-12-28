---
id: "gpupasses"
title: "GPU passes and graphics queue gaps"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["gpu","lighting","starvation","flight","profiling","queues","copy","synchronization","bench","throughput"]
symbols: ["VINT_GPU_PROFILE","VINT_DRAW_WORK","VINT_CARD_TIMES","Sending::now","Host::behind_copies","Host::copies_behind_queues","Host::sync_list","landed_on","gpu_profile"]
---

# GPU passes and graphics queue gaps

## Capture a flight

Use the [bench build](capture.md) in a fresh private working directory per process. The [phase hook](../../apps/vint/src/hooks.rs#L1146) now also runs for an [opt-in bench export](../../crates/vint-gpu/src/cardzones.rs#L120). Set `VINT_GPU_PROFILE=1`, `VINT_CARD_TIMES=1`, `VINT_CARD_CLOCK=1`, `VINT_PERF_LOG=1`, `VINT_FRAME_CSV=1` and `VINT_STREAM_TRACE=0` on the child. Use the [fixed flight](trace.md) with `VINT_DRIVE_LAPS=1`. Allow several hundred MB per run and at least seven seconds after the end marker. Unset the profile switch and restart to disable the export. The normal build has no exporter.

Run `python -B tools/gpu_profile.py <capture-folder> --output <capture-folder>/gpu.json`. The [reader](../../tools/gpu_profile.py) expects `tp-log.txt`, one `frames-<pid>.csv` and its `gpu-<pid>.tsv`. Check the runtime log for profile errors, lost card marks, missing phase hooks and device removal. Reject incomplete laps, respawns, lost events, absent post-roll, missing submissions and bad clock alignment. Keep the route, settings and save hashes with the capture. Test the reader with `python -B -m unittest discover -s tools -p 'test_gpu_profile.py'`.

## Read the queue timeline

The [writer and probe](../../crates/vint-gpu/src/gpu_profile.rs#L1) use bounded channels and background workers. They reuse the existing GPU query stream. The exporter adds CPU work and file traffic. Every `H` heartbeat includes cumulative event loss. `N` assigns phase and program labels. `L` contains [landed list timestamps](../../crates/vint-gpu/src/cardzones.rs#L922) with consecutive label durations. `S` records the [first send clock](../../crates/vint-gpu/src/cardzones.rs#L755), wait bits, copy value and thread. `C` reports [submission stage ends](../../crates/vint-gpu/src/submitzones.rs#L63) of at least one microsecond. `R` counts [reverse dependencies](../../crates/vint-gpu/src/host.rs#L11786) on the two host queues. It does not identify GPU completion.

Use queue 0 for graphics. Fit wall time using per-second median offsets from GPU calibrations bracketed within 100 µs, interpolating between seconds. Sort by GPU start and clip to the lab lap window. Divide by presents ending in that window. The final blocked interval belongs to the lap when most of it fell inside. The active total is the sum of marked stretches. Phase, category and program tables describe the same stretches. A phase can contain many programs, and a label can span multiple operations. Readback probe tails are separate. Check `active_ms + readback_probe_ms - overlap_ms + between_ms` against lap duration per present. Hardware utilization and elapsed time under marks measure different things.

| Part of time between marks | Interpretation |
|---|---|
| `unsent` | Time before the next submission's first send sample. Same-thread CPU stage overlaps divide this time. Unattributed time includes title work, scheduling and unmeasured stages. `unsent_previous_ms` groups these gaps by the preceding mark. |
| `copy` | Time after that sample with only the [copy wait bit](../../crates/vint-gpu/src/host.rs#L9045). `copy_next_ms` groups by the next label. `copy_early_send_ms` restricts to samples at least 1 ms before the previous list ended. |
| `inside` | Gap within a grouped submission, potentially including waits between separate sends. |
| `none`, `other`, `fetch`, `mixed`, `unknown` | After the send sample with no recorded wait, another queue, a fetch, multiple kinds, or an absent sample. |

`F` brackets CPU visibility of a requested copy fence value. The observer polls outstanding waits, backs off after 3 ms and gives up at 50 ms per request. Split the copy slice through the last observed incomplete sample, the uncertain interval up to observed completion, and any remainder after completion. Report unavailable observations separately. Delayed CPU visibility, scheduling and queued observations widen uncertainty. The copy queue itself has no timestamp marks. A GPU gap can include unmarked work, and the first send sample does not measure list readiness or the exact driver handoff. Neither a wait bit nor an adjacent label proves the cause of an idle interval.

## Controlled comparison

The local modified revision used Rust 1.100.0 and `cargo build --locked --offline --release -p jaxe --features bench --target-dir target/bench`. The executable SHA256 was `166625ec60aef6db0fc21e44525f31c0222b1fa95660511d6ce4c336ebcaed1b`. The host was a Ryzen 9 5950X with 32 GB and RX 9070 XT driver 32.0.32029.2010. Each process flew the same noon 4,698.6 m loop at 45 m/s, 3 m up, after 35 s settling on its own save copy. Series X mode, SDR borderless 2560×1440, FSR 4.1, target 60, frame generation, mods and async compute off. Every arm kept `VINT_KEPT_MIPS_ADAPTIVE=1`, `VINT_DESCRIPTOR_FAST=1` and the same 69 matched `VINT_COMPUTE_PREWARM` keys from the [descriptor trial](descriptors.md). Restore the 3,635-key comparison history before each start. Warm binaries and driver state can evolve.

Run the private lab command `python -B -u lab/passes.py pass1ref pass1low pass1gfx pass2ref pass1off` from the workspace parent of the repository, using fresh run numbers on repeats. Only the low arm changes `VINT_UPSCALER_SCALE` from 0.6667 to 0.5 (maximum internal 1712×960 to 1280×720). Only the graphics arm sets `VINT_COPY_ON_GRAPHICS=1`. The last arm disables both card timestamps and the exporter to check their combined impact.

## Stability exclusion

The fourth launch failed during settling after the initial warp. `pass2ref` produced no lap marker. The host reported device removal with reason `DXGI_ERROR_DEVICE_HUNG` (0x887A0006), 11 submissions outstanding (14969–14979), about 4.07 seconds between submissions and no GPU breadcrumbs. The last performance row showed 8,852 MB used against a 15,419 MB budget. The trace writer continued issuing zero-loss heartbeats. These observations do not identify the failing command. Retain this as a stability failure outside the FPS population. After checking the adapter, the lab retried with `python -B -u lab/passes.py pass3ref pass1off`. On recurrence, collect device-removal diagnostics and isolate the phase hook, timing probes and descriptor policy in separate unscored attempts.

## Sustained performance

Score every present interval ending in the lap. FPS uses count divided by summed interval time. Under 100 ms is a separate sensitivity check excluding the long intervals. Means across the two references weight each launch equally. GPU columns are ms per present and exclude the separate 0.09–0.10 ms readback tail. Flags count performance rows ending in the lap with dropped draws or indirect misses.

| Run | Presents | FPS | Under 100 ms FPS | p50 ms | p95 ms | p99 ms | Worst ms | Active | Gaps | Flags |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Reference A | 2,925 | 28.01 | 28.05 | 34.36 | 49.71 | 61.02 | 112.96 | 25.07 | 10.55 | 10/103 |
| Lower scale | 2,936 | 28.11 | 28.11 | 34.84 | 48.04 | 56.49 | 77.41 | 24.67 | 10.81 | 5/102 |
| Copies on graphics | 2,818 | 26.99 | 27.07 | 35.90 | 50.77 | 58.95 | 207.89 | 28.61 | 8.35 | 2/102 |
| Reference B (retry) | 2,921 | 27.98 | 28.00 | 34.29 | 49.59 | 59.75 | 112.29 | 25.12 | 10.54 | 4/102 |
| Timing off (retry) | 3,025 | 28.97 | 29.11 | 33.35 | 48.22 | 59.58 | 247.64 | — | — | 6/103 |

The route guard rejected `pass1off` at 2,111.2 m following a 164.7 m displacement. Its timing is excluded. `pass2off` completed with unchanged flags, a fresh save clone and both `VINT_CARD_TIMES` and `VINT_GPU_PROFILE` off. Against the 28.00 FPS reference mean it gained 0.97 FPS (+3.47%, roughly 1.20 ms/frame). All four matched sectors were faster, median −1.69 ms. This is a single control for the combined timers, phase hook, export and observation costs. It cannot price just the exporter. Use the lighter settings to validate improvements.

## Which GPU passes matter

Reference averages give 25.09 ms of active graphics time. Dispatches consumed 13.29 ms, draws 8.05 ms, layer work 2.01 ms and other title work 1.74 ms. About 97% had a phase label. The four timed runs contained 2,643,936 scored graphics lists, zero missing send records, zero starts more than 50 µs before the send sample, zero reported loss and p99 clock fit errors of 12.75–13.25 µs.

| Phase or stretch | Reference ms | Low ms | Copies on graphics ms |
|---|---:|---:|---:|
| Lighting | 8.19 | 7.09 | 8.48 |
| Water | 2.15 | 2.30 | 2.28 |
| Post effects | 2.07 | 2.13 | 2.13 |
| Phase 58 | 1.81 | 1.96 | 1.82 |
| Phase 78 | 1.34 | 1.45 | 1.40 |

The leading lighting programs were [tiled cascade shadows](../../crates/vint-shader/src/emit/by_hash/stripped_gone.rs#L50) `191ecaed66eea3b1` (0.742 → 0.492 ms at lower scale), `39f0e9aeb156a61c` (0.682 → 0.508) and [final gather](../../crates/vint-gpu/src/indirect.rs#L562) `2dc364df5d3278b8` (0.356 → 0.228). All runs loaded a replacement for the first program, BLAKE3 prefix `4ffff2c9550fc227`. Check that path before changing translation rules. Other targets include `deec5fb86d9cc5f3` in phase 58 (0.835 ms), ray-tracing structure builds in phase 78 (1.192 ms) and title barriers (1.401 ms across phases, 0.822 in post effects). A mark may absorb the tail of earlier GPU work.

Lowering maximum internal pixels by 44% saved 1.10 ms in lighting, 0.42 ms in total active time and only about 0.15 ms over the full frame. Gaps grew by 0.26 ms. This single trial produced +0.42% FPS. It offers little reason to reduce quality. Separate clock variation and scene-dependent work from shader cost before attributing the offsets.

## Graphics queue starvation

The reference 35.73 ms budget includes 10.54 ms between graphics lists. Partition those gaps into 5.15 ms after a copy-only wait sample, 3.53 ms before submission, 1.08 ms within grouped sends and 0.78 ms after a send without a recorded wait. No individual measured gap reached 100 ms.

- Of the copy portion, 4.08 ms followed a submission sampled at least 1 ms early. Across all copy gaps 3.11 ms extended through an incomplete CPU observation, 1.85 ms was inside the observation bracket and 0.19 ms fell after observed completion. Median bracket width was 36 µs, p95 1.65–1.73 ms. The next list began with phase 62 for 1.28 ms and a [re-recorded sync list](../../crates/vint-gpu/src/host.rs#L8307) for 1.03 ms. The two references counted 53,848 and 53,406 reverse fence waits across both queues. Reverse counts give frequency, without per-copy critical time.
- Of pre-send time, 2.10 ms fell outside timed stages of the sending thread. Texture submission overlapped only 0.50 ms, sweep 0.35 ms and begin 0.16 ms. The full CPU texture duration of 3.68 ms overlaps other GPU activity. Separately, 2.16 ms of pre-send time immediately followed a re-recorded sync list. This identifies a useful boundary for tracing the next list's producer.
- The independent [queue clock](../../crates/vint-gpu/src/host.rs#L1473) reported 3.65 ms per frame with neither host queue carrying VINT work, 1.43 ms during submitter work and 2.22 ms otherwise. Its 90.2% busy figure includes queued dependencies. These are means over complete performance buckets. Fence observer lag, bucket boundaries and unmarked work can explain differences from the GPU timeline.
- [Routing buffer and piece copies to graphics](../../crates/vint-gpu/src/host.rs#L8530) removed the copy gap class and reverse waits. The marked copies alone took 2.64 ms. Active work grew 3.51 ms, gaps shrank 2.19 ms and FPS fell 3.60%. Pre-send time grew to 4.94 ms, including 3.45 ms after sync lists, and post-send gaps without a wait rose to 2.31 ms. The independent empty-queue count rose to 5.01 ms, split 1.44 and 3.57. Keep the separate copy queue.

For a sensitivity check compare 20 equal-distance sectors against both references. Drop sectors with a ≥100 ms interval ending in or spanning the sector, a flagged bucket, or a maximum draw count over 115% of the smallest sector mean. Only five sectors qualified per diagnostic. Lower scale improved three, with median −0.58 ms/frame, −0.84 ms lighting and −0.20 ms active. Graphics routing improved one, with median +1.40 ms/frame, +3.73 ms active and −2.45 ms gaps. Do not sum medians. Reference mean draw counts differed by 5.6%, and traffic and driver state varied. These are exploratory comparisons.

## Next experiments and evidence

1. For sustained FPS at the same output quality, compare the lighting programs at fixed scale and similar dispatch counts. Inspect the active replacement and emitted code, wave occupancy, register pressure and memory traffic. Verify identical shadows and temporal stability. Lighting is a large cost, with no established estimate of avoidable translation overhead.
2. For queue scheduling, capture exact copy starts, completions and queue packets alongside first-consumer resource ranges. Test moving an independent upload earlier or batching a redundant dependency only when aliasing, tile mapping, writes and readback order are proven safe. Require a reduction in combined marked work and gaps. Separately inspect producer readiness and CPU scheduling around repeated sync lists.
3. Validate with alternating, timing-off [repeats](plan.md) and a longer stream. The five scored laps had no respawns or second-long intervals. Two additional attempts were rejected. Draw and indirect anomalies remain and in-motion image parity was not checked. Preserve current defaults.

The private lab retains the standalone report, scripts, raw profiles, exclusions and CSV breakdowns. All 15 original save files and 16 seed files passed hash verification. The 102-file evidence manifest `pass-hashes.json` has SHA256 `85ddfc2e82f9579c552a09111fe568b09ddcd97e268fda4fc7f0f5de1fcad0f5`. On the original checkout use `python -B lab/seal6.py --verify`. With the VINT host changes use `python -B lab/archive8.py --prior` to check the archived host snapshot. No Xbox measurements were used.

See [the follow-up measurements](lighting.md) for the cascade shader, VINT build, driver cache and queue experiment.

## Initial warp stability

A second hang in `pre12tablesclean` happened about four seconds after the initial warp was confirmed on `4e2335d7e81649d7…`. There were 12 outstanding submissions (14,747–14,758), 273 lists, no active pipeline creation at detection, 4.016 s between submissions, and 9,075 MB used against a 15,419 MB budget on the last telemetry row. The device reported `DXGI_ERROR_DEVICE_HUNG` with no breadcrumbs. As in `pass2ref`, the oldest pending submission had 33 lists. The timing probes were off in this case. The earlier case had no table reuse. Neither feature is necessary for this symptom. The failing command remains unknown.

With `VINT_D3D12_DRED=1` requested, table reuse off and producer and GPU traces on, `pre13dredreadytimed` completed 2,603 presents without a missing evaluation or reported work loss. This isolated flight had 24.925 FPS and 4.240 ms of clock idle. Compare that to 27.505 FPS and 6.162 ms on the earlier instrumented control. The differing instrumentation, workload and clocks prevent attributing the difference to one switch. A lower idle figure alone does not imply better throughput. Keep device-removal diagnostics separate from timing-off comparisons.

## Count non-lighting work separately from timing

Reviewed on `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local edits. Use two [indoor profiles](walking.md) from the same bench executable, cache, seed, settings and route. Run the ordinary `--mode profile` for timing. Add `--set VINT_DRAW_WORK=1` to a separate profile for hardware work counts. Keep lighting profiling off in both. The [runner](../../tools/house_run.py#L176) excludes the switch from scoring. Use an independent timing-off walk to assess FPS.

```powershell
python -B tools/draw_work.py $sampled --reference $ordinary --output "$private/work.json"
python -B -m unittest discover -s tools -p 'test_draw_work.py'
```

To compare related variants offline, point `VINT_LIST_BENCH_DIR` at the matching pipeline history and `VINT_SHADER_NAMES` at a fresh private TSV. Run the [label exporter](../../crates/vint-gpu/src/pipeline/created/audit.rs#L300) with `cargo test --locked --offline --profile iterate -p vint-gpu --lib --features bench -- export_shader_labels --ignored --test-threads=1`. Clear both variables before launching. Pass the resulting path to `draw_work.py` with `--names`. The [family reader](../../tools/draw_work.py#L120) strips the trailing eight hexadecimal digits and wrapper suffix. It keeps unidentified programs separate. Matching names identify related code, without implying identical work. Mesh and pixel rows each include the whole draw. Use `pipelines` to count each producer and pixel combination once, including pipelines without a pixel stage. Never add the two stage views together.

The [probe](../../crates/vint-gpu/src/cardzones/draw_work.rs#L129) requires a direct D3D12 list and support for mesh pipeline statistics. Each recording chooses a random starting offset in the first 16 eligible marks and then samples every sixteenth eligible mark. Draw and compute binds share the sequence. Phase 1 is excluded. The next mark or list close ends the query. The list resolves only completed slots and owns the heap and readback until its fence passes. The [device replay](../../crates/vint-gpu/src/cardzones/draw_work.rs#L267) checks empty queries, known dispatch counts and reuse after a reset.

Each [Z G record](../../crates/vint-gpu/src/gpu_profile.rs#L299) carries submission, first list tick, zero-based mark, PS invocations, VS invocations, IA primitives, MS invocations, MS primitives, clipper invocations, clipper primitives and CS invocations. The [reader](../../tools/draw_work.py#L184) checks the list, mark, stride, clocks and loss. It clips elapsed time at the window edges and counts work only for whole samples. `estimated_per_present` multiplies sampled totals by 16 and divides by presents. Use `mean_per_sample` for the observed invocations per sampled stretch. Check sample count, distinct lists, the largest sample's share and both occurrence rates. A few large samples can dominate the estimate. Repeated marks on one list share an offset.

For indoor pairs the [comparison](../../tools/draw_work.py#L304) requires verified runs with matching executable, source seed hash, game settings, arguments, history, approach and switches apart from the probe and private run directories. Raw archives without manifests report `matched_manifests=false`. Rank by `reference_ms_per_present` when supplied. Timing on the sampled walk includes query costs. Check the time unique to either walk before comparing. Producer rows group pixel variants and phases, while program rows retain the pair and phase. These are two views of the same time. A mark can include setup, indirect operations or multiple draws. The two zero-PS percentages weight stretches by the MS invocations in them. The narrower one also requires zero output primitives from the clipper. Zero PS invocations can represent depth work or rejected geometry. Mesh output counts can include culled primitives and PS counts include offscreen targets. These counters alone cannot establish visibility, bandwidth, redundant work or recoverable time.

## Repeated mesh programs within a GPU interval

Reviewed on `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a` with local edits. The [mesh recurrence report](../../tools/draw_work.py#L132) runs on the same profiles. Use `reference_mesh_recurrence` for ordinary timings and `mesh_recurrence` for the counter run. Sort landed graphics lists by start tick. Keep complete intervals between two [present copy marks](../../crates/vint-gpu/src/host.rs#L17739) inside the window. Missing boundaries give a null result. Check the interval count against the walk's present count.

Each measured mesh stretch outside lighting contributes once. The first use of a program ID starts its history. A later use with only the current phase in its history counts toward `same_phase`. If another phase has used it, charge the later stretch to `other_phase` and group by the most recent distinct phase and the current one. Pixel variants share the same mesh key. Keep different mesh IDs separate even when their family labels match.

The buckets include rasterization, shading and setup. Repetition identifies where to compare dispatch arguments, transforms and resource versions. It cannot prove geometry reuse. For example, shadow cascades can run the same program with different projections. See the [indoor measurements](indoor.md).
