---
id: "walking"
title: "Indoor walk and matched comparisons"
kind: "runbook"
revision: "d924736df567bcc434adc4189cb5973ffbbfbd2a0992b079f56c510fe11fee9f"
tags: ["walking","house","normal speed","route","benchmark","save isolation","input","frame time"]
symbols: ["VINT_HOUSE_WALK","VINT_DRIVE_BENCH","VINT_INPUT_LIVE","VINT_DATA_DIR","track_walk","Pad","route_metrics","VINT_PIPELINED_PICKS","Pad::find_start","abba","walk_build","VINT_ALIAS_SHARE","vram_saved_mb","VINT_PGO_VIRAGE"]
---

# Indoor walk and matched comparisons

For a first check of descriptors, copies, uploads, command recording or queue ordering, run the [automated workload](workload.md) without launching the title. Use `--mode screen` for an indicative gameplay FPS comparison and `--mode score` for settled confirmation and visual checks. Both modes automate launch, movement, measurement and shutdown.

Use the ordinary controller for one living room to front hall round trip. Keep it separate from both the earlier [deck baseline](baseline.md) and the [45 m/s flight](flight.md). A short walk measures everyday motion with modest streaming. It cannot establish a long-session hitch rate.

## Count and isolate the runs

- Use this route for routine comparisons. Before launching, check the private ledger for comparable controls and prior failures. Reserve each launch exclusively and record its purpose, build and outcome, including failed starts. Honour explicit campaign limits. The historical three-trial cap applied to earlier campaigns. Stop when the decision is clear or further runs would repeat an unresolved setup problem.
- Compare the accepted control with one coherent candidate, which may span multiple subsystems. Reuse a clean control only when its executable digest, workload, settings, hardware, driver and warm state still match the intended control. Refresh it if uncertain or if conditions drift. Record both executable names, hashes and [startup probes](lighting.md). Renaming the binary can cool the driver cache even with pipeline blobs present.
- Start with a matched pair to screen the change. Check that the intended path ran. Investigate mismatches before repeating. For promotion, repeat with reversed order to check drift and compare with control variation. Keep profiles and setup outside clean scores. See the [decision criteria](plan.md).
- For each launch create a new private folder. Copy the complete independent seed directory into its `data` subfolder. Verify source and seed file hashes before and after. Avoid hard links and directory junctions to saves. Keep the title installation, caches, evidence and copies outside the checkout.
- Use the same release bench executable, driver identity and warm pipeline history for both arms. Keep eight recording workers, adaptive mips, dedicated copy, FSR 4.1 and frame generation off. Keep frame timestamps, the card clock and performance log on. Disable timed screenshots and detailed traces for scoring. Record the named upscaler mode in the [run manifest](../../tools/route_report.py#L133). The numeric scale field is retained only for archived flight reports.

## One command per attempt

The optional [runner](../../tools/house_run.py) uses Python 3.11 or later on Windows. It stages a copy, records inputs and digests, starts the trusted release bench executable, waits for tracking, uses automatic setup and one unscored return, closes that process normally and checks the original saves and seed even after failed launches. The default `--preset 4k-native-pro` selects [PS5 Pro graphics](launcher.md), 3840×2160, FSR Native AA, a 60 FPS cap, Smooth frame pacing and [expanded F9](osd-typography.md). The [runner](../../tools/house_run.py) sets `frame_pacing=smooth` in the copy and `VINT_FG_SCHEDULER=smooth` in the process. It keeps complete compilation (`VINT_PIPELINE_SMOOTH=0`). Both reference pictures include the OSD outside the timed interval. Check FRAME PACING on the panel and the render and output sizes in the diagnostic trace.

All indoor presets use the [same 60 FPS cap](../../tools/route_report.py) and frame generation off. The runner writes the cap to the independent settings copy and `VINT_FRAME_RATE`, records `fps_cap` in new manifests and checks the loaded options for gameplay. Conflicting rate overrides are rejected. Read `fps_cap` and `near_cap` separately from measured FPS in `screen.json` and `score.json`. A result within 1 FPS of the cap cannot establish further headroom. Historical runs without the new field remain readable.

The [shared Pro defaults](../../crates/vint-game/src/ps5_pro.rs) run on the Series X device model. The runner clears explicit values for the 50 Pro graphics fields in the independent copy, including local ray-traced shadows and both motion blur parameters. Otherwise an older seed can force VRS on and change volumetric lighting and timecycle quality. Native AA takes precedence over the Pro Balanced default. The [scorer](../../tools/route_report.py#L180) checks the console argument, runtime settings and panel startup, and rejects logged Smooth worker failures. Use `--preset 4k-native` to reproduce the initial Series X 4K walk without changing its detail overrides.

For the earlier RX 9070 XT [comparison](indoor.md), pass `--preset 1440p-quality` on every command including precompile. This selects FSR Quality at 2560×1440 with Immediate pacing and no startup overlay. Archived unlabelled runs keep that interpretation. Compare only runs of the same preset. All presets now use render memory sharing on the 16 GB test machine. Add `--set VINT_ALIAS_SHARE=0` to reproduce the earlier separate allocations. The [reversed comparison](../../tools/house_match.py#L99) includes the per-run frame-weighted local VRAM means and `vram_saved_mb`, the control mean minus the trial mean in MiB. Compare these with the budget samples in the performance CSV. Use manual setup below for other hardware or capture settings.

Use absolute paths. Stage the executable as `vint.exe` with the same DLLs, shader replacements and `fsr` directory for both arms. Supply the complete independent data tree as `$seed`, the live saves folder as `$saves` and the trained `pipelines` directory as `$history`. The [output guard](../../crates/vint-core/examples/walk_build.rs) runs before staging. Keep the new run folders and dedicated cache separate from each other, the inputs and the checkout.

```powershell
$shared = @('--exe', $exe, '--history', $history, '--cache', "$lab\walk-cache", '--preset', '4k-native-pro')
python -B tools/house_run.py "$lab\warm" @shared --mode precompile
$walk = $shared + @('--game', $gameExe, '--seed', $seed, '--saves', $saves)
python -B tools/house_run.py "$lab\control-1" @walk --set VINT_UPLOAD_SPANS=0
python -B tools/house_run.py "$lab\trial-1" @walk --set VINT_UPLOAD_SPANS=1
```

Use a new folder name for each invocation. Each folder is the record of that attempt, including failures. Precompile takes no save or game executable. The cache starts at a fresh path, restores the eight history files before each launch and retains translations and pipeline blobs. Use this cache only for the comparison. Keep precompiling, playing and compiling VINT separate from clean measurements.

The [runner](../../tools/house_run.py#L65) explicitly enables partial uploads and [heap packing](streaming.md). Compare `--set VINT_VRAM_PACK=0` and `--set VINT_VRAM_PACK=1` using the same binary to isolate the residency changes.

The default mode writes `score.json` after a completed walk. Review warnings, workload and images before repeating the pair in reverse order. Use `--mode profile` for a separate diagnostic walk or `--mode train` with an instrumented executable for the CPU build procedure below. Use `--set VINT_NAME=number` for numeric options or `--set "VINT_SHADER_TUNE=$selection"` for a local [shader selection](shader-translation.md). The runner passes its own recorded environment to the child and omits inherited VINT switches. The [scorer](../../tools/route_report.py) rejects training snapshots and diagnostic modes. Screen and profile manifests include the source seed hash before the runner edits the private settings. For [sampled hardware work](gpupasses.md), pair a profile with `--set VINT_DRAW_WORK=1` with an ordinary profile on the same executable, seed and history.

For a private offline [compute comparison](lighting.md), add `--set "VINT_ANALYSE_COMPUTE=$ids"` to each precompile. The [runner](../../tools/house_run.py#L203) accepts one to 32 different lowercase, 16-digit hexadecimal IDs separated by commas. Capture is confined to precompile mode. Match the saved root signatures and select the actual translated programs before comparing compiler output.

If a single driver compile outlasts the normal 60-second idle timeout, a bench [precompile](../../crates/vint-gpu/src/pipeline/make.rs) can use `--set VINT_PRECOMPILE_IDLE_SECONDS=480`. The runner accepts 60–600 seconds in precompile mode only. The timer resets on progress. Deferred work still fails the run. Recheck the full history with the measured executable before starting the walk. This option has no effect on gameplay startup.

## Screen real gameplay FPS on the first circuit

Use `--mode screen` to test a build with real game presents before committing to a settled comparison. The [runner](../../tools/house_run.py#L240) launches the game, waits for tracking, drives the usual first circuit with automatic pad input, releases the stick early on the return and checks the resting position. It stops there. This skips the second settle, reference images and scored circuit. Startup and the approach from the save still take time. Keep the original save, independent seed and cache precautions above.

Use the same private arguments as above. The standard target is sustained 60 FPS at 3840×2160 with FSR Native AA and frame generation off. Precompile with the same preset first. For a change controlled by a switch, run once per arm with the following commands.

```powershell
$screen = $walk + @('--mode', 'screen')
python -B tools/house_run.py "$lab\screen-a" @screen --set VINT_UPLOAD_SPANS=0
python -B tools/house_run.py "$lab\screen-b" @screen --set VINT_UPLOAD_SPANS=1 --compare "$lab\screen-a"
```

The [screen scorer](../../tools/house_screen.py#L30) checks the recorded turn and the first return crossing 25 cm earlier than the normal walk. It uses the same [present intervals and performance checks](../../tools/route_report.py#L227) as the full walk. A failed setup, incomplete recording, cold startup, flagged work or failed save verification invalidates the attempt. Review `screen.json` for FPS, 1% low, p95, draws, route and startup checks. The ordinary scorer and ABBA tool reject these runs.

`--compare` recomputes the control from its raw files. The [input check](../../tools/house_screen.py#L56) requires two screen runs with matching seed digest, effective settings, history, cache location and game arguments. It lists changed environment keys and reports FPS, p95 and draw deltas. Check hardware, driver, image settings and the intended switch changes separately. A mean at or above 59 FPS in either arm triggers a warning about the 60 FPS cap. Confirm small differences, pacing, visual quality and default changes with the full walk and reversed order.

### How closely the first circuit tracked the settled walk

On 27 December 2026 we [replayed](../../tools/house_screen.py#L101) two private archives from the [RX 9070 XT indoor trials](indoor.md). Of 71 first-circuit markers, three had no completed walk and 20 failed recording, mode, startup or workload checks. The remaining 48 were paired within each launch, using every present ending inside each interval. These are historical warm release bench captures with frame generation off. The combined input SHA-256 was `99267322cbb5c8ffb9850dbcf66dbe947cfc88aba9682b0252a27a5dac7bf303`. Reproduce with the two parent directories or check the change in one existing reversed comparison.

```powershell
python -B tools/house_screen.py $archive1 $archive2
python -B tools/house_screen.py --abba $control1 $trial1 $trial2 $control2
```

| Preset | Paired runs | Median absolute FPS difference | Worst absolute difference | Median time between circuit ends |
|---|---:|---:|---:|---:|
| 1440p Quality | 42 | 1.17% | 4.16% | 22.32 s |
| 4K Native AA, Series X | 1 | 0.10% | 0.10% | 22.24 s |
| 4K Native AA, PS5 Pro | 5 | 0.60% | 4.28% | 22.71 s |

Differences use the settled FPS as denominator. At 1440p the signed median was −0.21% and the 90th percentile of absolute differences was 3.53%. In the earlier 1440p recording and shader comparison the [first circuit gain](../../tools/house_screen.py#L92) was 4.76% against 6.43% settled. The 4K Pro memory sharing comparison gave 39.80% against 36.91%. The circuit gap describes time inside the captures. Total launch savings remain unmeasured. The two circuits share a process, camera history and cache, and the 4K sample is small. These observations do not establish independent run variation, a universal error bound, equivalent tail latency or a conversion to gameplay FPS elsewhere.

## Start a walk

For a separate [VRAM recovery](memory.md) diagnostic, add `--card-budget 8192` to a gameplay command. This imposes an 8192 MiB cap inside VINT and records it in the manifest. It does not reduce the Windows budget. Use `--set VINT_PURGE_FRAME=2500` without a cap to exercise manual recovery on the same route. Exclude both diagnostics from clean timing comparisons.

Use the [tracking mode](trace.md) with `VINT_DRIVE_BENCH=1`, `VINT_HOUSE_WALK=1`, `VINT_DRIVE_MANUAL=0`, `VINT_DRIVE_GOD=0`, no node and no automated taps. Point `VINT_DRIVE_DIR` at the private folder, `VINT_DRIVE_DONE` at its `done.txt`, `VINT_DATA_DIR` at its `data` and `VINT_INPUT_LIVE` at its initially empty `pad.txt`. Store those effective settings as strings in the `env` object of `manifest.json`. Wait for [track.csv](../../crates/vint-hle/src/benchfly.rs#L529) to contain current samples, then run from the checkout.

```powershell
python -B tools/house_walk.py <private-run-folder>
```

The [setup](../../tools/house_walk.py#L472) checks the deck position, turns toward the house, approaches the handle and presses Y. It checks alignment after the animation and steers into the living room. This uses the live pad only. There is no warp or vehicle. Setup is unscored. If alignment fails, inspect the track and use `--start handle`, `--start threshold` or `--start living` only at that verified position in the same live process. After the start marker exists a second circuit is refused. In an abandoned run, centre both sticks and use the private `finish` file to end tracking.

For repeat runs from an unmodified seated or deck spawn, use `python -B tools/house_walk.py <private-run-folder> --start auto --settle-route` once the tracker has fresh samples. The [automatic start](../../tools/house_walk.py#L450) watches for a recognised pose, position stability and advancing frames for up to 70 seconds before any controller action. It refuses previously used input or an existing attempt. It never retries after starting the approach.

Before the first sofa input, a stable, advancing pose that gained only 1–12 frames in 600 ms gets another 200 ms to clear the same 12-frame threshold. A stalled or moving pose still fails immediately. This accommodates [lighting counter captures](rt-lighting.md) before the measured route. Reviewed against `970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a`.

For a save already seated on the [indoor sofa](../../tools/house_walk.py#L353), use `python -B tools/house_walk.py <private-run-folder> --start sofa` after the player settles. The controller checks the seating line, height, heading and advancing frames before pressing X. It turns the camera and uses the left stick to clear the sofa. On the outside approach it turns the camera partway back to clear the corner of the chair. The [turn length](../../tools/house_walk.py#L116) follows the exit heading within 0.28–0.54 seconds. Include the narrow outside corner over 1.00 m left of centre at headings of at least 66 degrees. From 0.85 m left of centre with the same approach heading and distance checks, [steer from travel](../../tools/house_walk.py#L124) even when the camera turn is unnecessary. After that turn or a sidestep it [corrects camera drift](../../tools/house_walk.py#L138) from successive position samples. For the sidestep only, release the stick on the measured crossing near the passage centre and allow room to coast. Stop after 36 checks spaced 60 ms apart if the crossing is missing. Check for a fresh sample after coasting. When still over 3 m from the start and facing 25 to under 66 degrees, turn back towards the hall for at most 0.56 s before moving forward. During the approach the camera can turn beyond 90 degrees. Keep steering relative to the observed direction, with 14 cm of clearance at the chair that fades out before the start. It allows one sideways correction near the start. If the chair obstructs the approach, stop and record the setup failure. This path uses the same living-room start limits, settling time, recorder and route validator as entry from the deck.

If getting up from the sofa leaves the camera facing different walls, use `--settle-route` on **both** arms of a new comparison. It uses the same pad and the same passage for [one unscored return from the hall](../../tools/house_walk.py#L511) before either reference, writing `walk-setup.json` exclusively. On this approach only, centre the stick 25 cm earlier to allow for coasting. The regular start test, settle period, timed turns, scoring and endpoint checks stay unchanged. Never mix scores with and without this approach. Check that the opening camera, workload and cache state match even with this option.

The [recorder](../../tools/house_walk.py#L528) allows seven seconds to settle indoors and writes the start marker exclusively. The [driver](../../tools/house_walk.py#L570) corrects sideways drift from the tracked position and velocity, walks down the passage and returns immediately. It centres the sticks on exit. The [driver and route validator](../../tools/house_walk.py) compare each recorded coordinate with the same inclusive front or return boundary as the independent scorers. Subtracting the two world positions before applying the 35 cm tolerance could miss an exact boundary by one sample. The [edge test](../../tools/test_house_walk.py) includes the front turn, normal return and early first-circuit return. No route tolerance, timing window or scoring check was relaxed. Check the three times and one circuit in `walk.json`, then verify the terminal reason `house walk ended`. The [validator](../../tools/house_walk.py#L159) requires both crossings, 5–10 seconds per crossing, mean speed 0.80–1.45 m/s, cross-track error within 0.95 m, plausible floor height, monotonic samples and no discontinuity. The private setup recording contained a 15.12 m circuit in 14.45 s with 0.44 m maximum error. It was used to calibrate the route.

## Score

Use every present ending after the start sample through the return sample. Recompute the route from `track.csv` including both endpoints. Exclude setup, post-roll, waiting at the door and the flight from this population. Report the sample count, reciprocal mean interval, [1% low FPS](../../tools/route_report.py#L51), p95, p99, maximum, over-budget fraction and counts of flagged telemetry buckets. Weight per-frame fields in complete one-second buckets by the estimated frame count. Keep path distance, duration, speed and cross-track error with the performance results. Report every failed launch and any change in camera or workload. Score only completed walks. Calculate the 1% low as 1,000 divided by the mean of the slowest ⌈N / 100⌉ intervals in milliseconds. This differs from the reciprocal of p99. A single pair cannot establish repeatability.

The [scorer](../../tools/route_report.py#L51) reports `over_60hz_pct` for the percentage of present intervals longer than 16,667 µs. The threshold rounds up to the timestamp resolution so an ideal 60 Hz sequence passes. This counts long intervals, not missed display refreshes. The [reversed comparison](../../tools/house_match.py#L117) averages the two percentages in each arm. Keep the 33.33 ms and hitch figures alongside it.

## Setup and reference frames

The [jamb correction](../../tools/house_walk.py#L304) is limited to the previously observed position, heading and floor. After each [input](../../tools/house_walk.py#L267) check a fresh sample and release both sticks. The starting pose must also clear the chair before settling. Unexpected movement stops the setup. A new marker blocks additional attempts after timing starts.

In a bench build, `VINT_HOUSE_REFERENCES=1` asks for one [full-size SDR image](../../crates/vint-gpu/src/capture.rs#L277) during the seven-second settle and one during post-roll. Leave `VINT_CAPTURE` off. Check the first image write precedes the start time and the second request follows the end. Match the log frame numbers to the PNGs. The tracker numbers title updates and the images use the presentation counter. Compare room geometry, surface detail, shadows, reflections, HUD and major artifacts. Camera drift and temporal variation limit exact pixel comparisons. Apply the [same recorder window](../../tools/gpu_profile.py#L26) to graphics, copy, barrier, producer, synchronisation and overlap traces. Keep timed profiles separate from clean FPS.

The unscored approach can use a lateral correction for the observed near miss at the edge of the door interaction area, including a point just inside the radial tolerance. Inside the house the outer edge of the table has a separate short correction. The target and input controller from `walk-start.json` through the final crossing are unchanged. Only a matching starting pose, fresh positions and normal controller input are valid. If automatic positioning stops before the marker, verify the pose in the same session before continuing. Never restart the walk after the marker.

## Profile-guided CPU builds

Use this when the same recording or submission path is costly across many frames. The compiler instruments the host executable. Only the bench training build has the [counter snapshot](../../crates/vint-hle/src/benchfly.rs#L483). An ordinary bench build has no LLVM profile calls. Compare a matched uninstrumented control and guided build using the same checkout, Rust compiler, explicit target, features and executable name. Preserve both binaries and SHA-256 digests. Keep training, validation and scoring on independent save copies.

Use the [walk build helper](../../crates/vint-core/examples/walk_build.rs) from the workspace root. Set `VINT_PGO_DIR` to a fresh, absolute directory on a volume supporting hard links outside any checkout. Use a different directory for each training profile. Set `VINT_TRAIN_DIR` to the completed training run's private drive directory and `VINT_PROFDATA` to a matching `llvm-profdata.exe`. Verify the LLVM version with `rustc -vV` and the tool's `--version`. The pinned Rust toolchain provides it through `llvm-tools-preview`.

The helper applies the [output guard](../../crates/vint-core/src/policy.rs) before creating private outputs and sets the target compiler flags only in its Cargo child. It builds the locked x86_64 MSVC target with `--offline --release -p vint --features bench` and an explicit target directory per mode. Start in a clean compiler environment. Avoid percent signs in paths because LLVM interprets patterns. The helper never launches the title.

```powershell
cargo run --offline --locked -p vint-core --example walk_build -- baseline
cargo run --offline --locked -p vint-core --example walk_build -- train
```

Use each build's `x86_64-pc-windows-msvc/release/vint.exe` with the same private runtime files. Warm the control first. After editing translator sources, use the ordinary build's [precompile command](../../apps/vint/src/main.rs#L244) with the intended private cache and runtime settings before training. Check the resulting queue and warm driver probe separately. A warm driver can still coincide with a complete translation rebuild, and the [instrumented translator can spend minutes on it](indoor.md). Run the training build with the same settings, `VINT_HOUSE_REFERENCES=1` and a fresh drive directory. Keep `LLVM_PROFILE_FILE` unset or point it to the private discard folder. The tracker resets counters when it sees `walk-start.json` and snapshots to `walk.profraw` after the circuit on `walk-after`, before requesting the second reference. Its poll interval and the short settle before the marker extend beyond the precise scored window. Do not score this run. Require a complete `walk.json`. The LLVM file writer can warn about a later dump overwriting the snapshot. VINT requests a single dump. Check the merge and function counts before using it. Keep raw files, merged profiles and private binaries out of releases.

```powershell
cargo run --offline --locked -p vint-core --example walk_build -- merge
cargo run --offline --locked -p vint-core --example walk_build -- use
```

The merge checks for a nonempty walk report and raw profile, shows the merged counters and refuses to overwrite an existing `walk.profdata`. Verify the route separately. The `use` command consumes that snapshot on subsequent iterations. Preserve each binary before rebuilding the same mode. Retrain after substantial path changes and record stale counter warnings.

Use only the timed snapshot as input. An exit profile includes setup and shutdown. Before drawing a throughput conclusion, check the [indoor results](indoor.md) and use a fresh timing series.

## Train on the VIrage track

**Status on 29 December 2026:** one full track was recorded at 1440p with FSR Quality on the PS5 Pro preset, with Smooth+ and frame generation off. All seven passes completed and the merged profile covers 3,288 functions. Its effect on frame rate has not been measured.

[VIrage](https://github.com/VIrage-bench/VIrage) ends the title with `TerminateProcess`, which skips LLVM's exit dump. The [training hook](../../crates/vint-gpu/src/pgo/virage.rs) registers VIrage's pre-exit callback after the [mod loader](../../apps/vint/src/mods.rs) loads its DLL. It resets the counters at the first present with 500 draws, so start-up is left out, and saves them in the callback. VIrage allows five seconds for this. Only exit code 0 leaves a `virage.complete` marker. Settling and moves between the seven passes are included. Ordinary builds contain none of this.

1. Set `CARGO_PROFILE_RELEASE_DEBUG=0` and build the trainer with `python -B tools/build_vint.py --prepare`. Warm the cache with an ordinary build of the same commit first, because the instrumented translator is slow.
2. Create a fresh folder outside the checkout. Run VIrage's full `virage-reference` track with that trainer, `--env-prefix VINT_`, `--runs <folder>/runs` and `VINT_PGO_VIRAGE=<folder>`. The track has 10 min 23 s of flight and takes about 13 minutes on an ordinary build. The trainer's streaming waits were longer. Two tracks were rejected about 133 s into the 150 km/h drive for passing VIrage's limit of 2 s. For the recording only, put a `virage.ini` with `[VIrage]` and `max_streaming_pause_ms = 0` in the mods folder. The launcher ignored the matching environment variable. Never lift the limit for a scored run.
3. Run `python -B tools/build_vint.py --learn <folder>` on the same commit with the same build options. The [import](../../tools/build_vint.py) requires the exact trainer digest and all seven passes. It accepts VIrage's `contaminated` state, because background load does not change execution counts. The sparse merge leaves functions the track never reached, such as most shader translation, without a profile instead of marking them cold.

A learned profile is tied to its trainer, so a new commit or version stamp returns to the generated training. Compare the learned build with the generated one from the same commit, in separate output folders, in the order generated, learned, learned, generated. Use it for releases only if both learned runs beat both generated runs with intact pacing.

### Reuse a profile for release builds

`--learn` prints the merged file's path. Copy it to a private folder under the same name, which is its SHA-256. Then build any later commit with:

```powershell
python -B tools/build_vint.py --profile C:/private/<sha256>.profdata
```

This skips the trainer. It stops if the file is missing, lies inside the repository or no longer matches its name. It never falls back to the generated training.

LLVM discards the counts of functions whose control flow changed and reports each one. The helper adds up those counts and stops before replacing the runner when they exceed 5% of the profile. That limit is provisional. Renamed functions are dropped without a report, and the profile file does not name its LLVM version, so record again after large renderer changes or a compiler update.

Cargo profile settings are part of the crate ids in function names. A trainer and a build with different `CARGO_PROFILE_RELEASE_DEBUG` values share no names, and LLVM then ignores the profile silently. Release builds set it to `0`, so set it for `--prepare` too. The helper compares the ids and refuses a mismatch. On 29 December 2026 the ids did not depend on the checkout folder, path remapping or the version stamp.

Keep profiles out of commits and releases. Others cannot reproduce the exact release executable without the private file. Building from source keeps using the generated training.

## Archived worker comparison

Three indoor launches in the first campaign covered one setup and two scored walks. Both scored runs used manual corrections at the door before settling. Start positions differed by 0.10 m, headings by 7.6 degrees. Paths were 14.19 and 14.27 m at 1.04 and 1.05 m/s. See [worker results](idle.md). This pair predates the fresh indoor baseline.

## Compare like positions

Use `python tools/house_match.py <control-folder> <trial-folder>` on complete private recordings. It validates each primary [score](../../tools/route_report.py) and returns the whole walk plus a [fixed-distance comparison](../../tools/house_match.py). Compare the same 6.30 m outbound and back, using interpolated boundary times between tracking samples. Present ends at shared boundaries count once. Keep the full walk as the primary result even with a hitch. The leave-worst-out rate only shows sensitivity to one extreme sample. Check the two directions separately, and report differences in pose, draw calls and GPU clock. See the [indoor investigation](indoor.md).

For a pair repeated in reverse order, run `python -B tools/house_match.py --abba <control-1> <trial-1> <trial-2> <control-2>` on the four completed clean directories. The [comparison](../../tools/house_match.py) recomputes presentations and flagged buckets. It rejects repeated folders, mixed approaches, different recorded histories or game settings, and changes within an arm. It reports changed variable names, build digests, each walk, each arm's equal-run means and FPS range, and eight ordered section differences in milliseconds. Negative section differences favour the trial. Check that any between-arm differences were intended. The `startup` array also reads each `err.log` for the 256-sample driver probe and final pipeline counts. It flags missing evidence, cold probes, missing or refused blobs, unfinished holds and possible device loss without removing timed frames. Review the warnings, seed hashes, actual settings and both images separately. Continue recording unsuccessful attempts.

## Capture GI and reflection comparisons

Use two fresh private sibling folders with the same independent seed, release bench, cache, preset and renderer flags. Precompile both variants, then use [the runner](../../tools/house_run.py) with `--mode pictures`. Add only `--set VINT_HUSTLER_GI=1 --set VINT_HUSTLER_REFLECTIONS=1` to the second run. This mode requests full-resolution PNGs with `VINT_PICTURE_CAPTURES=1` and hides the overlay. It does not produce a score. Keep all logs, images and comparison outputs outside the checkout.

The [driver](../../tools/house_walk.py) waits for each complete PNG before requesting another. It takes ten samples at spawn, ten in the room, six during a right-stick pan and eight after releasing the stick. The captures can slow motion and are spaced several frames apart. The pose in `pictures.json` is sampled at request time, the frame number comes from the completed PNG. They do not establish identical cameras or simulation ticks.

Run `python -B tools/house_pictures.py <control-folder> <trial-folder> <private-parent>/compare.html`. The [comparison](../../tools/house_pictures.py) verifies matching run settings, input metadata, seed digest, source verification, resolution and sequence. Keep the offline [viewer](../../tools/house_pictures.html) beside both folders. Click a detail to magnify both images, step through samples and use Wipe when the viewpoints agree. Compare surfaces within each run before attributing differences to temporal filtering.
