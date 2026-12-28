---
id: "osd-typography"
title: "VINT overlay typography"
kind: "source"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["OSD","HUD","Kumbh Sans","font","DPI","localisation","themes","Mocha","startup"]
symbols: ["Grid","Text","Cache","text_grid","raster","pick_palette","VINT_THEME","VINT_THEME_ACCENT","VINT_THEME_BG"]
---

# VINT overlay typography

VINT draws its own panels with Kumbh Sans, Bebas Neue and VINT Figures. See the [design system](osd-design-system.md) and [full-screen settings renderer](../../crates/vint-gpu/src/overlay/settings.rs). The title still draws its own interface. The [GPU overlay](../../crates/vint-gpu/src/overlay.rs#L640) handles startup progress, notifications, the performance HUD and settings.

## Background and timing

In [Controls](../../launcher/Options.cs), Background opacity applies to F9, the picture editor and progress or status panels on the next launch. `VINT_OVERLAY_OPACITY` takes a whole percent from 0 through 100. Missing or invalid values give 80% backing opacity. The launcher sends explicit 100% choices too. `VINT_OVERLAY_BLUR=1` filters the scene behind translucent panels. Opaque panels and the bare FPS number bypass composition once motion finishes.

The [rasterizer](../../crates/vint-gpu/src/overlay.rs) preserves glyph coverage separately from panel colour. The cursor keeps a minimum highlight. The [compositor](../../crates/vint-gpu/src/overlay/composite.rs) copies just the covered area, leases a private GPU buffer per in-flight panel and restores the back buffer to copy destination. The [compute shader](../../crates/vint-gpu/src/overlay/composite.hlsl) blends in the output format with an optional 5×5 binomial filter clamped to panel bounds. Check SDR, HDR10 and floating-point output separately. If pipeline creation or scratch allocation fails, the panel uses its direct copy.

The launcher Performance overlay choices are Off, On (compact) and Expanded. The [panel](../../crates/vint-gpu/src/overlay/perf.rs) starts expanded with `VINT_PERF_OVERLAY=2`. F9 then cycles to FPS only, hidden, compact and expanded. The FRAME PACING row reflects the last [active presentation path](../../crates/vint-gpu/src/pacing.rs), including fallback to Immediate.

Normal and expanded F9 add **FRAME VAR** under FPS. The [sampler](../../crates/vint-gpu/src/overlay/perf.rs) takes the mean squared deviation of the same game-frame intervals as the FPS figure, up to the last second or 152 samples. Units are ms². A steady cadence gives zero and fewer than two samples show a dash. Generated presents are excluded. Turning off the FPS group hides variance too.

On 26 December 2026 a separate Radeon indoor run with 60% opacity and blur showed a readable compact F9 variance row with superscript units over the live scene. This was a functional check. Expanded F9 shares the row builder. F10, HDR and generated-frame blending still need visual checks.

## Source and distribution

The [Google Fonts catalogue](https://fonts.google.com/specimen/Kumbh+Sans) links to the [family metadata](https://github.com/google/fonts/blob/main/ofl/kumbhsans/METADATA.pb). Its recorded [upstream revision](https://github.com/googlefonts/KumbhSans/tree/b1c41a8ff0916a5421bd3976c361f1980c0e7cfc/fonts/ttf) supplies the four original static TrueType files in `assets/fonts/kumbh-sans`. Keep the [copyright and SIL Open Font License 1.1](../../assets/fonts/kumbh-sans/OFL.txt) with distributed copies, including embedded fonts. The OSD [embeds Medium and Bold](../../crates/vint-osd/src/lib.rs#L26) at build time. Regular and SemiBold are also available to the desktop launcher. The renderer requires no font installation or download at startup.

Verify the original files with `git hash-object assets/fonts/kumbh-sans/<file>` before changing a weight.

| File | Upstream Git blob |
|---|---|
| KumbhSans-Regular.ttf | `e1fc4368e8d0122b6bb32185c4c1f5c59851bb4f` |
| KumbhSans-Medium.ttf | `792b23a48dd4a746b4d7059fe953a3326419b04f` |
| KumbhSans-SemiBold.ttf | `d615b62b1c6343662ceec4f05563496acb513750` |
| KumbhSans-Bold.ttf | `fa409c490eb61b90abb903bef39c64b96f024c16` |
| OFL.txt | `678f3f2ae0626d9750bea8b5df1c52dfc28b8999` |

[VINT Figures](../../assets/fonts/vint-figures/VINTFigures-Regular.ttf) is a two-weight digit subset of [Outfit](https://github.com/Outfitio/Outfit-Fonts) distributed with its [OFL notice](../../assets/fonts/vint-figures/OFL.txt). The source variable font has SHA-256 `fc7287273e66929776e2ba54f144fe699080bec29f61bf649d70d871468aeade`. The two cuts use weights 455 and 525. Each uses Outfit’s tabular glyphs except for the angled `one.ss01`. Centre each ink box on x 600 after doubling the source coordinates, with 1200 advance in a 1900 unit em. The [OSD](../../crates/vint-osd/src/lib.rs#L45) and [launcher](../../launcher/Theme.xaml) embed these same digits. The launcher tries the digit family first, with Kumbh Sans for the remaining body text. Display labels keep Bebas Neue numerals.

## Layout and cost

The [HUD](../../crates/vint-gpu/src/overlay.rs) uses the fitted label renderer for all three F9 views. The FPS unit and left labels use Bebas Neue. The rate and right column use tabular figures, with Kumbh Sans for units. Text and graphs scale down together by about 20% from the initial redesign. A minimum scale of 0.75 precedes the screen-fit limit. Picture adjustments scale with the scene. Full-screen settings preserve the grid and use 85% of the original font sizes. See the [tokens](osd-design-tokens.json) for individual factors.

[Grid::paint](../../crates/vint-osd/src/lib.rs#L274) uses the existing 12-pixel logical columns and scales the TrueType outlines for each output. Emit spans in increasing column order. Labels have proportional spacing, digits keep a fixed advance, and a value ending at the panel edge stays right aligned. The first span of a head row uses double size. [Windows fallback](../../crates/vint-osd/src/fallback.rs#L61) handles missing characters and distinguishes traditional and simplified Chinese. Coverage depends on installed fallback fonts.

The [per-thread cache](../../crates/vint-osd/src/lib.rs#L249) reuses greyscale masks by character, size, weight and fallback choice. It clears when the next insertion would exceed 2,048 entries or 4 MiB of masks. Oversized masks bypass the cache. The Windows fallback uses the metrics of the replacement glyph (`?`) when the requested glyph is missing. The [picture cache](../../crates/vint-gpu/src/overlay.rs#L1165) still skips unchanged panels. Output encoding, submission and [pipeline accounting](pipeline-counts.md) stay separate from typography.

## Dusk palette

The [shared palette](../../crates/vint-osd/src/mocha.rs) uses #26263D ink, white text, #FFD3FF accents and #BCBDD3 secondary labels. The legacy named colours remain available for graph series. The [Bebas Neue licence](../../assets/fonts/bebas-neue/OFL.txt) travels with the font and the Kumbh Sans licence in the package. Use the display face for headings and prompts. Use VINT Figures for tabular values.

[Theme selection](../../crates/vint-gpu/src/overlay.rs) recognises VINT_THEME_ACCENT=#FFD3FF and VINT_THEME_BG=#26263D. Explicit pairs take precedence over a named theme. The original INI token Purple selects VINT · Dusk in the desktop launcher.

## Focused checks

Run the language tests separately because they select a process-wide locale. These CPU checks do not require a game launch or a save.

```powershell
cargo test --offline --locked -p vint-osd
cargo test --offline --locked -p vint-gpu --lib --features bench -- pipeline_osd osd_typography
cargo test --offline --locked -p vint-gpu --lib --features bench -- pipeline_panel_languages --ignored --test-threads=1
```

For a visual check, inspect the startup meter, bare FPS counter, HUD and F10 at fractional DPI. Look for clipped accents, moving digits and identical boxes in place of distinct letters.
