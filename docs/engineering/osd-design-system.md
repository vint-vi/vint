---
id: "osd-design-system"
title: "VINT on-screen display design system"
kind: "source"
revision: "9aff3433bc5c2e986d036f056c397331499734a70182c1bb5aca2adc5cfebf9e"
tags: ["OSD","design system","UI","moodboard","typography","HUD","F9","F10","settings","notifications","Bebas Neue","Kumbh Sans"]
symbols: ["Panel","Band","Grid","show_controls","show_hud","show_pad","summary","gauge","PerfOverlay","progress_panel","show_at_top_numbered"]
---

# VINT on-screen display design system

Reviewed 30 December 2026 against the full-renderer worktree based on the revision above. The [design tokens](osd-design-tokens.json) record reference geometry. For the running panels, see [typography, sampling and composition](osd-typography.md).

The regular and native renderers share the Dusk palette, embedded fonts and [gauge painter](../../crates/vint-osd/src/lib.rs#L468). Both default to 80% background opacity. Keep text, focus, graphs and warning stripes independent of the backing. Both renderers can blur the scene behind translucent panels. Direct reads [the launcher palette](../../native/crates/enginehook-d3d12/src/overlay/panel/palette.rs) once for F9 and F10. All seven palettes keep accent and status text at 4.5∶1 or higher on the opaque panel. The accent lifts toward white when necessary. Warnings and the focus band keep their fixed colours. Opacity and the underlying scene affect actual contrast.

## F9 performance

Press F9 to cycle from hidden to compact to expanded and back to hidden. Expanded keeps the compact rows in order and adds detail below. The full F10 menu hides performance readings until it closes. On the [full renderer](full-renderer.md#fsr-4-inputs-and-presentation), the [generated rate](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs) appears as `+N FG` alongside the real frame rate. Only successful extra presentations contribute.

| In display order | What to show |
|---|---|
| Game rate | Game FPS and mean frame time in ms. On regular VINT, the optional rate in parentheses includes generated presents. |
| Variance and graph | Frame-time variance in ms², followed by one bar per game interval. Pink marks an interval longer than 1.5 times the graph median. |
| Lows and stutters | 1% and 0.1% low FPS, then the share and count of stuttering frames. Show a dash while samples accumulate. |
| Gauges | Game CPU, GPU, PC RAM and VRAM. Keep each percentage inside its arc and its label below. An unavailable reading gets a dash. The arc stops at 100% even when the number exceeds it. |

The [regular summary](../../crates/vint-gpu/src/overlay/perf.rs#L1099) honours the groups enabled in the F10 HUD tab. It can also show temperature, memory amounts, the video memory budget bar, errors and recording status. The PC RAM gauge covers the whole machine. The RAM amount below it covers the process. Expanded adds CPU, GPU, memory pools, render and presentation settings, pipelines, controller and version details. The [HUD menu](../../crates/vint-hle/src/settings/menu.rs#L1785) saves group switches in `hud.ini`. Its F9 mode lasts for the session.

The [native panel](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs#L180) reuses the entire compact image at the top of expanded. It includes controller power when known. Expanded adds render dimensions, upscaler and version, a ten-second graph, an explanation of frame limits, CPU and busiest thread, memory and page file use, pipeline counts and hardware names. The GPU gauge uses the busiest engine on native and the host busy reading on regular VINT. See [F9 timing and readings](osd-typography.md#f9-timing-and-readings) before comparing captures.

The [launcher](../../launcher/FullRendererSettings.cs#L208) maps its three choices to `perf_overlay=off`, `compact` or `full` in `enginehook-settings.ini`. The [native settings hub](../../native/crates/enginehook-settings/src/hub.rs#L436) saves a mode change immediately during play or on closing F10 if the menu is open. An unchanged launcher choice preserves the saved native selection.

## F10 settings

The [regular menu](../../crates/vint-gpu/src/overlay/settings.rs#L144) uses the L1 full-screen Dusk backdrop, slanted tabs and two columns for settings and help. Its Picture editor follows L3 over the live scene.

The [native menu](../../native/crates/enginehook-settings/src/menu_view.rs#L364) centres a 1000 × 760 logical panel over play. The [tabs](../../native/crates/enginehook-settings/src/menu.rs) are Graphics, Advanced, Display, Overlay and Game. Overlay controls the performance mode, corner, panel size, menu text size and interface language. Group links appear beside the scrolling list where applicable. The detail card sits below the rows. Status messages can replace the footer controls.

The [native painter](../../native/crates/enginehook-adapter/src/title_settings/menu_picture.rs) slants tab shapes and keeps type and hit areas upright. [F10 widgets](../../native/crates/enginehook-settings/src/menu_view.rs) use square buttons, segmented preset choices, steppers with drawn chevrons, and a square description footer. Two-state switches keep the localized value next to a moving handle. Settings with an additional game default keep both arrows. The small round marks indicate changes and timing. Fixed or automatic controller hints identify one family at a time.

The launcher’s [FocusBand](../../launcher/Theme.xaml), the [regular settings panel](../../crates/vint-gpu/src/overlay/settings.rs) and the native focus row use a [neutral ramp](../../crates/vint-osd/src/mocha.rs) with a light border. Place dark text on the light part of the band. The native value field and arrow backgrounds keep the trailing controls readable. Solid accent colours are independent.

| Native [keyboard controls](../../native/crates/enginehook-settings/src/input.rs) | Action |
|---|---|
| Up / Down, Home / End | Move one row or jump to the first or last row. |
| Left / Right, Enter | Step a value. Enter advances, activates a button or follows a dependency. |
| Tab / Shift+Tab, Page Down / Page Up | Change tab. |
| Shift+Down / Shift+Up | Change group. |
| Delete or Backspace | Reset the selected row. |
| Escape or F10 | Close the menu. |

Mouse actions use the same areas as the rendered controls. On a gamepad, shoulders change tabs and triggers change groups. On native, F6 defaults to the [frame log](../../native/apps/enginehook/src/frame_log.rs).

## Regular VINT picture adjustment and control handoff

| Board | Input | Visible result |
|---|---|---|
| V1 | Select an adjustable Picture row with A or Enter | Remember the tab, scroll position and row. Replace the full backdrop with the live scene and open the compact panel on the selected value. |
| V2–3 | Adjust left or right | Show the preview separately from the saved value. For reversible controls like [exposure](../../crates/vint-gpu/src/planes.rs), preview immediately in memory. Defer file writes until Apply. |
| V4 | Apply with A or Enter | Commit once and keep the scene visible. Report saved only after successful persistence. If the write fails, distinguish the active session value from the previous saved value and offer retry or cancel. |
| V5–6 | Click the right stick (RS or R3) or press F6 | Toggle between menu and game input. Keep the active or temporary value unchanged. In game control, replace the white focus band with a transparent row and pink edge. Keep the panel visible and show only the return prompt. |
| V2–6 | Back with B or Escape while the menu owns input | Cancel an uncommitted preview first. A clean Back restores the full F10 menu on the same row. Closing F10 entirely discards any uncommitted preview. |
| V7 | Apply a reset-bound change | Stage the request until confirmed. Request one renderer reset when supported. Show the active mode until the [runtime status](../../crates/vint-hle/src/settings.rs) confirms the result. |
| V8 | Save a next-start setting | Show the saved request and active value separately. Do not simulate an immediate change. A launcher-locked row offers help only. |

The review editor measures 764 × 530 at (43, 37). While F9 is visible it docks at (1753, 37) so the HUD keeps its upper-left position. Check long notices against both panels and leave the centre of play clear.

The [input hub](../../crates/vint-hle/src/modules/gameinput.rs) reserves R3 and F6 while adjusting picture settings. The [editor](../../crates/vint-hle/src/settings/menu.rs) keeps its selection when pinned and releases input capture, including the [mouse paths](../../crates/vint-hle/src/mousehook.rs). The running panel adjusts its height to the content. A handoff preserves the pause state. Shoulder buttons move between editable settings after applying or cancelling a change. Exposure, sharpening and unlocked [HDR controls](hdr.md) preview directly when supported by the output. For a new setting use the existing choice and application paths. Add a live preview only for an effect with a reversible setter and a known value to restore. Test cancel, failed writes and exit during a preview.

## Launcher

Keep the [desktop sidebar](../../launcher/Shell.xaml#L24) solid `#26263D` at all opacity settings. Left-align the [wordmark](../../assets/vint-wordmark.png) without a subtitle at 205 DIP wide, 165 DIP in short windows and 102 DIP in the compact rail. The [render checks](../../launcher/tests/Program.cs) confirm that it fits.

Build launcher screens with [Theme.xaml](../../launcher/Theme.xaml) and [Pages.cs](../../launcher/Pages.cs). Keep headings condensed, align editable controls to the value column and invert the focused row with FocusBand. Keep tab order complete in compact mode. The [pad router](../../launcher/PadNavigation.cs) uses the D-pad or left stick to traverse, left/right to adjust and a keyboard or file picker for controller-only input.

## Start a new screen

1. Identify what the user needs to see while acting. For many related options, start with the two-column settings layout. To keep the scene visible, use a left rail with inline help. To judge a visual change, use a compact adjustment panel. For information alone, use a corner HUD or a short top-centre notice.
2. Choose one primary action. Keep the selected value, the currently active value and the time of application distinct. Label the state explicitly wherever colour could be ambiguous.
3. Lay out the longest translated value and its units first. Reserve a stable right edge. Let the label use the remaining space. Check the same row in browse, edit and unavailable states.
4. Use the full 2560 × 1440 coordinate space for an initial review. Show real control names and plausible data, and mark invented readings as examples. Compare the same task over a bright scene, a dark scene and a busy map.

## Reference moodboard

Eight user-supplied images inform the design. The notes below preserve their useful characteristics without distributing title assets. Captures 1–6 and 8 are 2560 × 1440. Capture 7 measures 2531 × 1168. Coordinates below are approximate visible pixels from the upper left. They do not establish the original engine's units or font names.

| Capture | What to borrow | Where to use it |
|---|---|---|
| 1 · Look sensitivity | Plum at lower left, orchid light at upper right, palms well below help text. A continuous white selection with a pearly tail. | Full settings and adjustable values |
| 2 · Controller | Uniform rows even when steppers, switches and sliders alternate. A fading list edge and narrow scroll thumb. | Scrolling and mixed controls |
| 3 · HDR calibration | A square ink panel at (43, 37), about 693 × 528. The active row expands vertically to fit a wide track. | Live adjustment, progress and HUD |
| 4 · Visual effects | A 943 × 530 preview below a fine rule, with a short caption and selective bold emphasis. | Help with genuine visual evidence |
| 5 · Readability | A muted slash separates the current choice from its total. Value, fraction and arrows have different anchors. | Enumerated choices |
| 6 · Control scheme | A narrower 650 px list leaves space for an illustrated mapping. Radio rings and controller prompts share an axis. | Bindings and alternate layouts |
| 7 · Pause | A 696 px translucent ink rail over defocused light, 96 px row pitch, about 640 × 85 focus area. Outline icons invert with text. | Inline settings over play |
| 8 · Map | A translucent 123 px header, pink underline for the active tab, outlined action labels and a limited yellow attention mark. | Persistent navigation and busy backgrounds |

## Geometry and whitespace

| Part | Reference at 1440p | Rule for new layouts |
|---|---|---|
| Safe area | Left and right about 43 px. Title ink begins near (45, 44). | Align headings to the outside edge. Inset row content another 22 px. |
| Tabs | y 102–149. About 6 px of lean over 47 px. | Shear the tab shape only. Leave about 7 px between shapes. Active tab is white with near-black type. Use a pink underline instead on a dark navigation band. |
| Main regions | Left x 43–1292. Help x 1574–2517. Gap 282 px. | Start both heading caps near y 258. Keep the gap open apart from the 11 px rounded thumb near x 1302. |
| List | First row y 317. Centres near 363, 454, 545. | Use a 91 px pitch, vertically centre the ink, fade the 2 px divider towards the value. Leave about 68 px between the previous row and the next section's cap top. |
| Help | Rule near y 316. First text ink near y 361. | Set 52 px line spacing. With a preview, start the image near y 339 and place the caption below it. Keep emphasis sparse. |
| Footer | List count near x 44, y 1160. Last prompt centre near (2488, 1382). | Keep the page position apart from the choice fraction. Right-align the prompt group. Stack vertically at about 69 px pitch when space is narrow. |

For the regular full-screen menu, scale uniformly by the smaller of output width / 2560 and output height / 1440. Centre the settings composition. Pin notices and HUD to their safe edges. Snap thin strokes to physical pixels. Reflow long text or move controls below a label before reducing type. On ultrawide screens extend the backdrop and preserve the reading width. These are proposed adaptations. Only one full reference size was supplied.

## Colour and type

| Role | Swatch or starting size | Use |
|---|---|---|
| Ink | `#2D2D41` | Sampled selected text and dark panel colour. Use the shared `#26263D` backing at 80% by default. Preserve user opacity and blur choices. |
| Paper | `#FFFFFF` | Primary light text and the first 78% of focus. Fade through #DDDDDD at 91% to #424242. Use a square #E5E5E5 border. |
| Control | `#FFD3FF` | Sampled slider fill. Use sparingly for active indicators, hitches and secondary rates. Pair with a position, shape or text label. |
| Atmosphere | `#664079`, `#975DA1`, `#DE7BCF` | Samples at bottom left, top left and top right of capture 1. Keep any silhouette away from controls. Darken behind long text as required. |
| Attention | `#FFFA94` | Proposed warning accent derived from map markers. Include an actionable message. |
| Display | Bebas Neue Regular 49 px, 109.5% width | Approximate match for flat-sided condensed capitals. Target 35 px visible cap height. Keep tab and prompt caps around 24–25 px using 35 px type. |
| Body | Kumbh Sans Medium 34 px | Mixed case. Try Regular on white focus, Medium on dark, Bold for short emphasis. Use 34–35 px for help. |
| Telemetry | Bebas Neue labels, VINT Figures values, Kumbh Sans units | Use 22, 19 and 38 logical px for labels, values and the main rate. Use a 25 px logical row pitch on regular VINT. Right-align readings and protect decimals, % and ms². |

The reference word SETTINGS measures about 149 × 35 px and AIM & LOOK SENSITIVITY about 387 × 35 px. “Vertical Look Sensitivity” spans 385 px of visible ink. At the comparison sizes, Kumbh Sans Medium 34 px measured 384 px and Outfit 450 at 36 px measured 383 px using Pillow text bounds. Raster bounds, advances and perceived weight differ. Kumbh Sans is the body face because its fit is close and the project already has it. Recheck weight and line metrics in the [glyph renderer](../../crates/vint-osd/src/lib.rs) with [fallback](../../crates/vint-osd/src/fallback.rs). [Bebas Neue](https://github.com/google/fonts/tree/main/ofl/bebasneue) ships with the [OFL notice](../../assets/fonts/bebas-neue/OFL.txt). VINT Figures adapts the tabular numbers and angled 1 from Outfit. Use this family for values and counters. Retain Bebas Neue digits within display labels and controller prompts.

At 1440p the [regular renderer](../../crates/vint-gpu/src/overlay.rs) starts compact and expanded F9 at 1.16 and 1.02 scale before fitting them to the available space. The gauges occupy four rows. Preparation and notices use 1.20, the Picture editor uses 1.18 and full-screen settings use 85% of their initial type sizes.

The [native scale](../../native/crates/enginehook-settings/src/hud.rs#L248) accounts for output height, Windows scaling and the selected size. Both F9 modes fit using the expanded bounds, so the width stays constant. The [native layout](../../native/crates/enginehook-d3d12/src/overlay/panel/draw.rs#L61) uses 348 × 327 logical units for compact and 348 × 938 for expanded. It leaves 27 units between the lows and stutter baselines and uses 62-unit dials.

## Component recipes

- **Focus and navigation.** Use one full-width focus band in the active list. Invert the label, value, chevrons and icon together. Keep separators outside the band. Use white outlines for idle tabs. Reserve rounded geometry for the thumb, switches, radio controls and input glyphs.
- **Choice.** Align the value end near x 1010, current / total around x 1046 / 1124, chevrons at x 1190 and 1239. In the regular menu, show edit chevrons only while choosing. Browsing left or right changes tabs. Count Auto or Default when offered. A three-state override needs a choice even when the current value reads On.
- **Slider.** Use a 240 × 18 px track with a dark edge and an 8 × 28 px outlined handle. Put a readable value alongside. Use the setting's discrete index divided by the last index for the position. Vibration 100% is halfway along 0–200%. Mouse sensitivity uses thirteen unequal steps. Numerical precision survives the layout.
- **Switch and radio.** Put an On or Off label before an 82 × 40 px track with a 28 px knob. Move the knob with state. For mutually exclusive visible items use a 44 px ring and 28 px centre. A solid centre means selected.
- **Prompts.** Label first, glyph second. Allow about 14 px between them. Use 40–42 px circular face buttons and wider keyboard caps, with dark outlines when floating. Keep keyboard letters in keycaps. Use the active device's symbols and actual [binding map](../../crates/vint-hle/src/modules/gameinput.rs). Preserve [PlayStation names](../../crates/vint-hle/src/modules/gameinput/padcfg.rs). For a lock, pending change or failure, replace the unavailable action with explanatory copy.
- **Read-only panels.** Use one square backing with inset text and subtle section rules. A meter has no draggable handle. For a short notice, use a single condensed line and a narrow leading accent. Add one mixed-case recovery line if needed.

## VINT surfaces and state checks

| Board | Owner | Behaviour to preserve |
|---|---|---|
| S1, S4, S9 | [Picture and Untested](../../crates/vint-hle/src/settings/menu.rs), [setting definitions](../../crates/vint-game/src/settings.rs) | Display only available rows. The launcher owns the hidden upscaler choice. Distinguish current, requested, fixed, unsupported, immediate, renderer reset and next start. Explain unverified effects. |
| S2, S3, S8 | [Controls](../../crates/vint-hle/src/modules/gameinput/mnk.rs) | Preserve keyboard, mouse and wheel capture, Escape to cancel, Delete to clear and separate reset, restart and quit choices. Surface possible progress loss. |
| S5–7 | [HUD and Pad](../../crates/vint-hle/src/settings/menu.rs) | F9 mode is session-only. Item switches persist. Show profile status, marker count, save failures and pad power. A pad rebind swaps two buttons. |
| H1–2 | [Regular performance](../../crates/vint-gpu/src/overlay/perf.rs), [native panel tests](../../native/crates/enginehook-d3d12/src/overlay/panel/tests.rs) | Keep summary order and gauge values in expanded. With fixed inputs and scale, the native compact pixels must match the top of expanded. Check disabled groups separately on regular VINT. |
| P1–2 | [Preparation](../../crates/vint-gpu/src/pipeline/make.rs#L2171) | Fill from done / total. Omit the fraction when total is zero. Keep known pipelines separate. |
| Native F10 | [Menu checks](../../native/crates/enginehook-adapter/src/title_settings/menu_picture_tests.rs) | Verify focus contrast, translated text and click targets after scrolling and scaling. |
| Native notices | [Placement](../../native/crates/enginehook-settings/src/hud.rs#L380), [composition](../../native/crates/enginehook-d3d12/src/overlay.rs) | Keep loading, compilation and frame log messages visible independently of F9. Stack striped notices at the top centre, clearing the performance panel. Use the two-row [pipeline progress panel](pipeline-counts.md#offline-warmup) for compilation with an accent meter, finished and submitted jobs and the separate known count. Draw notices after performance and before the menu. |
| N1–2 | [Clipboard](../../crates/vint-gpu/src/screenshot.rs), [performance profiles](../../crates/vint-gpu/src/play_profile.rs) | Preserve success, start, marker, saved, limit and failed states. Two-second notices share the top slot. An older expiry must leave a newer message alone. |

Use the live settings table for the editable row set. The [overlay](../../crates/vint-gpu/src/overlay.rs) hides telemetry behind the full settings screen, restores it over play and centres status at the top. Moving or widening these surfaces requires a collision check with all three visible.

## Before approving a new design

Check 720p, 1080p, 1440p and ultrawide layouts, fractional DPI and opaque and translucent panels against high-contrast detail. Check SDR on both renderers and HDR where supported. Try long German labels, both Chinese locales, accents and changing digit counts. Test the longest error with expanded F9 visible. Preserve launcher themes, [pipeline accounting](pipeline-counts.md), actual input behaviour and stable row positions. Record visual approval separately from runtime verification. The draft boards are static examples.
