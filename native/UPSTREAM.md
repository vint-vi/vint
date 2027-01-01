# EngineHook 3.2.0

VINT imported EngineHook on 2026-12-30. Commit `420ce78` contains the unmodified source. Its `native/` tree has 2,598 files.

| Source identity | Value |
|---|---|
| ZIP | `EngineHook-main.zip` |
| SHA-256 | `13361eee58737be25f8d59701327602857c8bf3563a745f77af29830d630144d` |
| Archive commit comment | `ff14144ae74740e0b66f99b34e160cd39e8e7a1f` |
| Imported tree (Git SHA-256) | `6502c3986ee34d2537fba6939f17dbaa341e56888a298430809a425caac0793b` |

VINT changed the executable name, binary tests, offline SDK handling, repository path checks and nested Git checks on 2026-12-30. The preparation page allows two lines at 192 DPI, the native headings fit 288 DPI and the Windows folder test checks case aliases. The Cargo packages retain their upstream names. Compare with `git diff 420ce78 -- native` from the VINT root. Upstream documentation describing `enginehook.exe` refers to `vint-native.exe` here. See the [VINT build guide](../docs/engineering/runtime.md#build-the-renderer).

On 2026-12-30 VINT added supervised preparation, play and read-only store inspection, JSON progress, restart window handling, launcher profile mapping, localized F9 and F10 controls and notification rendering. The native workspace now depends on the shared VINT OSD crate by path. See [Renderer in the VINT launcher](../docs/engineering/full-renderer.md).

On 2026-12-30 VINT shared the pacing clocks and PS5 Pro table, added per-frame FSR inputs, masks and sharpening, FSR 4 generation, Ray Regeneration and Beer, and integrated VINT's HDR tone mappers into scene and presentation shaders. Preserve the [RenoDX licence](../shaders/renodx/LICENSE.txt) with the shader adaptations. The native SDK build now stages the signed generation and denoiser providers with the FidelityFX notices.

On 2026-12-30 VINT also added a supervised host for the optional VISE 1.2.2 and Kerosene 0.15.0-alpha menus. It checks the mapped title and site tables, suppresses the conflicting graphics tab and gives Kerosene its own hotkey. The launcher stages menu binaries from the original VISE bundle. For opt-in Luau selections VINT locks the selected scripts and libraries, enables discovery only in that tree and checks the VISE 1.2.2 watcher status before game entry. Plugin watching stays off. The bundled DLLs and ASIs are unchanged. See the [integration and verification limits](../docs/engineering/full-renderer.md#vise-and-kerosene).

On 2026-12-30 VINT added an explicit completion mark for a full walk with zero pipeline recipes and a pipeline-only warmup. Setup and play share the same checks. See [preparation and first launch](../docs/engineering/full-renderer.md#warming-pipelines-before-play).

On 2026-12-30 VINT connected supervised Play to the standard connected save profile, launcher icon, device preferences, prompt artwork and ultrawide modes. The native pipeline panel reports settled and submitted jobs and resident pipelines. See [controls](../docs/engineering/full-renderer.md#controls-and-display) and [shared saves](../docs/engineering/full-renderer.md#shared-saves-and-removal).

On 2026-12-30 VINT ported its faster BCPack lane scheduler to EngineHook's format decoder. The AVX2 and POPCNT path advances lanes in parallel and uses the original scalar scheduler for the tail. Set `ENGINEHOOK_BCPACK_SCALAR=1` before starting the process for comparison.

Keep [LICENSE](LICENSE), [NOTICE](NOTICE), [third-party notices](THIRD-PARTY-NOTICES.txt) and [file provenance](docs/provenance.tsv) with this source. The two stuck-weather files identified in NOTICE are GPL version 3 only. Distribute a build containing those files under GPL version 3 and preserve the existing per-file notices. Supply complete matching source with any binary release. SDK files are separate and subject to their own redistribution terms. No SDK files or play data are part of this import.

VINT’s post-.6 changes use the common tile-aligned FSR size query, distinguish optional pipeline warmup from incompatible preparations, and report reasons for skipped reflection denoising. The [launcher graphics catalog](crates/enginehook-settings/examples/launcher_graphics.rs) uses the native F10 definitions. The [menu](crates/enginehook-settings/src/menu_view.rs) retains its dimensions and uses VINT controls and single-family prompts. F9 and F10 share the VINT panel animation and controller shortcuts. See [renderer integration](../docs/engineering/full-renderer.md) and [overlay design](../docs/engineering/osd-design-system.md).

VINT’s Direct feature work adds USB and Bluetooth audio haptics and trigger levels, FSR 3.1 generation fallback, supervised benchmarking, launcher picture options, Turkish interface text and optional data mods. See the [integration notes](../docs/engineering/full-renderer.md) for limits and outstanding device checks. The [Bluetooth encoder](crates/enginehook-pads/src/wireless.rs) follows the [Windows community protocol](https://github.com/yyusvf/ds5-bt-haptics). Its [independent fixtures](tools/test_dualsense_bt.py) run offline.

On 2027-01-01 this workspace became VINT's only renderer. The shared PQ and Neutral shader code moved to `shaders/hdr/` without changing the compiled shaders, and messages and comments that compared it with VINT's first renderer were updated.
