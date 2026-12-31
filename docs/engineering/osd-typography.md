---
id: "osd-typography"
title: "VINT overlay typography"
kind: "source"
revision: "9a873c73453df9d078851f4ccb3692621911f78b1dcd728311b88efcf178f1cd"
tags: ["OSD","HUD","Kumbh Sans","font","DPI","localisation","themes","Mocha","startup"]
symbols: ["Grid","Text","Cache","text_grid","raster","pick_palette","rasterize","gauge","VINT_THEME","VINT_THEME_ACCENT","VINT_THEME_BG","overlay_blur","VINT_OVERLAY_BLUR"]
---

# VINT overlay typography

Reviewed 30 December 2026 against the full-renderer worktree based on the revision above. The [regular VINT overlay](../../crates/vint-gpu/src/overlay.rs) and the [native overlay](../../native/crates/enginehook-d3d12/src/overlay.rs) use the same embedded fonts, Dusk colours and radial gauge painter. Each renderer owns its layout, measurements and composition. The title draws its own interface. See the [design system](osd-design-system.md) for menu controls and panel order.

## Background and composition

The [launcher](../../launcher/Options.cs) sets background opacity as a whole percentage. The default is 80%. Keep text, focus, graph marks and warning stripes legible independently of the backing.

| Surface | Regular VINT | Native renderer |
|---|---|---|
| F9 and notices | [`VINT_OVERLAY_OPACITY`](../../crates/vint-gpu/src/overlay/composite.rs#L138) accepts 0–100. Missing or invalid values use 80%. | [`overlay_opacity`](../../native/crates/enginehook-settings/src/file.rs#L294) accepts 0–100 in `enginehook-settings.ini`. An omitted key uses the default. The parser rejects out-of-range values. |
| F10 | The [full-screen settings menu](../../crates/vint-gpu/src/overlay/settings.rs#L144) uses the Dusk artwork. The smaller Picture editor uses the overlay opacity. | The [menu painter](../../native/crates/enginehook-adapter/src/title_settings/menu_picture.rs#L13) uses the same backing opacity as F9 and notices. An opaque white-to-dark-grey band with a light outline marks focus. |
| Blur | `VINT_OVERLAY_BLUR=1` enables scene filtering behind translucent panels. | The [launcher](../../launcher/FullRendererSettings.cs) writes `overlay_blur = on` when Background blur is selected. Both paths default to Off. |

The regular [rasterizer](../../crates/vint-gpu/src/overlay.rs#L630) preserves glyph coverage separately from panel colour. The [compositor](../../crates/vint-gpu/src/overlay/composite.rs) leases a private GPU buffer per in-flight panel. Its [compute shader](../../crates/vint-gpu/src/overlay/composite.hlsl) blends in the output format with an optional 5×5 binomial filter clamped to panel bounds. If pipeline creation or scratch allocation fails, the panel uses its direct copy.

The native [canvas](../../native/crates/enginehook-d3d12/src/overlay/panel/canvas.rs) blends greyscale coverage into premultiplied RGBA pixels. Workers prepare the [buffered pictures](../../native/crates/enginehook-d3d12/src/overlay/panel/show.rs) outside the present thread. The [present pass](../../native/crates/enginehook-d3d12/src/overlay.rs) draws performance, notices and menu in that order. When blur is enabled, the [native pass](../../native/crates/enginehook-d3d12/src/overlay/blur.rs) copies each visible panel rectangle into a separate reusable buffer per layer and back buffer. Each layer therefore sees previously drawn layers. The [pixel shader](../../native/crates/enginehook-d3d12/shaders/overlay_panel.hlsl) filters only translucent pixels with the same 5×5 weights and edge clamp. On [HDR10 output](full-renderer.md#hdr-and-tone-mapping) it decodes PQ, filters and blends in linear light, then encodes once. Disabling blur skips these background copies.

The [shared motion curve](../../crates/vint-osd/src/lib.rs) uses 185 ms to open and 145 ms to close. Native [F9 and F10 motion](../../native/crates/enginehook-d3d12/src/overlay/motion.rs) starts with the first available picture. On exit, the current back buffer reacquires the published slot and checks its stamp before use. The [panel shader](../../native/crates/enginehook-d3d12/shaders/overlay_panel.hlsl) projects a scaled picture about the centre with opposite tilt on exit. Settled pictures use exact pixel coordinates. Notices stay stationary. A visual comparison on SDR and HDR hardware remains open.

## F9 timing and readings

Both renderers cycle through compact, expanded and hidden. Each draws game FPS, frame time, frame-time variance, a graph, lows, stutters and utilisation gauges. Expanded adds detail below those rows. Switching between visible modes preserves the frame history. Hiding the panel resets the sample window. The [regular sampler](../../crates/vint-gpu/src/overlay/perf.rs#L1099) supports independent groups in F10. The [native panel](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs#L179) draws the same compact image at the top of both modes.

| Reading | Regular VINT | Native renderer |
|---|---|---|
| Rate and variance | Refresh every 500 ms. Walk back through at most 152 game intervals until they cover about one second. `FRAME VAR` follows the FPS group. | [Refresh every 250 ms](../../native/crates/enginehook-d3d12/src/overlay/panel.rs#L189). [Use the latest interval and preceding intervals that fit in one second](../../native/crates/enginehook-d3d12/src/overlay/panel/times.rs#L76). System readings and lows refresh once a second. |
| Graph | Up to 152 recent frame times. | One bar per interval in the rate window. Expanded adds a separate ten-second trace of the longest frame in each slice. |
| GPU | The [host meter](../../crates/vint-gpu/src/overlay/perf.rs#L228) supplies the busy percentage. | The [system reader](../../native/crates/enginehook-d3d12/src/overlay/panel/system.rs) reports the busiest GPU engine. |
| Generated frames | A parenthesised rate includes generated presents while generation is active. The expanded `FRAME PACING` row reflects the [active presentation path](../../crates/vint-gpu/src/pacing.rs). | The native launcher disables generation. Only the game rate is shown. |

Variance is the mean squared deviation of the game intervals used for the FPS figure, in ms². Fewer than two samples show a dash. Both samplers wait for 100 frames before reporting lows and stutters over the last minute. A graph bar changes colour above 1.5 times the graph median. A stutter must exceed both twice the minute median and that median plus 4 ms. The two indicators therefore need not agree.

The [shared 270° gauge](../../crates/vint-osd/src/lib.rs#L468) supplies pixel coverage to each renderer. Game CPU measures the process share of all cores. PC RAM measures physical memory in use across the machine. VRAM measures the program’s local video memory against its budget. Clamp the arc at 100% while keeping the numeric overage. Show a dash for unavailable readings.

On 26 December 2026 a separate Radeon indoor run with 60% opacity and blur showed a readable compact VINT variance row with superscript units over the live scene. That observation predates the shared gauges and native layout.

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

The [regular HUD](../../crates/vint-gpu/src/overlay.rs#L619) uses Bebas Neue for the FPS unit and left labels, VINT Figures for tabular numbers and Kumbh Sans for units. The [corner grid](../../crates/vint-gpu/src/overlay.rs#L326) has a 25-pixel logical pitch. A gauge band occupies four rows. The [scale calculation](../../crates/vint-gpu/src/overlay.rs#L502) applies a minimum of 0.75 before fitting the available area. Full-screen settings preserve their own grid and use 85% of the original font sizes.

[Grid::paint](../../crates/vint-osd/src/lib.rs#L313) uses 12-pixel logical columns and scales the TrueType outlines for each output. Emit spans in increasing column order. Labels have proportional spacing, digits keep a fixed advance, and a value ending at the panel edge stays right aligned. The first span of a head row uses double size. [Windows fallback](../../crates/vint-osd/src/fallback.rs) handles missing characters and distinguishes traditional and simplified Chinese. Coverage depends on installed fallback fonts.

The regular [per-thread cache](../../crates/vint-osd/src/lib.rs#L284) reuses greyscale masks by character, size, weight and fallback choice. It clears when the next insertion would exceed 2,048 entries or 4 MiB of masks. Oversized masks bypass the cache. The Windows fallback uses the metrics of the replacement glyph (`?`) when the requested glyph is missing.

The native [glyph cache](../../native/crates/enginehook-d3d12/src/overlay/panel/canvas.rs) calls [`vint_osd::rasterize`](../../crates/vint-osd/src/lib.rs#L197) for a mask, baseline-relative origin and advance. A missing character falls through to the existing GDI fonts in [interface language order](../../native/crates/enginehook-adapter/src/title_settings/menu_picture.rs). The same advances drive measurement and drawing. Pipeline captions and right-aligned counts share the title font and baseline. [Pixel tests](../../native/crates/enginehook-adapter/src/title_settings/tests/hud_picture.rs) compare their visible bounds across output sizes. The menu fits long labels before adding an ellipsis. Keep the [notice placement](../../native/crates/enginehook-settings/src/hud.rs#L380) and the [panel dimensions](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs#L60) in agreement.

## Dusk palette

The [shared palette](../../crates/vint-osd/src/mocha.rs) uses #26263D ink, white text, #FFD3FF accents and #BCBDD3 secondary labels. The legacy named colours remain available for graph series. The [Bebas Neue licence](../../assets/fonts/bebas-neue/OFL.txt) travels with the font and the Kumbh Sans licence in the package. Use the display face for headings and prompts. Use VINT Figures for tabular values.

Regular VINT [theme selection](../../crates/vint-gpu/src/overlay.rs) recognises VINT_THEME_ACCENT=#FFD3FF and VINT_THEME_BG=#26263D. Explicit pairs take precedence over a named theme. The original INI token Purple selects VINT · Dusk in the desktop launcher. The native painter uses the [shared Dusk palette](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs#L24) directly.

## Focused checks

Run the language tests separately because they select a process-wide locale. These CPU checks do not require a game launch or a save.

```powershell
cargo test --offline --locked -p vint-osd
cargo test --offline --locked -p vint-gpu --lib --features bench -- pipeline_osd osd_typography
cargo test --offline --locked -p vint-gpu --lib --features bench -- pipeline_panel_languages --ignored --test-threads=1
```

The native [panel tests](../../native/crates/enginehook-d3d12/src/overlay/panel/tests.rs) compare the complete compact image with the top of expanded at several scales. The [menu checks](../../native/crates/enginehook-adapter/src/title_settings/menu_picture_tests.rs) cover translated labels, focus contrast and click targets. The [notice checks](../../native/crates/enginehook-adapter/src/title_settings/tests/hud_picture.rs) cover status stripes, placement and high-DPI sizes. Sample images use synthetic readings.

For visual review, compare compact and expanded F9, notices and F10 on each renderer at fractional DPI. Look for clipped accents, moving digits, missing glyphs and percentages that touch a gauge arc. Verify that a missing reading remains distinct from zero.
