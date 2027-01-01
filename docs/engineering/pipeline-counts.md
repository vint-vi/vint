---
id: "pipeline-counts"
title: "Pipeline counts and warm starts"
kind: "source"
revision: "2f2a2bd26fb5bff83feb8647202b407d800789608bd99b9f5458a729e0a4149d"
tags: ["startup","cache","OSD","HUD","prewarm","mesh","compute","variants","learning","stutter"]
symbols: ["compile_progress","PipelineWarmup","Inspection","verify_walk","Prepared","make_shipped_list","pipeline_list"]
---

# Pipeline counts and warm starts

The renderer learns which pipelines the game uses and prepares them again at the next start. A first play session supplies most of the list, so the first hours can hitch more than later ones.

## Warm up before play

Use **Warm up pipelines** on Overview or in System → Shaders. The [launcher](../../launcher/PipelineWarmup.cs) reports the counts the renderer sends. See [the two-stage warmup](full-renderer.md#warming-pipelines-before-play) for what it checks.

The [progress counters](../../native/crates/enginehook-d3d12/src/pipeline/prepare/compile_progress.rs) track settled and submitted jobs since process start. A listed job counts once, including a cache hit or skip. Outside a walk, count each driver request, including variants, repeated requests and fast hits. More jobs can arrive while the panel is visible. [The panel](../../native/crates/enginehook-settings/src/hud.rs) shows the number of distinct resident pipelines separately. A slow request triggers the notice, which lingers briefly after completion. The launcher's offline warmup runs in a separate process.

A first .5 launch recorded 39,328 distinct recipe keys and 42 root signatures. The selected settings, eligibility checks and driver cache determine the work, so no count is a fixed target.

## Readiness between sessions

Once setup reports **Ready to play**, learning more recipes in play does not require another warmup. Use **Warm up pipelines** to prepare newly learned work ahead of time. Otherwise the game can compile it on first use, which may cause a hitch. Keep the converted files.

[Setup](../../native/apps/enginehook/src/supervision/status.rs) and [game startup](../../native/crates/enginehook-d3d12/src/pipeline/prepare/preparation.rs) check the last completed pass over the recipe list. The [completion mark](../../native/crates/enginehook-d3d12/src/pipeline/prepare/marks.rs) distinguishes an explicitly empty pass from a missing or interrupted one.

| History | What permits play |
|---|---|
| First pass finished with no pipelines | The [recipe and driver logs](../../native/crates/enginehook-cache/src/pipeline_logs.rs) are intact and the import is complete. A root signature alone leaves the list empty. Newly recorded recipes can make warmup optional before a driver link exists. |
| A pass covered a populated list | The prepared log links at least one recipe to a driver key for this build. Later additions need no individual link for startup. A lost link to the build requires another pass. |
| Only the screen effects changed | The same checks still pass, including the build and pipeline derivation version. The new effect variants can compile in play. The earlier pass cannot certify them as prepared. |

[Readiness tests](../../native/crates/enginehook-d3d12/src/pipeline/prepare/tests/preparation.rs) cover both readers. Incompatible or missing converted data, missing shaders, a changed adapter or driver, a changed derivation, an invalid mark or a retry that is due still require attention. A warmup checks shaders and pipelines and skips asset conversion.

## Reading a recipe export

A private 2026.12.30.6 check at 22:40 recorded these distinct populations.

| Measurement | Count |
|---|---:|
| Unique native recipe keys | 83,864 |
| Graphics / compute / mesh keys | 32,714 / 2,680 / 48,470 |
| Pipelines in the validated export | 51,704 |
| Root signatures / shader keys in the export | 37 / 19,397 |

The [exporter](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped/make.rs) also reported 182 records without a confirmed creation for this build and 32,123 variants that the destination derives locally. These are record-level exclusions. Subtracting them from the unique-key inventory will not reproduce the exported count.

Run the [offline list tool](../../native/crates/enginehook-d3d12/examples/pipeline_list.rs) with the same build features on a private cache snapshot. `make` reads the device note and native logs, takes the target executable's BLAKE3 digest and writes a new list. Each input needs compatible device information and a prepared log with a matching build link. Only confirmed base pipelines and confirmed variants requested by draws qualify. A new recipe or a creation seen only in play can still be absent. Use `show` to validate the file and inspect its counts without opening a GPU device.

The [portable list](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped.rs) contains shader keys, numeric states and root signature descriptions. It carries no shader binaries or driver cache. A private export stays separate from a release. If a release supplies a matching `pipelines.list`, [import](../../native/crates/enginehook-d3d12/src/pipeline/prepare/precreate/shipped/take.rs) merges it once per checksum with the player's history.

On 1 January 2027 112 private caches prepared by the current build each exported between 52,352 and 52,457 pipelines. They share nearly everything. The differences are almost all variants that a draw requested. Merging them yields 52,513. A list this close to complete mainly helps a new player. It does not remove stalls from pipelines that were prepared but not kept in memory.

Keep snapshots and exports outside the checkout under the [asset policy](../../native/docs/asset-policy.md).
