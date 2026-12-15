---
id: "baseline"
title: "RX 9070 XT warm PC baseline and copy queue comparison"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["rdna4","performance","frame-time","texture","warm-cache","queue","copy","baseline","submission"]
symbols: ["Host::texture_send","Host::copy_send_on_graphics","VINT_COPY_ON_GRAPHICS","VINT_FRAME_CSV"]
---

# RX 9070 XT warm PC baseline and copy queue comparison

**Keep the current default for now.** The direction of the walking p99 change reversed between pairs. On this short route measured CPU texture work was usually below one millisecond. One long interval warrants following the presenting thread through the end of a reporting window. A GPU dependency can still affect the next frame without a long CPU wait.

## Test identity

On 2026-12-13, Windows build 26100, Ryzen 9 5950X, 32 logical processors, 32 GB RAM, Radeon RX 9070 XT, driver 32.0.32029.2010. Title ID `7952987A`, image BLAKE3 `b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93`. [Build](runtime.md) at `7f9a303`, Rust 1.100.0 MSVC from PATH (repository pin 1.98.1 unavailable). D3D12 Agility 1.621.0. The installed older SDK did not start the new build.

| Binary | Build command from checkout | SHA256 |
|---|---|---|
| Stock | `cargo build --locked --release -p jaxe` | `92686c28d61a648fa28f09979f8fe56ef6fed713bfd2604f709ac035b45a3490` |
| Instrumented | `cargo build --locked --release -p jaxe --features bench --target-dir target/bench` with [raw timing extension](capture.md) | `5ab9b4f2b94c32c35e1e016d8662a93589670039c64f4bfab8f7c27679032bfd` |

