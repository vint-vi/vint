---
id: "pipeline-counts"
title: "Pipeline counts and warm starts"
kind: "source"
revision: "7f9a30373fc712ffde3bdec0cd7f7dc26ae4c5e5"
tags: ["startup","cache","OSD","HUD","precompile","mesh","compute","variants","prewarming"]
symbols: ["Catalog","Progress","progress_panel","pipeline_rows","SUBMITTED","FINISHED","VINT_COMPUTE_PREWARM","VINT_QUAD_PREWARM_ALL","VINT_QUAD_PREWARM","VINT_PREWARM_SEEN_QUADS"]
---

# Pipeline counts and warm starts

The [launch panel](../../crates/vint-gpu/src/pipeline/make.rs#L1896) and [performance HUD](../../crates/vint-gpu/src/overlay/perf.rs#L360) share a count of pipeline keys. A faster start can show fewer jobs even as more states become known.

| Counter | Population |
|---|---|
| Known pipelines | Unique live and restored [base states and mask variants](../../crates/vint-gpu/src/pipeline/make.rs#L1241). Includes graphics, mesh, compute and recorded variants with a resolved base, even when deferred. A repeated request, profile match or resident flag adds no key. |
| Preparing pipelines | Completed jobs over submitted jobs in this batch. Includes work finished during enumeration. A priority promotion adds no job. A reload after release is a new job. Cache checks and unsuccessful attempts can finish jobs. |
| Built / loaded | Cumulative successful host creations without and with an accepted blob. Skipping driver creation because a blob is already present increments neither. A driver may still do work on an accepted blob. |
| Preparing in the HUD | Active jobs and the waiting backlog, shown only while outstanding work exists. |

The [scanner](../../crates/vint-gpu/src/pipeline/make.rs#L1438) reports raw records, resolved records, known keys and jobs submitted so far. Counts grow as the scanner and the running title discover states. The hold-release log reports the batch total. The [offline precompile command](../../crates/vint-gpu/src/pipeline/make.rs#L1687) includes jobs completed before enumeration finished. Its final scheduled count can include deferred work after a timeout. Neither HUD reads nor counting a recorded variant trigger compilation. With preload disabled the title supplies live keys and there is no initial list scan.

## Private inventory check on 14 December 2026

The test cache contained 93,793 resolved base keys. Of these, 2,682 were compute, 34,874 mesh and 56,237 other graphics. All 69 selected compute keys were already in this set. The recorded mask list held 607 bases. Restoring fixed history between experiments had lost 15 more mask requests. The private check matched the exact variant digest and its base against the union of 95 saved usage histories and verified the bases in the current list. The test copy now records 622 variants, bringing the known count to **94,415**. Never add the 69 selected or the hot list again. Other caches and builds can differ.

The [read-only replay](../../crates/vint-gpu/src/pipeline/make.rs#L2577) uses a private pipeline directory in `VINT_LIST_BENCH_DIR` and optional `VINT_TEST_HOT` and `VINT_TEST_USED` key files. To check the same target selection, set `VINT_COMPUTE_PREWARM` to the private profile. Run from the checkout. No game or driver work is launched by these tests.

```powershell
cargo test --locked --offline -p vint-gpu --lib --features bench -- pipeline_osd
cargo test --locked --offline -p vint-gpu --lib --features bench -- pipeline_panel_languages --ignored --test-threads=1
cargo test --locked --offline -p vint-gpu --lib --features bench -- replay_pipeline_catalog --ignored --nocapture --test-threads=1
```

## Why a warm launch can be quicker

The installed VINT 2026.12.09.3 used matching render targets to schedule 13,753 speculative variants in its 13 December session. Input was released 29.77 s after the first log line. VINT 2026.12.13.1, Vint's base revision, made that broad preload opt-in and added usage filtering. VINT also [prioritises matched compute keys](../../crates/vint-gpu/src/pipeline/make.rs#L1313). Training history influences which graphics states are kept resident.

The two earlier VINT house launches reported no speculative variants, 69 matched compute keys and 15.98 and 9.44 s to input. In the second run the first blob report recorded 3,151 host creations from blobs and zero misses or rejections. The runs used a [warm driver identity](lighting.md) and different histories from the installed version. This comparison does not isolate a change in the cost of reading a blob. Check the executable name and driver probe before comparing timings. Keep test caches private and respect [save isolation](walking.md).
