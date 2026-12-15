---
id: "gameplay"
title: "Recording and analysing a play session"
kind: "runbook"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["profiling","1% lows","hang","stutter","recording","F9","F10","performance"]
symbols: ["play_profile::toggle","play_profile::mark","play_profile::shutdown","StorageJob","pipeline_wait","analyze"]
---

# Recording and analysing a play session

## Record an incident

Use **F10 → HUD → Start performance profile** or **Shift+F9** in a normal release build. The controller shortcut for F10 is View + Menu. Close the menu to resume playing. F9 can stay hidden. Its [compact and full panels](../../crates/vint-gpu/src/overlay/perf.rs#L358) show elapsed recording time and the last marker. The [HUD actions](../../crates/vint-hle/src/settings/menu.rs#L1515) and [keyboard shortcut](../../crates/vint-hle/src/modules/gameinput.rs#L485) use the same [recorder](../../crates/vint-gpu/src/play_profile.rs#L212).

Press **Ctrl+F9** or select **Add marker** after a hitch. A [marker](../../crates/vint-gpu/src/play_profile.rs#L199) labels the point where input resumed. Note what you saw, particularly the seconds before the marker. Stop with the same shortcut or **Stop and save profile**. The [launcher](../../launcher/Tools.cs) opens `logs\profiles` from **Tools → Performance captures**. Each recording has a separate `play-*.jsonl` file. Keep the original file even after a crash. Recording requires no Python and uploads nothing. There are no images, input logs, paths or save contents in the profile.

## Read a profile

Run these from an extracted package using Python 3.10 or newer. A directory selects the most recently modified capture. Include the profile digest, release, settings, scene, marker and selected interval with findings.

```powershell
python tools/play_profile.py logs/profiles
python tools/play_profile.py logs/profiles --mark 1 --radius 10
python tools/play_profile.py logs/profiles --start 20 --end 80 --json
```

The [reader](../../tools/play_profile.py#L281) separates title frames and swap submissions. Average FPS divides the count of valid intervals by their combined duration. The 1% low is the reciprocal of the mean duration of the slowest rounded-up one percent. It needs at least 100 intervals. The 0.1% low needs 1,000. The nearest-rank p99 time answers a different question. Use title intervals to compare simulation/render throughput with frame generation on or off. Swap timing measures calls, not actual scanout.

The default report excludes intervals touching F10, a background window or a gap in the sequence numbers. A long uninterrupted interval is valid evidence. Use `--include-menu` or `--include-background` to investigate those transitions. A trailing partial JSON row after a crash, an absent footer, discarded samples, HRESULT failures and a stall still open at the end all limit interpretation. An unfinished last interval cannot supply a measured duration.

## Trace a hitch

1. Check [frame boundaries](../../crates/vint-gpu/src/host.rs#L15945), [host deltas](../../crates/vint-gpu/src/host/play.rs#L64), swap results, generation state and which counter stopped advancing. Check [generated submissions](../../crates/vint-gpu/src/dlssfg.rs#L1332) separately.
2. Compare the [writer's stall ticks](../../crates/vint-gpu/src/play_profile/record.rs#L192) with the last good title and swap timestamps. A long pause with no thread scheduling or disk progress can leave no further evidence. A startup gap before the first frame is outside the FPS population.
3. Join pending work and cache counters to [pipeline requests](../../crates/vint-gpu/src/pipeline/make.rs#L729) and [storage jobs](../../crates/vint-hle/src/modules/dstorage.rs#L676). Inspect the slow frames, present latency, pacing, CPU waits, submission depth, residency and sampled VRAM. Multiple workers can wait concurrently. Adding those durations to frame time double-counts overlapping work. Treat coincidences as leads.
4. Confirm the candidate on a copied save using the [controlled indoor route](walking.md) and a [separate detailed trace](capture.md). Queue timing is only available when already enabled. This recording does not insert GPU fences or force timestamps.

## File and shutdown behaviour

The versioned header defines the frame columns. Monotonic timestamps are relative to recording start. The [writer](../../crates/vint-gpu/src/play_profile/record.rs#L290) owns formatting and disk I/O. Its queue is bounded and dropped messages are counted. Normal flushes target 250 ms, with forced flushes at markers. A stalled title produces samples roughly twice per second while the writer can run. The file has a soft limit near 256 MiB. [Shutdown](../../crates/vint-gpu/src/play_profile.rs#L286) has a bounded drain. A forced exit can lose the last buffered rows.

Initial validation on a copied indoor save at 1440p with FSR 2× frame generation produced a manual-stop file with 358 title frames, 605 swap records and one marker, and an exit file with 190 title frames and 380 swaps. Both reported zero lost records. This was a background functional check. A 639.5 ms title gap overlapped several mesh pipeline requests, which is a lead for timing analysis. It did not establish causation or a new performance baseline.

The renamed release candidate (`090305f228b2a11a4fe7799a495648fb4fb3e11c57f59fde03590567523a5495`) was tested at 1440p FSR Quality on a separate copy with frame generation off. The driver probe measured 0.4 ms over 256 cached compute pipelines and reported `cold=false`. F10 produced a manual-stop file with one marker and 649 frames (`8f22448d60f54204eafceb22cd9fcb1314c5e4d56440612a59e624d28f9afe4d`) and an exit file with 225 frames (`441a5f403210b956418038292835d0814da3d69ea43af8515e1d849702248c1c`). Swap counts matched title frames and neither file lost events.
