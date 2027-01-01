---
id: "osd-typography"
title: "VINT overlay typography"
kind: "source"
revision: "2f2a2bd26fb5bff83feb8647202b407d800789608bd99b9f5458a729e0a4149d"
tags: ["OSD","HUD","Kumbh Sans","font","DPI","localisation","themes","Mocha","startup"]
symbols: ["rasterize","gauge","Grid","VINT_THEME","VINT_THEME_ACCENT","VINT_THEME_BG","overlay_blur","overlay_opacity"]
---

# VINT overlay typography

The [overlay](../../native/crates/enginehook-d3d12/src/overlay.rs) embeds its fonts and draws F9, notices and F10 itself. The title draws its own interface. See the [design system](osd-design-system.md) for menu controls and panel order.

## Background and composition

The [launcher](../../launcher/Options.cs) sets background opacity as a whole percentage. The default is 80%. Keep text, focus, graph marks and warning stripes legible independently of the backing.

| Surface | Behaviour |
|---|---|
| F9 and notices | [`overlay_opacity`](../../native/crates/enginehook-settings/src/file.rs) accepts 0–100 in `enginehook-settings.ini`. An omitted key uses the default. The parser rejects out-of-range values. |
| F10 | The [menu painter](../../native/crates/enginehook-adapter/src/title_settings/menu_picture.rs) uses the same backing opacity. An opaque white-to-dark-grey band with a light outline marks focus. |
| Blur | The [launcher](../../launcher/FullRendererSettings.cs) writes `overlay_blur = on` when Background blur is selected. It is off by default. |

The [canvas](../../native/crates/enginehook-d3d12/src/overlay/panel/canvas.rs) blends greyscale coverage into premultiplied RGBA pixels. Workers prepare the [buffered pictures](../../native/crates/enginehook-d3d12/src/overlay/panel/show.rs) outside the present thread. The [present pass](../../native/crates/enginehook-d3d12/src/overlay.rs) draws performance, notices and menu in that order. When blur is enabled, the [blur pass](../../native/crates/enginehook-d3d12/src/overlay/blur.rs) copies each visible panel rectangle into a separate reusable buffer per layer and back buffer. Each layer therefore sees previously drawn layers. The [pixel shader](../../native/crates/enginehook-d3d12/shaders/overlay_panel.hlsl) filters only translucent pixels with a 5×5 binomial filter clamped to the panel. On [HDR10 output](full-renderer.md#hdr-and-tone-mapping) it decodes PQ, filters and blends in linear light, then encodes once. Disabling blur skips these background copies.

The [shared motion curve](../../crates/vint-osd/src/lib.rs) uses 185 ms to open and 145 ms to close. [F9 and F10 motion](../../native/crates/enginehook-d3d12/src/overlay/motion.rs) starts with the first available picture. On exit, the current back buffer reacquires the published slot and checks its stamp before use. The [panel shader](../../native/crates/enginehook-d3d12/shaders/overlay_panel.hlsl) projects a scaled picture about the centre with opposite tilt on exit. Settled pictures use exact pixel coordinates. Notices stay stationary. A visual comparison on SDR and HDR hardware remains open.

## F9 timing and readings

F9 cycles through compact, expanded and hidden. Both visible modes draw game FPS, frame time, frame-time variance, a graph, lows, stutters and utilisation gauges. Expanded adds detail below [the same compact image](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs). Switching between visible modes preserves the frame history. Hiding the panel resets the sample window.

| Reading | Source |
|---|---|
| Rate and variance | [Refresh every 250 ms](../../native/crates/enginehook-d3d12/src/overlay/panel.rs). [Use the latest interval and preceding intervals that fit in one second](../../native/crates/enginehook-d3d12/src/overlay/panel/times.rs). System readings and lows refresh once a second. |
| Graph | One bar per interval in the rate window. Expanded adds a separate ten-second trace of the longest frame in each slice. |
| GPU | The [system reader](../../native/crates/enginehook-d3d12/src/overlay/panel/system.rs) reports the busiest GPU engine. |
| Generated frames | `+N FG` beside the game rate. Only successful extra presents count. |

Variance is the mean squared deviation of the game intervals used for the FPS figure, in ms². Fewer than two samples show a dash. The sampler waits for 100 frames before reporting lows and stutters over the last minute. A graph bar changes colour above 1.5 times the graph median. A stutter must exceed both twice the minute median and that median plus 4 ms. The two indicators therefore need not agree.

The [shared 270° gauge](../../crates/vint-osd/src/lib.rs#L468) supplies pixel coverage. Game CPU measures the process share of all cores. PC RAM measures physical memory in use across the machine. VRAM measures the program’s local video memory against its budget. Clamp the arc at 100% while keeping the numeric overage. Show a dash for unavailable readings.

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

[Grid::paint](../../crates/vint-osd/src/lib.rs#L313) uses 12-pixel logical columns and scales the TrueType outlines for each output. Emit spans in increasing column order. Labels have proportional spacing, digits keep a fixed advance, and a value ending at the panel edge stays right aligned. The first span of a head row uses double size. [Windows fallback](../../crates/vint-osd/src/fallback.rs) handles missing characters and distinguishes traditional and simplified Chinese. Coverage depends on installed fallback fonts.

The [glyph cache](../../native/crates/enginehook-d3d12/src/overlay/panel/canvas.rs) calls [`vint_osd::rasterize`](../../crates/vint-osd/src/lib.rs#L197) for a mask, baseline-relative origin and advance. A missing character falls through to the existing GDI fonts in [interface language order](../../native/crates/enginehook-adapter/src/title_settings/menu_picture.rs). The same advances drive measurement and drawing. Pipeline captions and right-aligned counts share the title font and baseline. [Pixel tests](../../native/crates/enginehook-adapter/src/title_settings/tests/hud_picture.rs) compare their visible bounds across output sizes. The menu fits long labels before adding an ellipsis. Keep the [notice placement](../../native/crates/enginehook-settings/src/hud.rs#L418) and the [panel dimensions](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs#L61) in agreement.

## Dusk palette

The [shared palette](../../crates/vint-osd/src/mocha.rs) uses #26263D ink, white text, #FFD3FF accents and #BCBDD3 secondary labels. The legacy named colours remain available for graph series. The [Bebas Neue licence](../../assets/fonts/bebas-neue/OFL.txt) travels with the font and the Kumbh Sans licence in the package. Use the display face for headings and prompts. Use VINT Figures for tabular values.

The original INI token Purple selects VINT · Dusk in the launcher. Direct reads [the launcher palette](../../native/crates/enginehook-d3d12/src/overlay/panel/palette.rs) from `VINT_THEME_ACCENT` and `VINT_THEME_BG` at startup.

## Focused checks

Run the language tests separately because they select a process-wide locale. These CPU checks do not require a game launch or a save.

```powershell
cargo test --offline --locked -p vint-osd
cd native
cargo test --offline --locked -p enginehook-d3d12 --lib overlay::
```

The [panel tests](../../native/crates/enginehook-d3d12/src/overlay/panel/tests.rs) compare the complete compact image with the top of expanded at several scales. The [menu checks](../../native/crates/enginehook-adapter/src/title_settings/menu_picture_tests.rs) cover translated labels, focus contrast and click targets. The [notice checks](../../native/crates/enginehook-adapter/src/title_settings/tests/hud_picture.rs) cover status stripes, placement and high-DPI sizes. Sample images use synthetic readings.

For visual review, compare compact and expanded F9, notices and F10 at fractional DPI. Look for clipped accents, moving digits, missing glyphs and percentages that touch a gauge arc. Verify that a missing reading remains distinct from zero.
