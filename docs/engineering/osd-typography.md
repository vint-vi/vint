---
id: "osd-typography"
title: "VINT overlay typography"
kind: "source"
revision: "7f9a30373fc712ffde3bdec0cd7f7dc26ae4c5e5"
tags: ["OSD","HUD","Kumbh Sans","font","DPI","localisation","themes","Mocha","startup","co-op"]
symbols: ["Grid","Text","Cache","text_grid","raster","raster_bare","pick_palette","VINT_THEME","VINT_THEME_ACCENT","VINT_THEME_BG"]
---

# VINT overlay typography

VINT draws its own panels with Kumbh Sans. The title still draws its own interface. The [GPU overlay](../../crates/vint-gpu/src/overlay.rs#L461) handles startup progress, notifications, the performance HUD and settings. [Co-op windows](../../crates/vint-coop/src/screen/window/raster.rs#L131) use the same glyphs and keep their own transparent name tags centred above players.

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

## Layout and cost

[Grid::paint](../../crates/vint-osd/src/lib.rs#L151) uses the existing 12-pixel logical columns and scales the TrueType outlines for each output. Emit spans in increasing column order. Labels have proportional spacing, digits keep a fixed advance, and a value ending at the panel edge stays right aligned. The first span of a head row uses double size. [Windows fallback](../../crates/vint-osd/src/fallback.rs#L61) handles missing characters and distinguishes traditional and simplified Chinese. Coverage depends on installed fallback fonts.

The [per-thread cache](../../crates/vint-osd/src/lib.rs#L128) reuses greyscale masks by character, size, weight and fallback choice. It clears at 2,048 entries or 4 MiB of masks. The [picture cache](../../crates/vint-gpu/src/overlay.rs#L709) still skips unchanged panels. Output encoding, submission and [pipeline accounting](pipeline-counts.md) stay separate from typography.

## Mocha accents

The [shared palette](../../crates/vint-osd/src/mocha.rs) uses [Catppuccin Mocha](https://catppuccin.com/palette/) for accents. Keep `#151515` panels, `#101010` title bands, `#F8F8F8` body text, `#393939` selected rows and `#444444` separators. Use mauve headings, sky values, peach fixed settings, green immediate changes and yellow restart labels. The wordmark is shaded after glyph placement. F9 counters, the compilation meter and co-op panels retain the same geometry.

[Theme selection](../../crates/vint-gpu/src/overlay.rs#L336) recognises `VINT_THEME_ACCENT=#CBA6F7` and `VINT_THEME_BG=#151515`. Explicit pairs take precedence over a named `VINT_THEME`. The default works without a launcher. The original INI token Purple selects VINT · Mocha in the desktop launcher.

## Focused checks

Run the language tests separately because they select a process-wide locale. These CPU checks do not require a game launch or a save.

```powershell
cargo test --offline --locked -p vint-osd
cargo test --offline --locked -p vint-coop --lib -- screen::window::raster
cargo test --offline --locked -p vint-gpu --lib --features bench -- pipeline_osd osd_typography
cargo test --offline --locked -p vint-gpu --lib --features bench -- pipeline_panel_languages --ignored --test-threads=1
```

For a visual check, inspect the startup meter, bare FPS counter, HUD and F10 at fractional DPI. Look for clipped accents, moving digits and identical boxes in place of distinct letters.
