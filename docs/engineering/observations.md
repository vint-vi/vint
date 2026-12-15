---
id: "observations"
title: "RX 9070 XT evidence from an earlier run"
kind: "observation"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["rdna4","historical","baseline","frame-time","mip","stutter","workload"]
symbols: ["TEX_PARTS","COPY_STATS","intervals_line","perf_reports"]
---

# RX 9070 XT evidence from an earlier run

**The strongest lead in this run is extra texture submission work during streaming.** CPU waits for the relay are usually small in the sampled seconds. GPU-side dependencies remain unresolved. This is an exploratory comparison from one uncontrolled session. No native Xbox trace or fresh build of the checkout was used.

## Provenance and reproduction

Local `run-20261213-142722.log.err` spans about 185 minutes. SHA-256 is `54a341a390f0cca9c8bfe1e82b7ada3d4839bed23e0b18e28e7fd34f02b44bcf`. The matching stdout reports the [known master build](../../crates/vint-game/src/lib.rs#L24). Settings and startup report Ryzen 9 5950X, 32 GB RAM, RX 9070 XT 16 GB, Series X profile, 2560×1440 FSR Quality, 60 cap, FSR 2× frame generation, smooth compilation, Anti-Lag 2 and a mod menu enabled in settings. Direct heap feed was active. Eight recording threads disabled title async compute even though the host had a compute queue.

The adjacent version file reads `2026.12.09.3`. Treat `66e37da` as a matching source reference, without assuming binary identity. The historical paths inside the log differ from the current installation path. No raw logs, saves or game assets are embedded here.

```powershell
$log = Join-Path $env:VINT_LOG_DIR 'run-20261213-142722.log.err'
python tools/perf_reports.py $log
python tools/perf_reports.py $log --min-draws 5000 --max-draws 6999
rg 'intervals_line|SUBMISSION_US|TEX_PARTS|COPY_STATS' crates/vint-gpu/src/host.rs
```

[Parser](../../tools/perf_reports.py) reads the five relevant text lines per report and emits JSON. Windows start with the present distribution. `p50`, `p95`, `p99`, `maximum` and stage costs cover roughly five seconds. `fps`, `frame`, `prep`, `copy`, `copy_mb`, `wait`, `back`, `draws`, `drops` and `making` are from **only the final roughly one-second bucket**. Timing fields are milliseconds, most costs per frame. Compare historical `host.rs` lines 13364–13434, 13596 and 13730–13790 with the [current meter](../../crates/vint-gpu/src/host.rs#L15917). `tex_residual` subtracts four rounded subfields per report and is approximate.

## What the reports show

All 2,193 report groups parsed. A screen of ≥1,000 final-bucket draws/frame excludes many low-work windows, leaving 1,476. It does not reliably detect gameplay. Of those, 1,402 printed 0.0 ms under “on the GPU” while the maximum was 7.7 ms. That label is [host wait accounting](capture.md), rounded to tenths. Neither the zeroes nor the maximum describe GPU execution time.

Split at a report p99 of 33.33 ms as a diagnostic threshold. The two groups have very different median draw counts (4,298 and 7,617). Repeat within 5,000–6,999 draws/frame to reduce that imbalance. Each cell below is the median of the reported values in that narrower band, except counts.

| Metric | p99 below 33.33 ms | p99 at least 33.33 ms |
|---|---:|---:|
| Reports | 181 | 171 |
| Draws/frame in final bucket | 5,814 | 6,092 |
| Report p99 interval, ms | 30.8 | 37.8 |
| Preparation in final bucket, ms/frame | 3.1 | 3.8 |
| CPU wait in final bucket, ms/frame | 0.0 | 0.0 |
| Texture stage, ms/frame | 1.20 | 1.90 |
| Mip estimate, ms/frame | 0.27 | 0.82 |
| Mip operations/frame | 20.8 | 49.4 |
| Mip recording, ms/frame | 0.02 | 0.17 |
| Buffer copy sends, MiB/frame | 27.35 | 29.05 |
| List recycling, ms/frame | 3.3 | 3.5 |

The increase in mip activity survives a coarse draw-count restriction. Scene, speed, asset mix and visibility remain uncontrolled. The [mip estimate](../../crates/vint-gpu/src/host.rs#L9206) allocates shared time heuristically. A 0.70 ms difference in **average** stage cost cannot be subtracted from a difference in **tail** intervals.

At 17:13:38 UTC one report showed p99 759.5 ms and maximum 1,053.1 ms with final-bucket wait 0.0 ms. The stall context is unknown. This illustrates why the [investigation](plan.md) needs individual frame events. Prioritise texture-stage attribution and independently test the [new copy ordering](queues.md). The older run cannot measure a change introduced later.
