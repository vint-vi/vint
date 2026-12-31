---
id: "frame-generation"
title: "FSR presets and frame generation"
kind: "source"
revision: "e204d0662922db57e4f315346dc7d2698c7cbcf5b3cbd98e6da7372e223d0fef"
tags: ["FSR 4","frame generation","F10","AMD","presets","resolution","Native AA","Quality","interpolation"]
symbols: ["GameLink","LaunchPlan","UpscalePreset","preset_size","ask_preset","ask_line","Preference","pinned_version","Made","FSR_RUNS","fsr_version","swap_chain_size","startup_area","smooth_fsr_launch","tick_begins","VINT_PACE_TRACE","VINT_SWAPCHAIN_OUTPUT","VINT_FSR_SWAPCHAIN","hdr_generation_can_pause_resize_and_resume"]
---

# FSR presets and frame generation

See [full renderer generation](full-renderer.md#fsr-4-inputs-and-presentation) for the native direct queue, frame inputs and limitations. The following sections cover regular VINT.

## Temporal history

The [FSR dispatch](../../crates/vint-gpu/src/fsr.rs) forwards the same effective reset to [generation](../../crates/vint-gpu/src/framegen.rs) that the upscaler received, including a reused runtime's reset. A missing list, missing required input or failed dispatch schedules another reset. Output size changes, field of view jumps over 0.35 radians, camera translation over 25 world units or forward-axis dot product below 0.5 also cut history. The camera checks require finite unit axes and matching field of view. A dynamic render-size change alone leaves history intact.

Look for `FSR temporal inputs` on bench resets and every 600 evaluations. A 1440p Quality test showed changing jitter, unit motion scale, pre-exposure 1 and sharpening 0.2. Neither reactive nor transparency/composition masks were requested at the sampled dispatches. Test particles, thin geometry and panning with generation off and on using the same scene. These observations do not establish the cause of persistent softness.

## Find the effective resolution

Output resolution, the preset and the generation provider are separate choices. [Overview and Display](../../launcher/Options.cs) edit the same `UpscaleQuality` entry. The [launcher mapping](../../launcher/GameSettings.cs) sends it to `upscaler_mode` in the [Picture menu](picture-menu.md). The desktop launcher imports a subsequent menu change on return unless the player made a newer launcher edit. The stored tokens `Profile` and `native` display as Auto and Native AA. On the full renderer Ultra Quality is `render_scale = 77`.

The [settings table](../../crates/vint-game/src/settings.rs#L403) uses named ratios. Five are [AMD's published presets](https://gpuopen.com/manuals/fsr_sdk/techniques/super-resolution-ml/) and Ultra Quality keeps the 1.3 ratio from earlier FSR versions. The [renderer](../../crates/vint-gpu/src/upscale.rs#L363) takes the new preset at a frame reset and rounds each axis to the nearest multiple of 16 without exceeding the output. Auto follows the output height. Through 1080 it uses Native AA, from 2160 it uses Performance and in between it uses Quality. The game renderer uses its own path.

| FSR preset | Output divided by | Actual input for 2560 × 1440 |
|---|---:|---:|
| Native AA | 1.0 | 2560 × 1440 |
| Ultra Quality | 1.3 | 1968 × 1104 |
| Quality | 1.5 | 1712 × 960 |
| Balanced | 1.7 | 1504 × 848 |
| Performance | 2.0 | 1280 × 720 |
| Ultra Performance | 3.0 | 848 × 480 |

The title’s fractional render scale is hidden. Its internal `scaling_mode` can only request full size when upscaling is off. Numerical preset values and the old monitor and free-scale overrides are no longer accepted. They could pin 1920 × 1088 on a 1440p display while the file said Quality. The [indirect dispatch check](../../crates/vint-gpu/src/indirect.rs) retains the display-size bound even when a lower preset is active, because a later switch can select Native AA.

For a new measurement verify `max_render` and `max_upscale` in the most recent active upscaler log, the render and output sizes in F10 and the tested preset. The title can use a distinct 3840 × 2160 presentation surface for its UI. Old reports describe their recorded build and dimensions. Avoid inferring internal pixels from the swap chain, screenshot dimensions or a historical preset label.

## Output-sized presentation

The [presenter](../../crates/vint-gpu/src/host.rs) now caps the maximum title plane dimensions at the [configured output](../../crates/vint-gpu/src/dxgi.rs) by default. Both dimensions must shrink by the same ratio. Smaller pictures and different aspect ratios keep their existing buffers. The configured mode can differ from the physical monitor. To compare with the original size at reviewed base `970d428`, put `VINT_SWAPCHAIN_OUTPUT=0` in the [launcher's advanced switches](../../launcher/Tools.cs) and restart.

For 1440p Quality, interpolation still receives a 2560 × 1440 scene with a 1712 × 960 render input. The [plane pass](../../crates/vint-gpu/src/planes.rs) samples the original 3840 × 2160 UI into the 2560 × 1440 destination for originals and for [manual generation](../../crates/vint-gpu/src/framegen.rs). With the AMD swap chain, VINT passes the scene before plane composition alongside the composited original so the SDK can distinguish the interface. Composed captures also follow the destination. The offscreen `hdr_plane_readback` test checks 3 × 3 opaque markers at the corners and inside the UI against 2 × 2 output blocks and checks the surrounding PQ scene. Thin strokes and translucent edges still need comparison on the display.

Use the [DXGI counters](capture.md) in both runs, with identical HDR, 60 FPS cap and Smooth FSR 4 2× settings. Check for the active generation context before scoring any interval. Compare menu text, HUD alignment, motion and the monitor's live frame rate counter. A smaller destination reduces the number of output pixels but does not guarantee variable refresh or a frame rate improvement.

### Borderless startup and variable refresh

When the work area covers the whole primary monitor, [initial window placement](../../crates/vint-hle/src/modules/lifecycle.rs) reserves two logical pixels at each edge on a borderless launch. This leaves a real size change when the [window thread](../../crates/vint-gpu/src/host.rs) expands the original window to fill the display after attaching DXGI. The final client area fills the monitor. The inset only affects startup geometry. Windowed launches and smaller work areas retain their old placement.

On one RX 9070 XT and AW2726DM with an auto-hidden taskbar, the original framed window already filled the screen before the transition. Changing only the style left the display running at 240 Hz. Changing the initial bounds allowed variable refresh. This identifies a reproducible trigger on this system. The driver's internal decision remains unknown. See the [gameplay measurements](capture.md#dxgi-refresh-counters).

## Select the generation provider

[AMD’s sample](https://gpuopen.com/manuals/fsr_sdk/samples/super-resolution/) documents distinct upscaler and interpolation versions. VINT leaves generation off by default. The 2× option adds a displayed picture between rendered frames. A [play profile](gameplay.md) counts game frames and swaps separately. Use generation off for the [indoor benchmark](walking.md).

The launcher offers one FSR 2× choice. It imports either older version-specific name as automatic selection. [Direct](full-renderer.md#fsr-4-inputs-and-presentation) tries FSR 4.x then 3.1.x and shows the active version in F9. The following table describes the standard runtime and its legacy INI values.

| Frame generation | `frame_gen` in settings.ini | Requested provider |
|---|---|---|
| Off | `off` | Disabled |
| FSR 2x (Auto) | `fsr 2x` | AMD selection or launch preference |
| FSR 4 2x | `fsr 4 2x` | 4.x |
| FSR 3.1 2x | `fsr 3.1 2x` | 3.1.x |

The [launch plan](../../launcher/LaunchPlan.cs) sets `VINT_FRAME_GENERATOR=fsr` and `VINT_FRAME_GENERATION=2x` for FSR 2×. Auto on older GPUs retains a 3.1 preference. An explicit `VINT_FSR_FG_VERSION` in advanced settings supplies the launch preference for Auto. The upscaler's `VINT_FSR_VERSION` and `fsr_version` setting remain independent. The launcher can select FSR to supply the inputs needed by generation. XeSS generation requires enabling it at launch.

The [live choice](../../crates/vint-gpu/src/framegen.rs#L176) enters the [feature key](../../crates/vint-gpu/src/framegen.rs#L794). Changing between FSR families replaces the generation context and resets the interpolation history even at the same resolution. [Provider selection](../../crates/vint-gpu/src/fsrfg.rs#L121) matches whole version components. A missing or rejected pin falls back to AMD's selection. Read the active provider from the newly created context in the [HUD](../../crates/vint-gpu/src/overlay/perf.rs#L1504) or `FSR frame generation: context made` in the log. An offered version alone proves only availability. An unsuccessful creation leaves original frames available.

## Displayed FPS cap

The [launcher](launcher.md), F10 `frame_rate` and `VINT_FRAME_RATE` use total displayed frames per second. The [title clock](../../crates/vint-gpu/src/frame.rs) multiplies the display interval by the active group size. A 60 FPS cap is 16.67 ms per picture. At 2×, 3× and 4× the render targets are respectively 33.33, 50 and 66.67 ms. A 75 FPS cap at 2× means 37.5 rendered FPS. The title setting retains the output number so that a live generation change does not rewrite it. A slower title request can still limit throughput.

The clock rechecks [generated pictures](../../crates/vint-gpu/src/framegen.rs) and [XeSS presentation status](../../crates/vint-gpu/src/xefg.rs) when scheduling a tick. Fallback to originals restores 1× pacing. Intel manages spacing within its swap chain. Immediate uses the selected display interval within a generated group. The [manual Smooth clock](../../crates/vint-gpu/src/framegen/smooth.rs) keeps fixed spacing while capped, rebases on target changes and resumes at arrival after a miss. Zero leaves pacing uncapped. The interval estimates below describe playback without a fixed cap. These deadlines are scheduling targets. Verify actual return times with a separate capture. Historical trials below used the earlier rendered-frame cap.

## Smooth scheduling without generation

Use F10 → Picture → Frame pacing to switch live. The [preference](../../crates/vint-gpu/src/pacing.rs#L119) supports Immediate, Smooth, [Smooth+](frame-generation.md#smooth-scheduling-by-game-time) and [EngineHook](full-renderer.md#frame-pacing). The [expanded F9 line](../../crates/vint-gpu/src/overlay/perf.rs#L1519) reports the last path used, including Immediate on synchronous readbacks, Intel swap chains, unsupported generators and worker failures.

With generation off, the [native worker](../../crates/vint-gpu/src/pacing.rs#L288) delays the DXGI call after submitting the usual back-buffer copy. Only one present may be outstanding. The [presenter drains it](../../crates/vint-gpu/src/pacing.rs#L255) before resize, reading the next buffer index or switching generators. This allows the next render to overlap the wait. The clock targets half a render interval up to 16 ms, with a hard deadline limit of twice that target. A gap over 250 ms resets the clock and presents immediately. These are scheduling parameters. No in-game variance or input latency comparison was run for this path.

## Smooth scheduling by game time

Smooth+ (`VINT_FG_SCHEDULER=smooth+`, or `frame_pacing = smooth+`) shows each picture a slowly changing reserve after the game began simulating it. The title moves its world by the [real time between frames](../../crates/vint-loader/src/frame_rate.rs), so giving pictures the spacing of their starts keeps on-screen motion in step with the clock while the frame rate drifts. Smooth instead evens out arrivals, which can separate the display interval from the distance the world moved. Smooth+ needs no cap. The adaptive pacing experiments do not affect it. It is off by default. It takes effect at the next start: chosen in F10 during a session that began without it, it behaves as Smooth.

[Starts are followed to their presents](../../crates/vint-gpu/src/motion.rs) by hook and token: the in-game tick after any Anti-Lag hold, the render thread's frame begin, the origin wait that makes the token, then the token in the present's plane. A picture without a start, such as a menu, uses Smooth's clock with generation off and an ordinary present on the AMD swap chain. Manual FSR 2× always uses Smooth's clock. The reserve follows the 95th percentile of the last 30 times from a start to the card finishing the picture, at most 16 ms over their median, moving by up to 3% down or 6% up per frame. A hold is limited to three quarters of the period and 20 ms. Time a frame spent waiting on our own queue is left out of the measurement. A step or start-to-finish time over 250 ms starts the clock again and shows the picture at once.

A present runs behind everything sent earlier to its swap chain's queue. On the graphics queue, a held picture would also wait for the next frame's work, so the first version kept even call times but was no better on screen. Where Smooth+ is on as the swap chain is made, the chain belongs to a [high-priority direct queue](../../crates/vint-gpu/src/present_queue.rs) of its own. The picture is composed on the graphics queue into a texture, then copied to the back buffer on the present queue behind a fence. The copy's completion is when the picture is ready. Generation dispatched inside the AMD swap chain's Present runs on that queue too, and the graphics queue waits for it before the next preparation.

With generation off the native worker waits for the copy and holds the DXGI call. On the AMD swap chain the [pacer thread](../../crates/vint-gpu/src/framegen.rs) does this for the prepared pair, or the title's next present does if it comes first, and the SDK still spaces the two flips. Resizes and live upscaler changes drop a held pair. Switching to Smooth or Immediate during play keeps the present queue.

On 29 December 2026 four recorded runs of 28 December (RX 9070 XT, 1440p Quality, generation off, Immediate, cap 60 never reached) were replayed offline, taking each frame's start as the previous present. The recorded intervals stand in for real start times. Differences between displayed and game intervals over 4 ms fell from 16–20% of frames under the uncapped Smooth clock to 5–6% in two city flights, with a mean hold of 7.4–8.0 ms against 12.4–12.7 ms. Two indoor walks had none in either arm, with holds of about 2.4–2.6 ms against 11.0–11.2 ms. Display intervals themselves stay uneven, more so than with Smooth. The replay has no GPU completion, queue feedback or generated pictures.

In-game checks the same day used the same machine at 1440p Quality with the PS5 Pro profile, on the built-in city flight, each about 104 seconds. The error is the change in displayed time, from PresentMon, minus the change in game start time. The shares are of frames off by more than 4 ms and 8 ms, and the delay is the median from start to the original picture's display.

| Case | Flights | Over 4 ms | Over 8 ms | Delay |
|---|---:|---:|---:|---:|
| FSR 2×, cap 80, Smooth | 3 | 17.7–20.2% | 4.7–6.0% | 88–90 ms |
| FSR 2×, cap 80, Smooth+ held on the graphics queue (dropped) | 2 | 21.3–28.9% | 5.9–11.4% | 90–93 ms |
| FSR 2×, cap 80, Smooth+ | 2 | 11.1–11.5% | 2.1–2.2% | 98–99 ms |
| FSR 2×, cap 80, HDR10, Smooth | 1 | 19.7% | 5.2% | 92 ms |
| FSR 2×, cap 80, HDR10, Smooth+ | 1 | 10.3% | 2.2% | 99 ms |
| Generation off, Immediate | 1 | 26.0% | 8.1% | 66 ms |
| Generation off, Smooth | 2 | 24.9–29.5% | 7.5–9.5% | 66–68 ms |
| Generation off, Smooth+ | 1 | 11.4% | 4.3% | 75 ms |

Real FPS was 33.5–34.3 in every Smooth and final Smooth+ flight. The HDR10 pair ran the released code, the other Smooth+ rows an earlier build of the same path. With generation off, display intervals stay slightly more uneven than with Smooth. One 786 ms pause in the Smooth+ flight without generation matched a 705 ms mesh pipeline creation. Not checked: other cards, a window resize during play, long sessions and input delay at the controller.

For an in-game check use a bench build with `VINT_PACE_TRACE=1`, which writes `pace-<pid>.csv` to the private working directory, then run `python -B tools/pace_report.py <csv>`. The [report](../../tools/pace_report.py) gives motion error unpaced, as planned and at Present return, and compares the measured starts with a title timer step read when the tick begins and returns. The timer is one of [seven known](../../crates/vint-loader/src/frame_rate.rs) and its role is not established. Present return is not scanout: use PresentMon's displayed times and animation error as well.

## Smooth scheduling for FSR 2×

Smooth is the default in [Display](launcher.md) and in the runner. `VINT_FG_SCHEDULER=immediate` turns it off. On eligible launches the [FidelityFX DX12 swap chain](../../crates/vint-gpu/src/fsrfg/swapchain.rs) owns presentation. This requires an AMD adapter with tearing support, an available version 4 swap chain, FSR 2× Smooth requested at creation, and no conflicting Intel swap chain or explicit FSR 3.1 preference. The [generation path](../../crates/vint-gpu/src/framegen.rs) checks that the scene matches the window and that the interface can be supplied correctly. The [frame generation context](../../crates/vint-gpu/src/fsrfg.rs) prepares the inputs on the graphics queue. The SDK calls back during Present to generate one picture and schedules the two flips. The presenter fences this work after Present and disables generation before native frames, feature replacement and resize. See [AMD's pacing overview](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/docs/techniques/frame-interpolation-swap-chain.md#driver-assisted-frame-pacing).

With Anti-Lag 2 enabled, [VINT](../../crates/vint-gpu/src/antilag.rs) marks the end of rendering once per rendered frame. The proxy receives the persistent DX12 context and an enable flag before each pair via [AMD's swap chain private data](https://github.com/GPUOpen-LibrariesAndSDKs/AntiLag2-SDK/blob/main/README.md#fsr-3-frame-generation-support). The SDK reports the two picture types at presentation. VINT clears the flag on pause and skips duplicate manual signals. The manual scheduler still sends only the end marker by default. For a controlled comparison use `VINT_AL2_FG=end` to suppress only the proxy's picture types, or `none` to suppress both signals. Neither switch disables the frame-start update. See the [display measurements](capture.md#borderless-hdr-gameplay-27-december-2026).

Use `VINT_FSR_SWAPCHAIN=0` and restart to force manual presentation. This also remains available for unsupported configurations, including a launch with generation off followed by enabling it in the menu. The Immediate path shows the first generated picture as soon as it can. The manual Smooth [clock](../../crates/vint-pacing/src/smooth.rs#L133) initially delays that picture by one estimated render period and schedules the original half a period later. On a missed deadline the first picture is due immediately. Without a fixed cap, the clock retains its period estimate, clips the smoothed title interval to ±25% of that period and applies one eighth of the difference. This limits a single update to ±3.125%. The clock rebuilds a depleted reserve by extending a pair by up to 6.25% and drains excess by shortening a pair by up to 12.5%. Both halves of each pair use the same spacing. At 40 rendered FPS the target additional delay is about 25 ms.

The manual [queue](../../crates/vint-gpu/src/framegen.rs#L1360) rotates two sets of generated, original and interface textures. The producer can wait for the older pair before writing its textures again. Copies and draws retain graphics queue order and fence retirement. The [pacer](../../crates/vint-gpu/src/framegen.rs#L2160) waits outside the lock and rechecks the queue. Fallback or disabling generation drains buffered pictures in order. Resize discards pending pictures as before. Other generators use their existing paths.

For a separate bench profile set `VINT_FG_TIMING=1` in both arms. The [recorder](../../crates/vint-gpu/src/framegen/smooth.rs#L43) writes `fg-<pid>.csv` in the private working directory. It flushes every 32 returns, so leave post-roll. Use `python -B tools/fg_report.py <control> <smooth>` on [completed walks](walking.md) with FSR 4 2× explicitly enabled in both arms. Keep the normal generation-off score separate. The [reader](../../tools/fg_report.py) uses wall time for route boundaries and monotonic times for variance and delay from entry to VINT generation presentation through DXGI Present return. This includes generation submission, queueing and the API call. Controller sampling, earlier rendering and scanout are outside that measurement.

A successful proxy call with `proxy_generated=1` records one accepted original and one confirmed generation. The [reader](../../tools/fg_report.py) leaves individual flip times unavailable on that path. Use PresentMon for displayed intervals, and check DXGI and the monitor separately. Do not duplicate a timestamp to estimate pacing.

The [slowdown regression](../../crates/vint-pacing/src/smooth.rs#L440) exercises the turn from the previous second trial. The [report](../../tools/fg_report.py) includes median, P95, P99 and maximum arrival-to-return delay for originals and generated pictures separately.

For a hardware smoke test point `VINT_FSR_PATH` at the approved FSR 4 runtime. Run `cargo test --locked --profile iterate -p vint-gpu --lib --features bench fsrfg::swapchain::tests::hdr_generation_can_pause_resize_and_resume -- --ignored --exact --test-threads=1`. The hidden DX12 window exercises a native frame between generated frames at two sizes. A separate [plane readback](../../crates/vint-gpu/src/planes.rs) checks composition. Neither test measures physical refresh. See [gameplay evidence](capture.md#dxgi-refresh-counters).

### Driver calls and resource lifetime, 27 December 2026

At reviewed base `970d428`, the changes in 2026.12.27.4 follow the [AMD initialization sequence](https://github.com/GPUOpen-LibrariesAndSDKs/AntiLag2-SDK/blob/main/ffx_antilag2_dx12.h). [Initialize](../../crates/vint-gpu/src/antilag.rs#L54) in disabled mode and require S_OK. The simulation thread applies the requested mode before input. A refused transition waits for a change of request. A status lookup cannot turn the driver on. Gate end markers and proxy registration on the accepted mode. The proxy owns the frame-type markers for its flips.

The title's submission fence can complete before the generator's separate lists. [D3D12 does not retain command list references](https://learn.microsoft.com/en-us/windows/win32/direct3d12/recording-command-lists-and-bundles#reference-counting). Keep the [source scene, every UI plane and prepared inputs](../../crates/vint-gpu/src/framegen/retirement.rs) through the final generator fence, including the proxy work submitted during Present. Treat [UINT64_MAX](https://learn.microsoft.com/en-us/windows/win32/api/d3d12/nf-d3d12-id3d12fence-getcompletedvalue) as device removal. A failed queue signal after submission or a failed [drain](../../crates/vint-gpu/src/framegen.rs#L1381) during reset, resize or teardown stops the session before resources can be recycled. An incomplete drain times out after two seconds. These changes address known hazards. A device-hung report alone cannot establish which work faulted.

### Input timing trials

Reviewed at `970d428` on 28 December 2026. Starting with 2026.12.28.1, fast polling and late sampling are on by default. The Anti-Lag limiter remains off. To reproduce the earlier control set `VINT_INPUT_FAST=0;VINT_INPUT_LATE=0` in the launcher overrides. Set either switch to zero independently to isolate the other. Restart between trials. Keep the output cap, reserve and Anti-Lag settings fixed.

- `VINT_INPUT_FAST=1` changes the [GameInput worker](../../crates/vint-hle/src/modules/gameinput.rs) sleep from 8 to 2 ms. The separate rumble worker stays at 8 ms. Processing and scheduler delays add to these periods.
- `VINT_INPUT_LATE=1` requests a fresh poll from the [simulation hook](../../apps/vint/src/hooks.rs) after the driver update. The [request](../../crates/vint-hle/src/modules/gameinput/refresh.rs) uses a single queued ticket and a 500 µs wait budget. Publication precedes callbacks. A busy queue or timeout lets simulation proceed with the latest available reading. Scheduling can overshoot the budget.
- `VINT_AL2_LIMIT=1` asks [Anti-Lag](../../crates/vint-gpu/src/antilag.rs) for half the even output cap while Smooth is generating pairs on the AMD proxy. After an accepted mode and successful update, the [event clock](../../crates/vint-gpu/src/frame.rs) leaves the final 10% of the interval, at most 2 ms, to the driver for normal gameplay. The display target stays unchanged. Measure actual cadence because driver acceptance alone cannot establish enforcement.

On a release bench build set `VINT_INPUT_TIMING=1`, `VINT_LOG=info`, `VINT_REFRESH_STATS=1` and `VINT_FG_TIMING=1` in all arms. Use [fg_report.py](../../tools/fg_report.py) on the separate FG captures with a verified walk or a timed sweep. Pad age runs from the start of host pad polling to the game's current pad read, including unchanged states. Refresh wait includes the time until the polling worker publishes or the caller gives up. The live script reader has its own cadence. Neither metric measures physical input to scanout. Use [fg_display.py](../../tools/fg_display.py) with PresentMon v2 metrics to check both flips.

#### Camera sweeps, 28 December 2026

Release bench SHA-256 `fa6b5f78858177ad9dc285e688a0bdbb315defdc784dacf5ebf979ae9eb76d70`, RX 9070 XT, 1440p Quality SDR borderless, FSR 4 2× Smooth, swap chain 4.0.0, 80 FPS output, reserve and Anti-Lag on. Use the 1440p indoor settings with these overrides, a new copy of the seated save per launch and the same precompiled cache. After tracking starts, press X for 200 ms, wait six seconds, then alternate right stick X between +0.7 and −0.7 every four seconds for four cycles. Record those 32 seconds in `time.json`. Capture the process with PresentMon 2.6.1 using `--date_time --v2_metrics --track_frame_type`. The table follows capture order. All times are ms.

| Trial | Mean / p95 pad age | Real FPS / 1% low | Real p95 | Display p95 / p99 / max | Draws |
|---|---:|---:|---:|---:|---:|
| Control A | 4.430 / 8.430 | 39.97 / 34.92 | 25.35 | 25.99 / 26.78 / 32.64 | 6574 |
| Fast + late A | 0.620 / 0.984 | 40.00 / 39.49 | 25.18 | 25.57 / 26.65 / 28.89 | 6691 |
| Fast + late + driver limit | 0.557 / 0.809 | 39.95 / 30.10 | 26.21 | 26.47 / 28.12 / 48.53 | 6480 |
| Fast + late B | 0.622 / 0.940 | 40.00 / 39.37 | 25.17 | 25.90 / 26.73 / 28.19 | 6661 |
| Control B | 4.506 / 8.351 | 40.00 / 39.15 | 25.19 | 25.69 / 26.78 / 28.10 | 6560 |
| Late only | 0.676 / 1.003 | 40.00 / 39.45 | 25.17 | 25.45 / 26.55 / 30.04 | 6567 |
| Fast only | 1.465 / 2.641 | 39.97 / 36.40 | 25.21 | 25.32 / 26.62 / 53.98 | 6704 |

The two combined runs averaged 3.85 ms fresher samples at the game read. Their refresh requests averaged 0.17 ms with 32 misses in 2561 requests. Both controls and both combined runs were cap limited. Draws averaged 1.7% higher with the changes. The single late-only trial came within 0.06 ms of the combined mean and missed 33 of 1280 refreshes. Repeat late-only against the combined defaults to assess the extra polling cost.

No dropped displays or Anti-Lag errors were recorded in these sweeps. The long display intervals in all arms preclude a claim of steady 12.5 ms delivery. The limiter reached the rate but had the worst display p99, lowest 1% low and a 13.34 ms peak driver update. Leave it off. Before reconsidering, check a reversed pair at 60 output with reserve fixed and measure physical input to display. The first precompile lacked replacement shaders, an earlier walk rejected the sofa position and a separate launch stopped progressing during loading and timed out on suspension. All three were excluded.

### Experimental pacing reserve

[Experiments → FSR pacing reserve](launcher.md#experiments) is off by default. For a direct launch use `VINT_FG_RESERVE=1`. Only capped Smooth FSR 2× on the AMD proxy uses this [clock](../../crates/vint-gpu/src/framegen/reserve.rs). For output interval T, set the first deadline to entry plus min(4 ms, T). For each further pair, advance the previous deadline by 2T and clamp it between the new entry and entry plus min(4 ms, T). A late entry goes straight through. Changing the cap, pausing the proxy or disabling the experiment resets the schedule.

VINT [waits once](../../crates/vint-gpu/src/framegen.rs#L1275) immediately before the proxy Present, subtracting time already spent preparing the pair. The SDK still spaces both pictures. OS scheduling can overshoot the remaining budget. This trades possible input delay for tolerance of short variations in render time. It cannot sustain 30 real FPS during longer slowdowns. See [offline replay and display checks](capture.md#moving-frame-generation-checks) before evaluating the trade.

### Original Smooth scheduling check, 24 December 2026

Release `vint.exe` with `--features bench`, SHA-256 `4c19f65e35e14115af4979881d3c892e4b27250911f0658f45140b1bc0872e61`, ran all five completed walks on an RX 9070 XT. Settings were SDR borderless 2560 × 1440, Quality 1712 × 960, FSR 4.1.2 with interpolation 4.0.2, 60 FPS title cap, Anti-Lag 2 and even pacing on, eight recording workers, dedicated copy, adaptive mips, Complete compilation, AMD first-lane and exact mesh count workarounds, shader options 200959, controller only and mods off. Frame CSV, card clock and performance log were on. GPU pass timing was off. Each process loaded 5779 cached pipeline blobs with zero made without a blob. Driver probes averaged 0.4 ms for 256 samples except Smooth 2 at 0.3 ms. All reported warm.

Five unscored setup launches preceded the clean run. Two had mismatched shader settings, one loaded outside the house and two stopped during startup. The first two used `vint.exe` SHA-256 `81de4f0635b49a68a418c876b665719834b781127d68602403845506ce59180e`. The others used the measured build. For each completed walk a new copy of the same 11 December automatic backup started inside. Use normal pad input to approach the living room from the hall, verify the start, then run `python -B tools/house_walk.py <folder> --start living`. The original save and seed hashes were unchanged. One clean control, its separate profile and all three Smooth trials completed one validated circuit each. Reproduce the analysis with `python -B tools/fg_report.py indoor profile trial1 trial2 trial3` from the private capture parent using the reader's absolute path.

| Run | Game frames | Full / matched FPS | Mean draws | Swap intervals | Variance ms² | SD ms | P99 / max gap ms | P95 midpoint error ms | Original delay median / P95 ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Immediate clean | 542 | 38.90 / 38.90 | 8214 | — | — | — | — | — | — |
| Immediate profile | 516 | 37.61 / 37.67 | 8498 | 1031 | 2.711 | 1.647 | 17.34 / 24.36 | 1.986 | 14.70 / 16.45 |
| Smooth 1 | 537 | 38.88 / 38.92 | 8491 | 1073 | 0.470 | 0.685 | 14.99 / 15.73 | 0.635 | 39.66 / 44.55 |
| Smooth 2 | 533 | 38.62 / 38.87 | 8454 | 1066 | 2.304 | 1.518 | 15.92 / 52.83 | 0.600 | 39.36 / 74.96 |
| Smooth 3 | 529 | 38.02 / 38.10 | 8530 | 1057 | 0.430 | 0.656 | 14.83 / 15.80 | 0.543 | 40.63 / 44.97 |

Pooling within-walk intervals only, Smooth variance was 1.083 ms² with 39.99 ms median original delay. Outbound / return SD was 1.59 / 1.70 ms for Immediate and 0.59 / 0.77, 0.73 / 2.02 and 0.59 / 0.63 ms for Smooth. At the second trial's turn a 39.85 ms arrival interval coincided with a 52.83 ms swap gap. The clock's restart after starvation could explain the extension. Original delay peaked at 87.56 ms. Test gradual reserve recovery separately before considering a default change.

No overlapping performance window reported dropped draws or indirect work. All timed swaps succeeded and no device removal was logged. Pre/post references showed the same room, lighting and HUD with no obvious missing surfaces. They bracket the walk and cannot verify every interpolated picture. Starting headings differed (6°, 12°, −90°, −161° for the four profiles) with up to 0.41 m position difference from control. GPU frequency was unavailable. These short runs with a single profiled control support a pacing and delay trade-off only. Keep Immediate as default.

Capture fingerprints in table order are SHA-256 of concatenated binary digests from the reader's `digests` map sorted by filename.

- `1966eb4a7adf840b655bbd64d8008299e6773dc856700270bb7c1b7433e58328`
- `9905ad239cef25feea10ef46f69e5fe7acf0ce5db742f906cd45a0deb6707f39`
- `d24c2e09b473e831d8e8fdd26ffcdbf65fdd09b8ccdb18ad2d2590460cd524da`
- `31270ef3e0ccb0501ca932cfa83f7223a2f93359605fa955cd1fe3ef8f2b668a`
- `cfcfd0e6136e8c9b46f6dd22961cfe538476b798cf194f175afb8db78b5bd037`

### Gradual recovery check, 24 December 2026

The second campaign used release bench `vint.exe` SHA-256 `8dca4964c9484aaa2f00903ef557bb5379bf83decd8f2cc882fef8f1531d83e0` for the clean run, Immediate profile and all three revised Smooth trials. Settings, hardware, backup, warm cache and timing boundaries match the original campaign above. Each launch used an independent copy. All five completed the indoor route, including a pad correction before timing Smooth 2. Run `python -B tools/fg_report.py recovery-clean recovery-control recovery-1 recovery-2 recovery-3` with the appropriate paths.

| Run | Frames | Full / matched FPS | Mean draws | Swap intervals | SD ms outbound / return | P99 / max gap ms | Original delay median / P99 / max ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| Immediate clean | 539 | 39.29 / 39.27 | 8510 | — | — | — | — |
| Immediate profile | 550 | 39.63 / 39.71 | 8322 | 1099 | 1.32 / 1.24 | 15.85 / 17.95 | 14.00 / 15.64 / 16.34 |
| Smooth 1 | 542 | 38.98 / 39.17 | 8433 | 1084 | 0.73 / 0.69 | 14.56 / 15.07 | 38.69 / 44.10 / 46.93 |
| Smooth 2 | 530 | 38.85 / 38.95 | 8474 | 1058 | 0.59 / 0.94 | 15.00 / 15.92 | 38.63 / 45.95 / 46.98 |
| Smooth 3 | 552 | 39.45 / 39.53 | 8496 | 1104 | 0.61 / 0.64 | 14.17 / 15.14 | 38.32 / 42.88 / 43.77 |

Pooled within-walk swap variance fell from 1.634 ms² for Immediate to 0.517 ms² for revised Smooth. SD fell from 1.278 to 0.719 ms and P95 absolute midpoint error from 1.568 to 0.625 ms. Across 1625 original returns, revised Smooth median delay was 38.531 ms (+24.535 ms against Immediate), P95 42.722 ms and P99 45.176 ms. The original Smooth runs had P99 77.82 ms, but the worst five consecutive renderer arrivals averaged 35.91 ms then versus 30.53 ms in the repeat. Do not attribute the full live difference to recovery.

To isolate scheduling, replay original Smooth 2's generated rows in return order with three seconds of pre-roll. Use monotonic arrival as the scheduling time, initialise the interval to 33.333 ms and average it with each arrival delta clamped to 4–100 ms. Score 534 pairs whose generated return falls in the walk. The old clock reset to a full interval on a miss and corrected both directions by at most 6.25%. Its maximum scheduled gap and original delay were 53.203 and 87.252 ms. On identical arrivals the revised clock produced 21.781 and 48.615 ms. This excludes CPU/GPU scheduling costs and feedback from a changed queue. On original Smooth 1 and 3 replay, gap SD rose slightly (0.580 → 0.599 and 0.575 → 0.593 ms). Keep the choice opt-in.

Driver probes averaged 0.3–0.4 ms over 256 samples, all warm, with 5779 blob loads and zero uncached creations per run. No failed timed swaps, flagged draw windows or logged device removals. Pre/post images showed consistent room details and HUD. Profile start headings were −15°, 9°, −137° and 7° with up to 0.18 m displacement from control. No GPU frequency or scanout measurements were available. Capture fingerprints follow the same convention as above.

- `f3df6808d2e988b2f17a10dc586f5e0da2b515ae76a5183b83e65de15a56c6b2`
- `d62c2b575a9d296b46a3eb699427fc87964f5e6848162abe1e2be7ff8e7e330c`
- `1678b15b58484f5bffbaa8077fc1dd7ddee07f7a3900fdaead22eb4e20f6fafd`
- `201655bb419a9273f22c004a77c0d98694cee9ee8e8517924d932710d4c6f09d`
- `fd8e0e06249a4a1a7c7f930cf42ee2770b06c380f5127ec5e2589c441e3a46ce`

## Changing the render grid while generating frames

A preset change can recreate the title's upscaler without resizing the window. [Accepting a new choice](../../crates/vint-gpu/src/upscale.rs#L306) distinguishes a live change from the initial selection and an unchanged setting. With the generator running, the [input reset](../../crates/vint-gpu/src/framegen.rs#L1563) marks camera history invalid, uses the existing bounded generator fence wait, and clears pending and submitted depth and motion inputs plus cached copies. The pacer can still display pictures composed for the same window. Publishing an empty pending queue and its fast-path flag takes the same lock as recording new inputs.

On the RX 9070 XT, switching between Quality and Native AA in either direction intermittently caused device removal with both FSR frame generation and [Ray Regeneration](ray-regeneration.md) active. The last partially completed list often included an indirect lighting dispatch. The recently freed allocation named by DRED varied. That evidence does not identify a particular texture or shader. Both the binding pool and an input reset on their own proved insufficient.

Even a full stop of the interpolation context passed six changes on one launch and failed on the next launch. After the two effects have run together, [the renderer](../../crates/vint-gpu/src/upscale.rs#L108) therefore keeps the current render grid for the rest of that process. The [F10 menu](../../crates/vint-hle/src/settings.rs#L80) saves preset and upscaler edits for the next start. The reason appears with the active choice and restart hint. Turning off either effect later in the session does not clear the safeguard. Frame generation and denoiser controls remain live. If either effect stays off throughout the run, preset changes remain live when the reset hook is available.

Verify on an isolated save and cache. Start at Quality with FSR 4 upscaling, generation on Auto and Ray Regeneration on All. After both are active, select Native AA. Check that the file changed, F10 still names Quality for this run and the active render size stays at 1712 × 960. Restart through the launcher with no newer launcher edit and check for a 2560 × 1440 input. Check provider changes and both manual and exit profile footers. Repeat a live preset switch with Ray Regeneration off from startup as a control.

## Release candidate checks on 15 December 2026

Three isolated launches used the packaged local runner `42629fecdb28782d44bfef3710615a0fdc6e55f618595d8b6a0c3a38e8975477` on the RX 9070 XT. Each ran Smooth mode, VISE and NoFilter at 2560 × 1440. All three changed the generation preference from Auto to FSR 4, 3.1, 4 and back to Auto, with the expected providers in the log. All six recording footers were complete with zero lost records and swap errors. These checks include background intervals and do not measure foreground FPS.

| Start | Ray Regeneration | F10 result | Manual stop, frames | Exit, frames | GPU memory diagnostics |
|---|---|---|---:|---:|---:|
| Quality | All | Native AA saved, rendered at 1712 × 960 | 572 | 275 | 0 |
| Native AA from the previous launch | All | Quality saved, rendered at 2560 × 1440 | 475 | 232 | 0 |
| Quality | Off | Live change to Native AA and back to Quality | 617 | 229 | 26 |

All three exited with code zero and no device removal. The control reported GPU-owned buffer overlap and read diagnostics. Each title also exceeded the one-second suspension wait on close. The safeguard avoids the observed trigger. The underlying memory lifetime question remains open.

## Earlier Radeon verification on 15 December 2026

Windows release build, RX 9070 XT, warm copied cache and isolated free-roam house save. Runner SHA-256 `279daffc922c42e7bc001396524a5d9015cf2c39fdad70cec0085a59ee9939c7`, generation DLL `e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6`. This provider check preceded the monitor override removal and explicitly disabled that fallback. The 2560 × 1440 output used Quality, 1712 × 960 input, FSR upscaling 4.1.2, Complete, VISE off and Ray Regeneration off.

Launch with `VINT_LOG=info` and FSR 2x (Auto). Wait for a live context in the world. In F10 → Picture select FSR 4, FSR 3.1 and FSR 4 again. Confirm each menu edit and wait for the active version before proceeding. The log showed 4.0.2 → 4.0.2 → 3.1.6 → 4.0.2. An active recording closed on exit with 387 game frames, 776 swaps and zero lost records. Exit status was zero. Runtime log SHA-256 `aeada1aab6cc06048f2663db0ca0cd485e6cee6a2a740c9a05a307147091c660`. Profile SHA-256 `0c6d61537dc50f33d48e165fb3495ea527350bb730a727cb5e28d39900845836`. This checks switching and recording. It does not measure a sustained FPS improvement.

A second run used Smooth with no monitor override, VISE off, Ray Regeneration off and a copied 69-key compute profile. With FSR 2x (Auto), cycle Quality → Balanced → Performance → Ultra Performance → Auto → Native AA → Quality in F10. Wait for each upscaler and frame generation context before advancing. The five input sizes matched the table. Auto chose Quality and generation used 4.0.2 throughout. The profile recorded 358 game frames, 716 swaps and zero lost records on a clean exit. An idle menu could still display the previous size. The [status refresh](picture-menu.md) now covers preset, upscaler and generator rows.

- Runner SHA-256 `c4c4da871d056b1b9a745e9e8bfa529076ff56f09af3b819ce2bfc12a0f4c651`
- Runtime log SHA-256 `e9a68eff00b67449f2af5f5608cf1ca2660697db8ff84f2498eb1c57789a97c3`
- Profile SHA-256 `1a1975ee10bfe171e7370e8cdfa5bbd4b4e1642c8b486003c4556dfa4ae40a3d`

## Live status and recording checks

Two [Smooth launches](pipeline-counts.md) on the same card used release runner `vint.exe`, SHA-256 `d8c1a918bae9e10956cec88a1ba9d6277e7fa6808a14500ae2303187d4a93a21`. These used new save copies, the same copied cache, VISE on, motion blur and DoF off, Ray Regeneration on with All selected, SDR and borderless 1440p. No external warmup profile was supplied. In Picture, leave the cursor on the preset after applying Quality → Native AA → Quality, then inspect Ray Regeneration and switch frame generation from Auto to 4, 3.1 and 4 again. Start a profile on the HUD page, close F10, then close the test window while recording.

The preset status updated while idle. The OSD and the creation logs agreed on 1712 × 960 → 2560 × 1440 → 1712 × 960, upscaling 4.1.2 and interpolation 4.0.2 → 4.0.2 → 3.1.6 → 4.0.2. Ray Regeneration showed 1.2.1 with opaque, water and glass bound. The two profiles ended with 362 game frames and 726 swaps, then 341 and 682, each with zero lost records. Both processes exited with code zero and no device removal. Both logged a one-second title suspend timeout on window close and existing GPU-owned buffer overlap and read diagnostics, 11 and eight respectively. Preserve those diagnostics when investigating memory coherence. These were short functional checks.

| Run | Runtime log SHA-256 | Profile SHA-256 |
|---|---|---|
| Initial | `c52830be8142a4102b9bf01c4adf674ac0c2c2aea4eb4a25a3342c2692512091` | `241b32b1ef8108a274bf874d1c0b0ef272285e901fa1c1df83dc6ab35e7e8bde` |
| Restart | `8752719bf6711fe59d9cfeec58084d565618533eb0f23f8d0e7c89af909248a6` | `c19daf9f92cdc8b5c9ffb26833cb9e1706786e5a15fd84ebd222001d240a3ca9` |
