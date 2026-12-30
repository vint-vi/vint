---
id: "pipeline-counts"
title: "Pipeline counts and warm starts"
kind: "source"
revision: "cdb75db7c874e2eb3bffbcc48f8749f681a05f55b21f26c89a1b7c07aa442174"
tags: ["startup","cache","OSD","HUD","precompile","mesh","compute","variants","prewarming","learning","stutter"]
symbols: ["Catalog","Progress","StartupWatch","TRANSLATING","SHADERS_QUEUED","SHADERS_FINISHED","VINT_HOLD_MAX_S","Usage","Candidate","History","Batch","progress_panel","pipeline_rows","SUBMITTED","FINISHED","MAX_AUTO_MASKS","VINT_COMPUTE_PREWARM","VINT_QUAD_PREWARM_ALL","VINT_QUAD_PREWARM","VINT_PREWARM_SEEN_QUADS","VINT_LAZY_COMPUTE","pipeline_learning_device_restart","Inspection","verify_walk","Prepared","make_shipped_list","pipeline_list"]
---

# Pipeline counts and warm starts

In regular VINT, the [launch panel](../../crates/vint-gpu/src/pipeline/make.rs#L2171) and [performance HUD](../../crates/vint-gpu/src/overlay/perf.rs#L459) share a count of pipeline keys. A faster start can show fewer jobs even as more states become known.

| Counter | Population |
|---|---|
| Known pipelines | Unique live and restored [base states and mask variants](../../crates/vint-gpu/src/pipeline/make.rs#L1332). Includes graphics, mesh, compute and recorded variants with a resolved base, even when deferred. A repeated request, profile match or resident flag adds no key. |
| Preparing pipelines | Completed jobs over submitted jobs in this batch. Includes work finished during enumeration. A priority promotion adds no job. A reload after release is a new job. Cache checks and unsuccessful attempts can finish jobs. |
| Built / loaded | Cumulative successful host creations without and with an accepted blob. Skipping driver creation because a blob is already present increments neither. A driver may still do work on an accepted blob. |
| Preparing in the HUD | Active jobs and the waiting backlog, shown only while outstanding work exists. |

The [scanner](../../crates/vint-gpu/src/pipeline/make.rs#L1532) reports raw records, resolved records, known keys and jobs submitted so far. Counts grow as the scanner and the running title discover states. The hold-release log reports the batch total. The [offline precompile command](../../crates/vint-gpu/src/pipeline/make.rs) includes jobs completed before enumeration finished. Its final scheduled count can include deferred work after a timeout. Neither HUD reads nor counting a recorded variant trigger compilation. With `VINT_PRELOAD=0` the title supplies live keys and there is no initial list scan.

## Offline warmup

Use **Warm up pipelines** on Overview or in System → Shaders. The [launcher](../../launcher/PipelineWarmup.cs) reports recognized counts from the selected renderer. Regular VINT’s [precompile command](../../apps/vint/src/main.rs) replays [creation records](../../crates/vint-gpu/src/pipeline/created.rs) and their saved shader containers. A first play session supplies these files. Exit code 3 means no scheduled work. If the driver stops making progress, some jobs can remain for play even on exit code 0.

A 29 December 2026 regular warmup saw 94,053 resolved creation records and 749 mask variants. It reported 94,802 known pipelines and finished 93,577 scheduled jobs including cache checks in 15 seconds. On 30 December, a later play log showed 94,137 records, 777 masks and 93,701 jobs. The subsequent on-disk inventory contained 94,152 records and 19,185 shader containers. These observations depend on the selected cache, build and settings. No count is a fixed target.

### Full renderer counts

The [full renderer](full-renderer.md#warming-pipelines-before-play) uses its own stage keys, root signatures and graphics states. A historical native session reported 78,292 prepared variants. The count in a log does not provide the recipes. Copying regular pipeline files to the native cache cannot seed it.

A first .5 full-renderer launch recorded 39,328 distinct native recipe keys and 42 root signatures. A subsequent warmup can use this local history. The selected settings, eligibility checks and driver cache determine the work. Neither this figure nor the regular 93,577 jobs is a completion target for the in-game display.

The [native progress counters](../../native/crates/enginehook-d3d12/src/pipeline/prepare/compile_progress.rs) track settled and submitted jobs since process start. A listed job counts once, including a cache hit or skip. Outside a walk, count each driver request, including variants, repeated requests and fast hits. More jobs can arrive while the panel is visible. [The panel](../../native/crates/enginehook-settings/src/hud.rs) shows the number of distinct resident pipelines separately. A slow request triggers the notice, which lingers briefly after completion. The launcher's offline warmup runs in a separate process.

### Native readiness between sessions

Once setup reports **Ready to play**, learning more recipes in play does not require another warmup. Use **Warm up pipelines** to prepare newly learned work ahead of time. Otherwise the game can compile it on first use, which may cause a hitch. Keep the converted files.

[Setup](../../native/apps/enginehook/src/supervision/status.rs) and [game startup](../../native/crates/enginehook-d3d12/src/pipeline/prepare/preparation.rs) check the last completed pass over the recipe list. The [completion mark](../../native/crates/enginehook-d3d12/src/pipeline/prepare/marks.rs) distinguishes an explicitly empty pass from a missing or interrupted one.

| History | What permits play |
|---|---|
| First pass finished with no pipelines | The [recipe and driver logs](../../native/crates/enginehook-cache/src/pipeline_logs.rs) are intact and the import is complete. A root signature alone leaves the list empty. Newly recorded recipes can make warmup optional before a driver link exists. |
| A pass covered a populated list | The prepared log links at least one recipe to a driver key for this build. Later additions need no individual link for startup. A lost link to the build requires another pass. |
| Only the screen effects changed | The same checks still pass, including the build and pipeline derivation version. The new effect variants can compile in play. The earlier pass cannot certify them as prepared. |

[Readiness tests](../../native/crates/enginehook-d3d12/src/pipeline/prepare/tests/preparation.rs) cover both readers. Incompatible or missing converted data, missing shaders, a changed adapter or driver, a changed derivation, an invalid mark or a retry that is due still require attention. A warmup checks shaders and pipelines and skips asset conversion.

### Reading a native recipe export

A private 2026.12.30.6 check at 22:40 recorded these distinct populations.

| Measurement | Count |
|---|---:|
| Unique native recipe keys | 83,864 |
| Graphics / compute / mesh keys | 32,714 / 2,680 / 48,470 |
| Pipelines in the validated export | 51,704 |
| Root signatures / shader keys in the export | 37 / 19,397 |

The [exporter](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped/make.rs) also reported 182 records without a confirmed creation for this build and 32,123 variants that the destination derives locally. These are record-level exclusions. Subtracting them from the unique-key inventory will not reproduce the exported count.

Run the [offline list tool](../../native/crates/enginehook-d3d12/examples/pipeline_list.rs) with the same build features on a private cache snapshot. `make` reads the device note and native logs, takes the target executable's BLAKE3 digest and writes a new list. Each input needs compatible device information and a prepared log with a matching build link. Only confirmed base pipelines and confirmed variants requested by draws qualify. A new recipe or a creation seen only in play can still be absent. Use `show` to validate the file and inspect its counts without opening a GPU device.

The [portable list](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped.rs) contains shader keys, numeric states and root signature descriptions. It carries no shader binaries or driver cache. A private export stays separate from a release. If a release supplies a matching `pipelines.list`, [import](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped/take.rs) merges it once per checksum with the player's history. Keep snapshots and exports outside the checkout under the [asset policy](../../native/docs/asset-policy.md).

## Translation progress during startup

The [progress thread](../../crates/vint-gpu/src/pipeline/make.rs#L2083) polls every 250 ms. Both busy and empty samples can refresh the panel. A busy sample restarts the three-second empty grace period. An early complete count such as 6 / 6 may precede enumeration of the main batch. Previously only empty samples refreshed the panel, leaving the early count on screen during later work.

In the 28 December V9 startup, four workers panicked during heap index analysis and 85,454 jobs remained at the inactivity timeout. The [V9 optimiser](../../crates/vint-shader/src/emit/bitcode/opt/v9.rs) now clears detached operands before scanning compacted declarations and skips self-referential rewrites of products with two dynamic operands. Test these with `runtime_v9_post_dce_removed_declaration` and `runtime_v9_dynamic_product_keeps_both_operands`. For read-only translation replay, set `VINT_TEST_SHADER_FILE` to a private created-shaders.bin and run the ignored `runtime_v9_catalog_replay` test in its own process with V9 shader switches on. All 43 targeted programs translated in the isolated AMD replay. The corresponding 147 pipeline jobs completed offline. Job completion alone cannot confirm visual correctness.

The [in-game wait](../../crates/vint-gpu/src/pipeline/make.rs#L1829), [overlay hold](../../crates/vint-gpu/src/pipeline/make.rs#L2095) and [offline precompiler](../../crates/vint-gpu/src/pipeline/make.rs#L1947) share a [60-second inactivity check](../../crates/vint-gpu/src/pipeline/make.rs#L1872). A completed pipeline job or the start of another queued shader translation resets the timer. Only completed pipeline jobs advance the displayed job count. While translations are outstanding, the [startup panel](../../crates/vint-gpu/src/pipeline/make.rs) and progress log also show returned translations out of the separately queued shader total. A worker claiming a shader can reset the inactivity timer before that shader returns. A stationary pipeline count during this stage is expected. The [independent time cap](../../crates/vint-gpu/src/pipeline/make.rs#L1817) remains in the in-game wait, 120 seconds unless overridden by `VINT_HOLD_MAX_S`. The [render phase release log](../../crates/vint-gpu/src/pipeline/make.rs#L1848) records both the initial backlog and `remaining_at_release`. A release with work left is distinct from an empty queue. A completion in the final polling interval takes precedence over a timeout.

In the 25 December cold translation run, eight workers were active while the job count stood at 67,182 outstanding. The previous in-game checks released input after 60 seconds without a finished pipeline. Work then continued and drained. After a translator update a longer initial hold is possible while shaders are still advancing. With the shared check, build 5 scanned 94,052 entries. Its render-phase hold started with 68,674 jobs waiting and ended after 84.122 seconds with the queue empty. The overlay reported 93,569 jobs complete and 94,798 known pipelines when it released input. These populations differ. The cap was raised to 600 seconds for this warm-up. The hard time cap and genuine inactivity both preserve the ability to resume on demand. See [the measured costs](shader-translation.md).

On 27 December, a test build missing replacement shaders stopped before window creation. After restoring them, a cold translator changed shader keys. The startup panel stayed on the same pipeline count while shader work advanced. The isolated release used the installed translator and shader replacement files. The private 1440p Quality precompile then completed 93,675 jobs in six seconds. A later indoor launch took 231 seconds to reach gameplay despite releasing input after about 22 seconds. All eight storage workers were in file reads in one stack sample. That sample does not establish why those reads took time. Keep the translation count, pipeline queue, input release and time to reaching the world separate.

## What VINT learns during play

**Smooth and Complete share the same startup selection.** The [launcher](launcher.md) defaults to Smooth. With `VINT_PIPELINE_SMOOTH=1`, repeatable graphics draws can exceed the shared 8 ms frame budget and miss a frame. Complete normally waits for the pipeline on a build with watchdog support. A wait budget override can change this. Dispatches and one-time work keep their [existing wait rules](../../crates/vint-gpu/src/pipeline/make.rs#L684). Completing a startup queue does not make every possible pipeline resident.

| State | On the next launch |
|---|---|
| Ordinary graphics and mesh | The scanner checks resolved recipes. VINT retains previously requested states by default. The [usage snapshot](../../crates/vint-gpu/src/pipeline/make.rs#L119) combines evidence from `used-pipelines.txt`, `drawn-pipelines.txt` and `hot-pipelines.txt`, including when a previous save ended between files. Other graphics states may keep just a disk blob. |
| Quad mask | Replay [up to 4,096 exact masks](../../crates/vint-gpu/src/pipeline/make.rs#L1508) automatically. Evidence is a recorded parent in `quad-pipelines.txt`, a promoted parent or the full derived variant digest in a surviving use list. An ordinary draw with the parent does not qualify. Set `VINT_PREWARM_SEEN_QUADS=0` to defer automatic mask jobs. An explicit `VINT_QUAD_PREWARM` profile and the much broader `VINT_QUAD_PREWARM_ALL=1` target matching remain independent. |
| Compute | [Selection](../../crates/vint-gpu/src/pipeline/make.rs) accepts prior use, promoted keys, `VINT_COMPUTE_PREWARM` and [opening or legacy slow keys](../../crates/vint-gpu/src/pipeline/opening.rs#L51). A slow key in `slow-compute-keys.txt` works without an opening and even with `VINT_LAZY_COMPUTE=0`. That switch eagerly loads eligible compute states. With lazy loading active, used states outside those special sets can defer an existing blob until dispatch. Without prior usage evidence the first run admits all compute, as does the explicit `VINT_COMPUTE_ALL=1` override. The launcher's [Compile action](../../launcher/Runtime.cs) sets it for the offline command only. `VINT_COMPUTE_ALL=0` in Extra turns that off. |

On 30 December, two listed compute pipelines without prior use stalled a session for 7.5 seconds. An offline pass with `VINT_COMPUTE_ALL=1` on an RX 9070 XT then built 1,147 compute pipelines in 184 seconds, 485 of them replacing blobs from an earlier driver. The longest took 18.9 seconds. A repeat loaded all 2,701 compute pipelines from their blobs in at most 16.9 ms each and finished in nine seconds. The effect on stalls during play is not measured yet.

The [first request](../../crates/vint-gpu/src/pipeline/created.rs#L253) records usage once. A [promotion](../../crates/vint-gpu/src/pipeline/learned.rs#L26) also needs a successful host creation. It qualifies on a real uncached build or a slow load, at least 8 ms for masks or 50 ms for compute. A worker can finish after a Smooth draw returned. The same catalog entry serves repeat requests. A failed attempt alone cannot promote a key.

The [writer](../../crates/vint-gpu/src/pipeline/created.rs#L513) saves shader containers before recipes and usage, and retries unwritten records after a failure. New promotions can shorten the [background save interval](../../crates/vint-gpu/src/pipeline/blobs.rs#L962) from 20 s to 5 s in the world. Normal exit also saves. An abrupt termination can still lose unsaved records or blobs. The [checksummed file](../../crates/vint-gpu/src/pipeline/learned.rs#L167) `learned-pipelines-v1.bin` keeps up to 1,024 distinct compute keys and 1,024 mask parents, dropping the oldest additions first. The scanner prioritises them. Eviction leaves the original recipe, usage history and blob intact.

The [4 GiB Windows commit guard](../../crates/vint-gpu/src/pipeline/make.rs#L80) can pause additional mask work, drawn-state retention and promotion of lazy compute. Driver exclusions, shader resolution and [blob validation](../../crates/vint-gpu/src/pipeline/blobs.rs#L681) still apply. A damaged or rejected blob gets a fresh build. Translation or driver changes, a cold driver cache, unavailable blobs and genuinely new states can still cause work. Keep the whole private cache across upgrades.

Read `matched_learned_compute`, `matched_learned_masks`, `matched_opening_or_slow` and `prior_outside_used` as overlapping matches. `recovered_masks` counts masks inferred from exact usage digests. `exact_masks` counts automatic selections and `quad_mask_variants` includes all enabled mask policies once per parent. The actual job and creation counters determine how much work ran.

## Private inventory check on 14 December 2026

The test cache contained 93,793 resolved base keys. Of these, 2,682 were compute, 34,874 mesh and 56,237 other graphics. All 69 selected compute keys were already in this set. The recorded mask list held 607 bases. Restoring fixed history between experiments had lost 15 more mask requests. The private check matched the exact variant digest and its base against the union of 95 saved usage histories and verified the bases in the current list. The test copy now records 622 variants, bringing the known count to **94,415**. Never add the 69 selected or the hot list again. Other caches and builds can differ.

The [read-only replay](../../crates/vint-gpu/src/pipeline/make.rs#L3052) uses a private pipeline directory in `VINT_LIST_BENCH_DIR` and optional `VINT_TEST_HOT` and `VINT_TEST_USED` key files. To check the same target selection, set `VINT_COMPUTE_PREWARM` to the private profile. Run from the checkout. No game or driver work is launched by these tests.

```powershell
cargo test --locked --offline -p vint-gpu --lib --features bench -- pipeline_osd
cargo test --locked --offline -p vint-gpu --lib --features bench -- pipeline_panel_languages --ignored --test-threads=1
cargo test --locked --offline -p vint-gpu --lib --features bench -- replay_pipeline_catalog --ignored --nocapture --test-threads=1
```

## Private restart check on 15 December 2026

Replaying the same inventory with the 69-key profile found 1,290 eligible compute keys, including 25 supplied solely by historical opening or slow records. All 622 exact masks matched. Known remained 94,415. The 13,768 broader target matches were excluded. The resulting 93,023 possible jobs assume ordinary headroom, no skips and no reloads. This is a metadata projection for that copy.

A separate interrupted-save simulation kept the 93,793 recipes, shader containers, usage and legacy slow lists. It omitted the other histories and external profiles. With lazy compute off, replay recovered 424 exact masks from usage and 1,244 eligible compute keys, including 44 found only in the slow list. No evidence remained for the other 198 masks, so the known count was 94,217.

The [D3D12 restart test](../../crates/vint-gpu/src/pipeline/make.rs#L2876) reads a private copy in `VINT_LIST_BENCH_DIR`, including prior usage and mask files. Set `VINT_SHADER_REPLACE` to the built replacements and use a private writable `TEMP` outside the checkout. Run alone with `VINT_PRELOAD_THREADS=2`, once with `VINT_PIPELINE_SMOOTH=1` and once with `0`. Each run makes an empty temporary cache. The test submits no rendering commands and launches no game.

```powershell
cargo test --locked --offline -p vint-gpu --lib --features bench -- pipeline_learning_device_restart --ignored --nocapture --test-threads=1
```

Both modes built four states once, reused each on repeat requests, then loaded those four before encountering four more. Subsequent processes loaded all eight with zero builds, repaired one damaged blob with exactly one build and loaded all eight again. Another restart recovered all eight from use records plus a legacy slow compute key after losing the other histories. Disabling automatic mask replay gave six jobs and eight known keys. These checks establish reuse and accounting. They measure neither gameplay FPS nor the time spent in the driver's private cache.

## Smooth in the game on 15 December 2026

Two Windows release launches used an RX 9070 XT, the same private copy of a second cache, separate copies of the house save and the [same sequence of picture changes](frame-generation.md). Leave Compile unset to exercise Smooth, with `VINT_LAZY_COMPUTE=0`, no selected compute or mask profiles and no speculative target expansion. Both driver probes were warm. The startup scan resolved every listed shader. It recognised 1,136 distinct opening or slow compute requests including 112 slow keys. The first scan recovered 17 of those outside the normal usage list.

| Measurement | Initial copy | Restart |
|---|---:|---:|
| Resolved base recipes | 93,800 | 93,801 |
| Exact mask variants queued | 602 | 602 |
| Known pipelines at input | 94,402 | 94,403 |
| Finished jobs at input | 93,045 | 93,047 |
| Time from first log line to input | 29.44 s | 9.72 s |
| Host creations using a blob through exit | 3,773 | 4,417 |
| Builds without a blob through exit | 650 | 0 |
| Missing / damaged / refused entries | 573 / 0 / 77 | 0 / 0 / 0 |

The first launch encountered driver version mismatches (`0x887e0002`) and missing entries. It added one base recipe, 14 used keys and eight drawn keys. The priority file retained two compute keys and 73 mask parents. The restart matched all 75, with no new builds, refusals or write failures through shutdown. Both queues drained. The priority file stayed byte-identical. The 73 parents are already in the 602 exact variants. Neither the 75 matches nor the 4,417 host creations are additional jobs to count on the OSD.

These runs verify recovery and reuse for one scene. File system and driver caches also warm between launches. Do not attribute the timing difference solely to the selection change, extrapolate it to unseen areas or use it to estimate FPS. The periodic reports showed zero dropped draws from missing pipelines and zero dropped indirect executions. See the [live checks and diagnostics](frame-generation.md) for runner and log digests.

## Why a warm launch can be quicker

The installed VINT 2026.12.09.3 used matching render targets to schedule 13,753 speculative variants in its 13 December session. Input was released 29.77 s after the first log line. VINT 2026.12.13.1 made that broad preload opt-in and added usage filtering. VINT also [prioritises matched compute keys](../../crates/vint-gpu/src/pipeline/make.rs#L1577). The [earlier exact-mask trial](lighting.md) reduced waits without establishing a sustained FPS improvement. Automatic replay targets repeat stalls and can increase startup time and committed memory.

The two earlier VINT house launches reported no speculative variants, 69 matched compute keys and 15.98 and 9.44 s to input. In the second run the first blob report recorded 3,151 host creations from blobs and zero misses or rejections. The runs used a [warm driver identity](lighting.md) and different histories from the installed version. This comparison does not isolate a change in the cost of reading a blob. Check the executable name and driver probe before comparing timings. Keep test caches private and respect [save isolation](walking.md).
