---
id: "quality"
title: "Release QA and the indoor control"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["release","qa","benchmark","house","rx-9070-xt","validation","regression"]
symbols: ["route_report","house_match","low_1_fps","VINT_LANGUAGE","CACHED_BINDINGS"]
---

# Release QA and the indoor control

15 December 2026. The review covers 12 workspace packages and the separate bench plugin after multiplayer removal. Reproduce the [launcher](launcher.md), [save isolation](walking.md) and [cache checks](streaming.md) before attributing a speed change to the renderer.

## Reproduce the checks

Use the Windows toolchain in [runtime](runtime.md). Keep the compiled shader and provider payloads fixed. With dependencies available, run the following commands from the repository root. The bench plugin is a separate Cargo project. Copy its source into a fresh temporary directory so its generated lock file stays outside the checkout.

```powershell
cargo test --workspace --locked --no-fail-fast
cargo test --workspace --all-features --locked --no-fail-fast
$plugin = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $plugin | Out-Null
Copy-Item -LiteralPath tools/vint-bench-plugin/Cargo.toml,tools/vint-bench-plugin/src -Destination $plugin -Recurse
cargo test --manifest-path "$plugin/Cargo.toml" --release --offline
python -B -m unittest discover -s tools
python -B tools/kb.py --check
powershell -NoProfile -File tools/build-launcher.ps1
powershell -NoProfile -File tools/test-launcher.ps1
powershell -NoProfile -File tools/test-vint-launcher.ps1
powershell -NoProfile -File tools/test-vise.ps1
powershell -NoProfile -File tools/test-inspect-fsr-package.ps1
```

Run the device tests separately on D3D12 hardware. Compare the registered APIs, launcher plans, shader-cache keys and package manifest as well as test counts. Do not make a test pass by regenerating a known-good manifest from the build being checked.

## Review observations

- The default and all-feature test suites passed 647 and 672 tests respectively. Each skipped 36 ignored tests. The separate plugin passed seven tests in each of debug and release. All 109 Python tests passed.
- The Windows launcher passed 917 checks and matched 279 Classic launch plans. VISE installation, upgrade, preservation of user files and disable checks passed in a separate directory. All 1,669 previously documented item names in 11 libraries remained available. The GPU library added `grid_restart_required` for the [combined-mode restart hint](frame-generation.md). The command and flag inventory matched, including 290 runtime switches.
- The catalog replay resolved all 93,801 recipes with 602 known mask variants. The OSD counted 94,403 known pipelines for that history. The performance fixture below used a different history and must be compared only with itself.
- Check [write tracking](memory.md), [controller and language loading](runtime.md), [descriptor lifetime](descriptors.md) and [Ray Regeneration](ray-regeneration.md) when narrowing regressions. The historical output of a compiler or cache fixture cannot replace validation of a rendered frame.

The [VRAM snapshot test](../../crates/vint-gpu/src/cardmem.rs#L601) originally let its writer complete all 200,000 publications before a reader could run. A single-CPU process reproduced the empty sample in ten of ten launches. The test now holds the writer until all three readers have sampled the first publication. Each reader checks the final one after completion and checks paired values and nondecreasing counts during the race. Fifty single-CPU launches passed. Runtime memory accounting is unchanged.

## RX 9070 XT, clean walks

These are **aggregate regression checks**. The release candidate groups changes across packages. It cannot identify the effect of any individual change. One clean reference, a separate trace and three candidate launches completed on copies of the same 16-file seed. All five finished both crossings. Unscored controller corrections at the doorway were allowed before the start marker. No positions were teleported.

Both builds used the release profile with `bench` enabled, the filename `vint.exe`, the same runtime libraries and 86 shader overrides. The 256-entry driver probes were warm. The eight input history files matched, with all 69 selected compute entries found and 94,423 known pipelines. The [strict indoor configuration](walking.md) used eight workers, adaptive caching, FSR 4.1.2 Quality from 1712×960 to 2560×1440, a 60 FPS cap and a reported 3840×2160 swap chain. Frame generation, Ray Regeneration, mods and detailed traces were off for the scored walks.

| Walk | Frames | Path m | Mean FPS | Matched 12.6 m FPS | 1% low FPS | p95 ms | p99 ms | Worst ms | Mean GPU MHz |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Pre-QA | 509 | 14.89 | 35.67 | 35.60 | 25.64 | 33.56 | 36.13 | 50.13 | 2,562 |
| QA 1 | 566 | 15.06 | 38.84 | 38.49 | 20.58 | 28.78 | 31.70 | 119.08 | 2,887 |
| QA 2 | 567 | 15.00 | 39.26 | 38.98 | 23.09 | 28.43 | 31.07 | 89.13 | 2,861 |
| QA 3 | 540 | 14.45 | 39.09 | 39.21 | 28.94 | 28.60 | 31.23 | 42.71 | 2,883 |

All candidate runs improved mean and p95 versus this single reference. GPU clocks also rose by about 12% and draw counts fell from 8,678 per frame to 8,416–8,505. Different starting views and movement paths make an FPS gain attributable to QA uncertain. The short-run 1% low uses six frames in each run. Retain the worst frame and log the path.

The first two trials had an extra hitch near the same position in the first passage, 2.24 s and 2.06 s after the start. The matching telemetry buckets had no shader-cache misses, active pipeline creation or dropped draws at the sample. A bucket cannot rule out transient work. The maximum cross-track errors were 0.72 and 0.71 m. The third trial stayed within 0.28 m of centre and had no comparable pause. All walks also saw a smaller interval spike near the same point farther down the passage. Inspect [producer and GPU overlap](queues.md) at the two locations separately.

## Build identities

| Artifact | SHA-256 |
|---|---|
| Pre-QA bench | `1510ff3aa7177c1326236aaf17efea837b1b5522abfa8948fbabc49314dacb82` |
| QA bench under test | `380afa1c450e8839bfbfb0b786f16d2282f392dda6a73b59635a4b76140e1da4` |
| History manifest | `29eb6da243b75a483325195166d20665021d10c8bab5230b8e131923e322856e` |

The [timed route](../../tools/house_walk.py), [score](../../tools/route_report.py) and [fixed-distance comparison](../../tools/house_match.py) only consume private test data. The separate pre-QA trace has 493 presents. Do not pool its rate with the clean observations. A release binary without the bench feature has a different hash.
