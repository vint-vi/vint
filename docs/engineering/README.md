# VINT engineering guide

Go straight to the task below or search for the owning symbol. For performance work, use the [indoor frame budget](indoor.md) to select a target and the [investigation guide](plan.md) for unresolved questions. Historical source notes use the upstream review base `7f9a30373fc712ffde3bdec0cd7f7dc26ae4c5e5`. Use current PC controls for regressions. The [older session](observations.md) used a different build and presentation mode.

| Task | Read first |
|---|---|
| Plan native rendering passes, resource ownership and shader recovery | [Native renderer design and implementation plans](../superpowers/specs/2026-12-27-native-renderer.md) |
| Try native temporal GI, material masks, exposure and final gather, or audit binding and memory experiments | [Hybrid native renderer experiments](hybrid.md) |
| Compare native renderers, [Hustler AMD](native-comparison.md#hustler-amd) and the adapted lighting shaders | [Hustler, CoinTosser, Vodka Continued and Larp More Better renderer review](native-comparison.md) |
| Check renderer changes without launching the game | [Automated CPU and offscreen D3D12 workload](workload.md) |
| Screen real gameplay FPS automatically with `--mode screen` | [First indoor circuit and control comparison](walking.md#screen-real-gameplay-fps-on-the-first-circuit) |
| Check for regressions across packages and interpret the indoor trials | [Release QA and the indoor control](quality.md) |
| Distinguish ray intersections from shader and lighting costs | [Lighting and hardware ray intersections](rt-lighting.md) |
| Check shader support, per-program tuning or Resizable BAR usage | [Shader coverage, mesh linkage and GPU uploads](shader-translation.md) |
| Record a hitch or inspect 1% lows from normal play | [Recording and analysing a play session](gameplay.md) |
| Build a comparison, trace entry points or find the owning crate | [Runtime and build map](runtime.md) |
| Diagnose stale data, write-watch overhead or readbacks | [Buffer ownership and coherence](memory.md) |
| Identify which thread or queue is waiting and why | [Submission, fences and completion](queues.md) |
| Investigate traversal, memory growth or first-use stutter | [Streaming, residency and pipelines](streaming.md) |
| Set up the high-speed flight, join worker events or interpret queue markers | [Streaming trace runbook](trace.md) |
| Diagnose long freezes and sustained frame time at 45 m/s | [High-speed streaming results](flight.md) |
| Confirm a gain or performance default with settled walks in A B B A order | [Indoor walk and matched comparisons](walking.md) |
| Rank measured costs and review the indoor trials | [Indoor frame budget and performance trials](indoor.md) |
| Investigate image quality, effect controls and denoising inputs | [Picture controls, temporal history and FSR Ray Regeneration](effects.md) |
| Calibrate HDR, select a tone mapper or check PQ output | [HDR display mapping and calibration](hdr.md) |
| Trace live settings, defaults and per-effect shader variants | [F10 Picture controls](picture-menu.md) |
| Check the active FSR version, input size or generated frames | [FSR presets and frame generation](frame-generation.md) |
| Reproduce the AMD reflection checks or diagnose native fallback | [FSR Ray Regeneration](ray-regeneration.md) |
| Review design decisions, safety checks and deferred effects | [Independent picture controls and Ray Regeneration integration](picture-design.md) |
| Build the desktop launcher and check profile compatibility | [VINT launcher](launcher.md) |
| Verify runtime dependencies, build the ZIP or publish a runner | [Windows releases](releases.md) |
| Review embedded Kumbh Sans, glyph fallback and OSD layout | [Overlay typography](osd-typography.md) |
| Design a menu, HUD or notification with the VINT visual system | [OSD design system](osd-design-system.md) |
| Reconcile launch progress, learned states and the pipeline HUD | [Pipeline counts and warm starts](pipeline-counts.md) |
| Train a compute profile and compare mip state changes | [Selective prewarming and texture submission](tuning.md) |
| Tune retained texture memory and profile descriptor cleanup | [Adaptive cache flight results](adaptive.md) |
| Compare descriptor locking, view reuse and graphics queue time | [Descriptor mirroring and sustained frame time](descriptors.md) |
| Rank GPU passes and distinguish late submissions from copy waits | [GPU passes and graphics queue gaps](gpupasses.md) |
| Compare native AA with Quality and test lighting or fence changes | [VINT lighting and copy experiments](lighting.md) |
| Join command recording, waits and graphics list sends | [Command recording and queue readiness](producers.md) |
| Estimate how much idle a recording change could affect | [Sustained FPS and the cost of late command lists](idle.md) |
| Separate copy-list execution from queue delays and verify render sizes | [Copy queue timestamps and render checks](copy.md) |
| Choose a build and interpret its counters | [Capture and counter dictionary](capture.md) |
| Reproduce the deck route, compare copy queues or triage long frames | [Warm PC baseline](baseline.md) |
| Reproduce the historical report split and review caveats | [RX 9070 XT observations](observations.md) |
| Select an experiment, falsify it and validate a fix | [Five-step action plan](plan.md) |

## Search from the repository root

```powershell
rg -n -i 'WHY_STALE|copyback|VINT_CARD_CLOCK' docs/engineering -g '*.md'
$kb = Get-Content -Raw docs/engineering/index.json | ConvertFrom-Json
$kb.articles | Where-Object { $_.switches -contains 'VINT_COPY_ON_GRAPHICS' } | Select-Object path,kind
$kb.articles | Where-Object { $_.symbols -contains 'Host::texture_send' } | Select-Object path,sections
rg -n 'fn (relay_wait|texture_send|behind_copies)\(' crates/vint-gpu/src
python tools/kb.py --check
```

## Maintaining the guide

Each article has YAML front matter with JSON values on single lines. `id` is the file stem, `kind` distinguishes source, observation, runbook and plan, and `revision` pins the source review. [index.json](index.json) adds headings, related articles, switches and repository-relative source links with the referenced line text. Search the body for symptom descriptions and the index for exact symbols.

The first public snapshot has no upstream parents. Historical 40-digit revisions refer to the credited upstream repository. Switch examples use current names. For the first public revision review the staged files. Use Python 3.10+ with no external packages. After source changes, compare `git diff HEAD~1 HEAD -- crates/vint-gpu/src apps/vint/src launcher` and check other affected modules. Follow symbols if lines moved. Review changed assumptions, link to the new locations and update each reviewed article's revision. Run `python tools/kb.py` and inspect the index diff before `python tools/kb.py --check`. The check detects shifted lines and missing article links. It cannot verify that unchanged signatures still mean the same thing.

For new measurements include build identity, scene and cache state, instrumentation, raw-data digest, reproduction command, units, population, contrary evidence and limits. Keep local captures and game files outside the source tree. [perf_reports.py](../../tools/perf_reports.py) reads the text log format described in [observations](observations.md). It never launches the game.
