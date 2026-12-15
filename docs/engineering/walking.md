---
id: "walking"
title: "Indoor route and launch budget"
kind: "runbook"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["walking","house","normal speed","route","benchmark","save isolation","input","frame time"]
symbols: ["VINT_HOUSE_WALK","VINT_DRIVE_BENCH","VINT_INPUT_LIVE","VINT_DATA_DIR","track_walk","Pad","route_metrics","VINT_PIPELINED_PICKS"]
---

# Indoor route and launch budget

Use the ordinary controller for one living room to front hall round trip. Keep it separate from both the earlier [deck baseline](baseline.md) and the [45 m/s flight](flight.md). A short walk measures everyday motion with modest streaming. It cannot establish a long-session hitch rate.

## Count and isolate the runs

- This is the only routine route. Record **one clean baseline**, then a **separate profile** of that build. Run up to **three trials per optimisation** against the accepted baseline. Reserve each launch exclusively before starting it. A failed trial consumes its slot. Test only one change per comparison. Promote only repeatable wins with intact rendering, then capture another profile of the new baseline. Earlier flight and setup data stay separate.
- For each launch create a new private folder. Copy the complete independent seed directory into its `data` subfolder. Verify source and seed file hashes before and after. Avoid hard links and directory junctions to saves. Keep the title installation, caches, evidence and copies outside the checkout.
- Use the same release bench executable, driver identity and warm pipeline history for both arms. Use the [strict trained preset](lighting.md), eight recording workers, adaptive mips, dedicated copy, FSR 4.1.2 Quality at 2560×1440 and generation off. Keep frame timestamps, the card clock and performance log on. Disable timed screenshots and detailed traces for scoring. Use `game.upscaler_mode` set to `quality` in the [run manifest](../../tools/route_report.py#L106). The numeric scale field is retained only for archived flight reports.

## Start a walk

Use the [tracking mode](trace.md) with `VINT_DRIVE_BENCH=1`, `VINT_HOUSE_WALK=1`, `VINT_DRIVE_MANUAL=0`, `VINT_DRIVE_GOD=0`, no node and no automated taps. Point `VINT_DRIVE_DIR` at the private folder, `VINT_DRIVE_DONE` at its `done.txt`, `VINT_DATA_DIR` at its `data` and `VINT_INPUT_LIVE` at its initially empty `pad.txt`. Store those effective settings as strings in the `env` object of `manifest.json`. Wait for [track.csv](../../crates/vint-hle/src/benchfly.rs#L454) to contain current samples, then run from the checkout.

```powershell
python -B tools/house_walk.py <private-run-folder>
```

The [setup](../../tools/house_walk.py#L290) checks the deck position, turns toward the house, approaches the handle and presses Y. It checks alignment after the animation and steers into the living room. This uses the live pad only. There is no warp or vehicle. Setup is unscored. If alignment fails, inspect the track and use `--start handle`, `--start threshold` or `--start living` only at that verified position in the same live process. After the start marker exists a second circuit is refused. In an abandoned run, centre both sticks and use the private `finish` file to end tracking.

The [recorder](../../tools/house_walk.py#L326) allows seven seconds to settle indoors and writes the start marker exclusively. The [driver](../../tools/house_walk.py#L379) corrects sideways drift from the tracked position and velocity, walks down the passage and returns immediately. It centres the sticks on exit. Check the three times and one circuit in `walk.json`, then verify the terminal reason `house walk ended`. The [validator](../../tools/house_walk.py#L105) requires both crossings, 5–10 seconds per crossing, mean speed 0.80–1.45 m/s, cross-track error within 0.95 m, plausible floor height, monotonic samples and no discontinuity. The private setup recording contained a 15.12 m circuit in 14.45 s with 0.44 m maximum error. It was used to calibrate the route.

## Score

Use every present ending after the start sample through the return sample. Recompute the route from `track.csv` including both endpoints. Exclude setup, post-roll, waiting at the door and the flight from this population. Report the sample count, reciprocal mean interval, [1% low FPS](../../tools/route_report.py#L50), p95, p99, maximum, over-budget fraction and counts of flagged telemetry buckets. Weight per-frame fields in complete one-second buckets by the estimated frame count. Keep path distance, duration, speed and cross-track error with the performance results. Report every failed launch and any change in camera or workload. Score only completed walks. Calculate the 1% low as 1,000 divided by the mean of the slowest ⌈N / 100⌉ intervals in milliseconds. This differs from the reciprocal of p99. A single pair cannot establish repeatability.

## Setup and reference frames

The [jamb correction](../../tools/house_walk.py#L250) is limited to the previously observed position, heading and floor. After each [input](../../tools/house_walk.py#L213) check a fresh sample and release both sticks. The starting pose must also clear the chair before settling. Unexpected movement stops the setup. A new marker blocks additional attempts after timing starts.

In a bench build, `VINT_HOUSE_REFERENCES=1` asks for one [full-size SDR image](../../crates/vint-gpu/src/capture.rs#L276) during the seven-second settle and one during post-roll. Leave `VINT_CAPTURE` off. Check the first image write precedes the start time and the second request follows the end. Match the log frame numbers to the PNGs. The tracker numbers title updates and the images use the presentation counter. Compare room geometry, surface detail, shadows, reflections, HUD and major artifacts. Camera drift and temporal variation limit exact pixel comparisons. Apply the [same recorder window](../../tools/gpu_profile.py#L27) to graphics, copy, barrier, producer, synchronisation and overlap traces. Keep timed profiles separate from clean FPS.

The unscored approach can use a lateral correction for the observed near miss at the edge of the door interaction area, including a point just inside the radial tolerance. Inside the house the outer edge of the table has a separate short correction. The target and input controller from `walk-start.json` through the final crossing are unchanged. Only a matching starting pose, fresh positions and normal controller input are valid. If automatic positioning stops before the marker, verify the pose in the same session before continuing. Never restart the walk after the marker.

## Archived worker comparison

Three indoor launches in the first campaign covered one setup and two scored walks. Both scored runs used manual corrections at the door before settling. Start positions differed by 0.10 m, headings by 7.6 degrees. Paths were 14.19 and 14.27 m at 1.04 and 1.05 m/s. See [worker results](idle.md). This pair predates the fresh indoor baseline.

## Compare like positions

Use `python tools/house_match.py <control-folder> <trial-folder>` on complete private recordings. It validates each primary [score](../../tools/route_report.py) and returns the whole walk plus a [fixed-distance comparison](../../tools/house_match.py). Compare the same 6.30 m outbound and back, using interpolated boundary times between tracking samples. Present ends at shared boundaries count once. Keep the full walk as the primary result even with a hitch. The leave-worst-out rate only shows sensitivity to one extreme sample. Check the two directions separately, and report differences in pose, draw calls and GPU clock. See the [indoor investigation](indoor.md).