- Series X profile, 60 Hz target, borderless SDR, tearing allowed. The display reported to the title was 2560×1440. The initial window swap chain was 3840×2160. FSR 4.1.2 reported maximum render 1712×960 and maximum upscale 2560×1440. No per-frame render-size record. Frame generation, Anti-Lag, mods and performance overlay off. Info logging for both builds.
- Eight recording threads, eight storage workers, `VINT_ASYNC_COMPUTE=0` (second direct queue), `VINT_FEED_DIRECT=1` (174 MiB GPU upload heap confirmed), `VINT_SHADER_OPT=200959`, `VINT_PIPELINE_SMOOTH=1`, `VINT_LAZY_COMPUTE=0`. All bench processes enabled `VINT_PERF_LOG=1`, `VINT_FRAME_CSV=1` and `VINT_CARD_CLOCK=1`. `VINT_GPU_TIMING` absent.
- A uses the separate copy queue. B sets `VINT_COPY_ON_GRAPHICS=1` for [host buffer and piece uploads](../../crates/vint-gpu/src/host.rs#L8082). Confirmed [routing log](../../crates/vint-gpu/src/host.rs#L276) on B and its absence on A. [Texture submission](../../crates/vint-gpu/src/host.rs#L8681) is a separate path. Identical bench executable and environment across variants except the switch and test data/input paths.

## Cache and scene control

Copied the installed shared cache to an isolated test tree (202,765 files, about 5.2 GiB). Used fresh copies of one save and settings per run. No writes to the installation were needed. The new build had many misses. With only 22 recorded uses, a menu warm-up took about 8½ minutes and the initial world load then spent minutes making compute pipelines on demand. Exclude these launches.

To carry forward actual usage from the older release, validated five [opening-scene key sets](../../crates/vint-gpu/src/pipeline/opening.rs#L24) by BLAKE3 and 32-digit hex format. With the test instance closed, appended 1,043 distinct previously observed IDs missing from the [usage list](../../crates/vint-gpu/src/pipeline/created.rs#L266) in the copy. This supplied evidence for [preload selection](../../crates/vint-gpu/src/pipeline/make.rs#L1353). It did not rename blobs or force acceptance. After further warm-up a release replay had 2,032 successful blob creations and zero misses at a startup snapshot. These stages changed cache contents, so their elapsed times do not isolate the benefit of importing IDs. See [cache checklist](streaming.md).

## Replay protocol

Run a fresh child with [live pad input](../../crates/vint-hle/src/modules/gameinput/script.rs#L1) in each new capture folder. Send A for 200 ms about 1.5 s after menu readiness. Wait for two consecutive reports with 5,200–6,900 draws and zero pipelines being made, then five seconds. Exit the leaning animation with left stick (0, 0.78) for 1.25 s, center for 4 s, walk (0, 1) for 4.6 s, center for 2 s, turn right stick (0.85, 0) for 2.12 s and center for 3 s.

1. Hold still for 17 s looking along the waterside deck toward the grill. Require both recent draw reports in 6,500–9,100. The wrong pose, leaning on the railing, produced around 10,500. Five starts failed this check in the final series. Keep them outside the scored population.
2. Walk toward the grill, back along the house and forward again. Hold left Y at +1 for 5.6 s, −1 for 6.7 s and +1 for 5.7 s. Center for 2 s.
3. Pan with right X at 0.65 for 17 s. On the final control center for 3 s, then repeat the pan for 605 s. The route exercises local camera and visibility changes. It cannot stand in for high-speed cross-map streaming.

Exclude 0.5 s at each phase edge, keeping only whole intervals. Frame time is the [title present interval](../../crates/vint-gpu/src/host.rs#L15948). FPS is count divided by summed intervals. Use a midpoint median and nearest index to `(n−1)q` for p95/p99. A budget miss means >17.167 ms with a 0.5 ms tolerance. Count >33.333 ms intervals separately. For one-second counters require both report timestamps inside the trimmed window. Keep individual runs separate.

## Warm comparisons

Order was release, A/B, B/A, B/A. Each value below is a median of three run statistics. The paired change is the median of the three B minus A differences. Negative time favours B. Times are in ms.

| Scene | A FPS | B FPS | A p50 / p95 / p99 | B p50 / p95 / p99 | Paired p99 change | Range of changes |
|---|---:|---:|---|---|---:|---|
| Still | 34.46 | 35.14 | 28.62 / 32.60 / 34.39 | 28.16 / 32.02 / 33.86 | −0.53 | −1.39 to +3.05 |
| Walk | 33.99 | 33.84 | 29.34 / 33.42 / 35.50 | 29.13 / 34.55 / 36.82 | +1.73 | −2.03 to +2.18 |
| Pan | 32.98 | 33.88 | 30.77 / 35.82 / 39.00 | 30.20 / 35.98 / 38.38 | −2.61 | −3.19 to +3.91 |

- Every walking interval missed the 60 Hz target. A and B had median rates of 124 and 191 intervals over 33.33 ms per minute, extrapolated from short captures. A walking p99 ranged from 34.64 to 38.25 ms. Pair changes were −2.03, +2.18 and +1.73 ms. The middle B walk drew 18% more than A. Even the two closer pairs disagreed. No reliable improvement.
- Walking [queue busy estimate](../../crates/vint-gpu/src/host.rs#L1664) fell on B in every pair (median 91.1% to 86.9%). This metric covers outstanding tracked work. It cannot price time saved on a copy fence. Median walking CPU time waiting on the GPU printed 0.00 ms on both routes. One A second averaged 0.62 ms. Median A local usage was 8,833 MiB against 15,419 MiB budget. These readings cannot exclude brief device waits or paging.
- The release build only has text windows. Comparing like-for-like **medians of complete report p99 values**, release versus A was 32.40 / 34.05 still, 34.20 / 35.20 walking and 37.25 / 36.20 panning. One stock run and variable workloads preclude a precise instrumentation cost. Walking release FPS was 34.1 in the sampled end buckets. Keep this separate from whole-phase FPS above.

## Texture submission and outliers

| Scene | A mean / p99 ms | B mean / p99 ms |
|---|---|---|
| Still | 0.306 / 1.479 | 0.288 / 1.316 |
| Walk | 0.472 / 1.782 | 0.477 / 1.773 |
| Pan | 0.660 / 2.508 | 0.614 / 2.638 |

The default walk logged ten calls per interval including empty calls. Median per-frame means were 0.012 ms collecting mip operations, 0.005 collecting events, 0.430 in shared processing and 0.024 on slots. [Shared processing](../../crates/vint-gpu/src/host.rs#L8690) includes recording, driver submission and cleanup. The broader text stage averaged about 0.68 ms in the median A walk report, including open-buffer work. The mip subcounters printed about 34 ops per frame and 0.04 ms recording. Their scopes overlap. See [interpretation](streaming.md).

A mean CPU texture time of 0.818 ms in the slowest 5% of default walking intervals warrants examining the shared section. The 100.0 ms outlier in `bay2A`, frame CSV line 5061, contained only 0.098 ms, preceded by 0.593 ms. A one-second report timestamp fell 95.1 ms after that gap began and the five-second report at 95.6 ms. The previous present was already counted. Inspect [work after counting](../../crates/vint-gpu/src/host.rs#L15964), thread scheduling, report collection, GPU fences and the next producer together. One overlap is insufficient to blame logging.

## Ten-minute stability control

The default pan covered 18,837 intervals in about 604 scored seconds, 31.19 FPS, p99 42.43 ms, maximum 153.09 ms. The first minute averaged 32.43 FPS, the fourth 30.36 and the last 30.78. Most of the change happened early. Local memory rose from 8,830 to 8,857 MiB against a 15,419 MiB budget. Nonlocal usage rose from 925 to 930 MiB. There is no evidence here of exhaustion.

- Comparing minutes 1–2 with 9–10 in the 8,000–9,999 draws/frame band, mean frame time went from 32.00 to 32.86 ms and time with neither tracked queue busy from 3.65 to 6.30 ms. Most of that idle increase was outside measured submitter work. In the 4,000–5,999 band, idle also rose while frame time changed by just 0.08 ms. More expensive views became common late in the run. Compare GPU execution duration, title scheduling and clock rates before attributing the change to a stall. Draw counts alone cannot match work.
- In the short tests all scored one-second rows reported zero dropped draws and indirect executions. One graphics pan sampled a pending pipeline. In the long control one second reported 1.7 dropped draws/frame and six rows had nonzero dropped indirect counts. The dropped-draw row ended at 19:18:57.471 UTC. No pipeline was pending in that snapshot. The largest gap in that row was 50.24 ms. Keep this run as a diagnostic and investigate missing work before using it to validate a fix.
- Across all instrumented phases, three of four gaps over 90 ms straddled a [one-second report timestamp](../../crates/vint-gpu/src/perflog.rs#L214). The 153 ms gap contained 0.369 ms of measured texture work. The timestamp comes after several [counter queries](../../crates/vint-gpu/src/perflog.rs#L203) and before output. Profile the [present-thread call](../../crates/vint-gpu/src/host.rs#L16161) and scheduling separately. This bench-only signal cannot explain earlier release freezes by itself. The [high-speed streaming case](streaming.md) needs its own capture.

## Local evidence and replay

From the parent workspace with the local lab available, run the audit against the saved hashes first. The comparison command regenerates the tables and digest list.

```powershell
python -B lab/audit.py
python -B lab/compare.py bay1retryR bay2A bay3retryB bay4B repeat1A repeat2B repeat3D
python -B lab/audit.py
```

The sibling lab holds the seven manifests, accepted commands and logged input times, frame files, short and sustained reports, phase tables, matched slow frames and controls. Maximum absolute stick duration error was 44.91 ms. SHA256 of the sorted JSON list of 47 capture digests was `19824a3c66771f54bf69cdd1ccfd3da4d13875a66bf4c6067cddb94a5a03ba80`. The seed digest list SHA256 was `1fb0f45c993f23017dc454fe6d67b131e3200d62cd2a6797894f283a79792e84`. Logs, binaries, saves and caches stay outside this repository. All comparisons use the warm PC reference.
