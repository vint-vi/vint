---
id: "picture-menu"
title: "Live picture controls in the F10 menu"
kind: "source"
revision: "970d42826b445c3487abeba96c4555d4874e74938a970138a2e1cc472b7bb98a"
tags: ["picture quality","F10","live settings","depth of field","vignette","motion blur","temporal history","scene TAA","heat haze","ray regeneration","shader variants","gamepad"]
symbols: ["ray_regeneration","dof","vignette","motion_blur","motion_blur_limit","motion_blur_scale","temporal_aa","heat_haze","taa","picture::frame_boundary","Variants::selected","shader_replace::apply_vignette","nodof::disabled_container","screenfx::ask_vignette","temporal_aa::disabled_container","heat_haze::disabled_container","queue_reset","verify_picture_variants_on_private_catalog"]
---

# Live picture controls in the F10 menu

Open **F10 → Picture** or press **View + Menu** together. On DualSense use Create + Options, Cross to confirm and Circle to go back. Move with Up/Down, press Enter or A to edit, choose with Left/Right, then confirm with Enter or A. Escape or B cancels an edit. The same button closes the menu when browsing. The [selected row](../../crates/vint-hle/src/settings/menu.rs#L1687) checks for status changes four times per second while the menu is open. This includes pending preset, upscaler and frame generation changes. A requested effect can still be waiting for a matching pass.

The [picture editor](../../crates/vint-hle/src/settings/menu.rs) stays visible after Apply. Exposure, sharpening and unlocked [HDR controls](hdr.md) preview before confirmation. The display and output mode determine which HDR changes are visible. Other options wait for Apply and retain their normal effect timing. Back discards a pending change first. A clean Back returns to the same list row. F6 or a right-stick click (R3) toggles game control while keeping the editor visible. LB/RB or L1/R1 moves between editable settings once the current choice is saved or cancelled. The [input hub](../../crates/vint-hle/src/modules/gameinput.rs) consumes the shortcut while held and passes movement to the game when pinned.

## Controls and defaults

The [settings table](../../crates/vint-game/src/settings.rs#L393) defines the `[picture]` section of `settings.ini`. Confirming a choice [writes that one setting](../../crates/vint-hle/src/settings/menu.rs#L713). The live overrides offer **Default**, **Off** and **On** in that order. Default restores the value at process launch. The [launcher](launcher.md) reasserts its preferences for keys it writes as `default` before launch. The environment supplies defaults without locking these rows.

| Control | Key | What changes |
| --- | --- | --- |
| [FSR preset](frame-generation.md) | `upscaler_mode` | Auto or a named input size. After both FSR frame generation and Ray Regeneration run together, preset and upscaler edits apply at the next start. Otherwise the renderer applies them at reset. |
| FSR upscaling | `fsr_version` | Selects the upscaling provider independently of frame generation. Off uses the game's upscaler. |
| [Frame generation](frame-generation.md) | `frame_gen` | FSR Auto, 4 and 3.1 switch at presentation. Check the active provider below the requested choice. XeSS requires a compatible launch. |
| [Frame-rate cap](frame-generation.md) | `frame_rate` | Total displayed FPS including generation. Left/right cycle presets and up/down move one FPS. Zero removes the cap. |
| [Frame pacing](../../crates/vint-game/src/settings.rs#L701) | `frame_pacing` | Immediate, Smooth or [Smooth+](frame-generation.md#smooth-scheduling-by-game-time), applied at presentation. Default restores the launch preference. Expanded F9 shows the active mode in the frame generation group. |
| [FSR Ray Regeneration](ray-regeneration.md) | `ray_regeneration` | Requests AMD denoising within the runtime's eligible surface scope. Off returns to the game's denoiser. `VINT_RAY_REGENERATION=1` requests On at launch. F10 does not expand the scope to experimental surfaces. Read the status line for actual bindings. |
| [Free-roam rain fix](../../apps/vint/src/rain.rs) | `rain_fix` | Restores missing free-roam precipitation on the weather thread. Default follows `VINT_RAIN_FIX=1`. Independent of the [weather schedule](launcher.md). |
| Depth of field | `dof` | Off zeroes the foreground and background focus radii and the final blur blend. Fog, motion blur and the chosen render resolution can still soften detail. On restores the original programs. Defaults to On unless `VINT_DOF=off` or another negative switch value was supplied. |
| Vignette | `vignette` | On restores the game's darkened edges. Off suppresses both vignette requests and edge gradients. Defaults to Off unless enabled by `VINT_VIGNETTE=on` or an equivalent positive value. |
| Motion blur | `motion_blur` | A game setting. Default returns control to the title. Switching requires the game's renderer reset. The game process stays open. |
| Motion blur limit and scale | `motion_blur_limit`, `motion_blur_scale` | Live game settings for maximum blur length and strength. Changing the switch preserves both. If the title settings hook is unavailable, the menu indicates that the next launch is required. |
| Scene TAA (half resolution) | `temporal_aa` | Off bypasses the game's half-resolution scene colour history before upscaling. FSR still smooths edges in both Quality and Native AA. Camera jitter and mirror AA remain independent. Defaults to On. `VINT_TEMPORAL_AA=off` requests Off at launch. |
| Heat haze | `heat_haze` | Off neutralizes the above-water heat shimmer. The underwater shader, fog and regular motion processing still run. Defaults to On. `VINT_HEAT_HAZE=off` requests Off at launch. |

Frame pacing uses `setting.frame_pacing.label` and `setting.frame_pacing.about` in each [message catalogue](../../locales/en.json). The [two choice names](../../crates/vint-hle/src/settings.rs#L488) remain `Immediate` and `Smooth` in every language.

## Rendering path

The [menu](../../crates/vint-hle/src/settings/menu.rs#L1607) passes live layer preferences through [the HLE settings dispatch](../../crates/vint-hle/src/settings.rs#L426). [Presentation](../../crates/vint-gpu/src/queue.rs#L1055) publishes the latest [picture request](../../crates/vint-gpu/src/picture.rs) and [Ray Regeneration request](../../crates/vint-gpu/src/ray_regeneration.rs) at a frame boundary. The menu thread creates no GPU resources. The layer reports when a picture program is selected. Only the Ray Regeneration status tracks recent consumer bindings. Neither establishes that the scene contains visible blur, distortion or reflections.

The [pipeline worker](../../crates/vint-gpu/src/pipeline/make.rs) creates the optional [shader and host pipeline variants](../../crates/vint-gpu/src/pipeline/variants.rs) only when retaining a matching title pipeline. The title recipe and preload identity remain unchanged. The translation cache uses container content, and the host cache uses the resulting shader code. A disk-only warmup can therefore leave first-use work for a new variant. Both host objects stay alive across switches. An unsupported variant leaves a working primary, logs the failure and reports the unavailable override.

- [Depth of field](../../crates/vint-gpu/src/nodof.rs) zeroes circle-of-confusion clamps and the [three final blend weights](effects.md#depth-of-field) in private copies. A classification or indirect-argument pass that has no clamp needs no alternate. The renderer keeps the dispatches, focus calculation and temporal outputs.
- [Vignette](../../crates/vint-hle/src/screenfx.rs) uses a checked title hook and the same frame preference as the [composite shader](../../crates/vint-gpu/src/shader_replace.rs). The hook restores the title's values on return. The `vignette` subfolder beside the stock composite must ship with the replacements. A missing title hook leaves the inherited choice. A missing or rejected alternate shader leaves the base composite.
- [Motion blur](../../crates/vint-game/src/settings.rs#L470) uses the [settings manager](../../crates/vint-hle/src/settings.rs#L1107) at its existing update boundary. The old numeric `taa` key remains readable for compatibility. Keep `taa=default` with FSR. Forcing mode 0 can produce black or blurred frames, so the raw mode is hidden in F10. The [post-load renderer reset](../../crates/vint-hle/src/settings/menu.rs#L260) briefly changes it in memory and restores the requested value about two seconds later. A simultaneous menu save cannot persist the temporary mode.
- [Scene TAA](../../crates/vint-gpu/src/temporal_aa.rs#L28) selects the title's existing current-sample branch while retaining both outputs. Four programs also compute a focus radius. Each supports the original, each override independently and a joint variant. The original digest must match before the history edit. The focus edit then operates on this private copy.
- [Heat haze](../../crates/vint-gpu/src/heat_haze.rs#L15) changes the four mask values before their existing export. The [program checks](../../crates/vint-gpu/src/picture_program.rs) reject an unexpected digest, stage or instruction pattern. The shared scattering pass remains in place.

## Why Off can look unchanged

**DoF depends on the focus radius.** The final blur blend in the sampled house view has a 0.5 threshold. All sampled radii stayed below that threshold at Quality. Native AA used larger radii in the same view, and switching DoF off removed a measurable blur there. Other sources of softness include atmospheric scattering, motion blur and the render resolution. None was isolated as the cause of any particular player's distant blur.

**Scene TAA controls one intermediate.** The half-resolution resolve still filters nearby current pixels with history disabled. [FSR](../../crates/vint-gpu/src/fsr.rs) then performs its own temporal reconstruction. A smooth edge with Scene TAA off is expected. Keep the hidden title mode `taa=default`.

### Live check on 15 December 2026

Two isolated launches used the house save at frozen noon, no movement input, copied caches, RX 9070 XT, FSR 4.1.2 and sharpening 0.2. Frame generation, Ray Regeneration, motion blur and mods were off. Quality used 1712×960 and Native AA used 2560×1440. Both FSR contexts targeted 2560×1440. The [legacy UI layout](../../crates/vint-hle/src/settings.rs) used a 3840×2160 swap chain. A final PNG's dimensions alone cannot establish the render resolution.

Use the menu chord below. Start with both controls enabled. Turn DoF off and on, then turn Scene TAA off and on. Each comparison uses the restored state of the other control. The [pass recorder](../../crates/vint-gpu/src/passrec.rs) retained eight or nine consecutive frames per state, cropping the central half on each axis. Compare the same frame's input and output, since the idle camera can drift between captures.

| Measured contribution | Initial On | Off | Restored On |
| --- | ---: | ---: | ---: |
| Quality, maximum absolute focus radius | 0.475 | 0 | 0.486 |
| Quality, pixels with changed RGB across DoF | 0 / 3,697,920 | 0 / 3,287,040 | 0 / 3,697,920 |
| Native AA, maximum absolute focus radius | 0.709 | 0 | 0.712 |
| Native AA, pixels with changed RGB across DoF | 4,273,667 / 8,294,400 | 0 / 8,294,400 | 3,580,092 / 7,372,800 |
| Quality, scene history indicator | 45,693 / 912,492 | 0 / 912,492 | 32,530 / 912,492 |
| Native AA, scene history indicator | 78,935 / 1,827,232 | 0 / 2,055,636 | 75,861 / 2,055,636 |

For DoF, match the colour-downsample alpha to the main blur input and both blur outputs to the indirect blend inputs. Compare the same full-resolution colour texture immediately after scattering and after the blend. At Native AA, the sum of absolute horizontal and vertical differences in linear luminance fell by 14.2%, 0% and 17.1% respectively. Even with previous blur data in memory, Off left the destination unchanged. This view needed no additional change to the blend shader.

For the history indicator, average each 2×2 current-colour block. Count interior resolve pixels with any channel beyond the local 3×3 block range by more than one RGB9E5 packing step, allowing a small floating-point tolerance. This detects history contributions outside the current neighbourhood. It cannot count all uses of history. A tighter 0.55-step test found one Native AA Off outlier at 0.605 steps. Both resolve outputs matched the first diffusion input, and consecutive frames reused that output as history. A separate Quality check with both effects off also returned zero radii and zero outliers.

To repeat, use [the scene recorder settings](effects.md#repeating-the-scene-history-and-heat-checks) with `VINT_RECORD_COPIES=180` and `VINT_RECORD=c89f7bd38af4f529,4edee813f2d43b22,731a39171b568298,f987c56098b9faff,291822a279c07067,44fdeb707f882b7d,03c01507703d7449,456f02b52910aabc`. Enable `VINT_PICTURE_CAPTURES=1` on the [house route](walking.md). Request `record-001`, `record-002` and subsequent snapshots at least 120 presented frames apart. Confirm the applied and selected log entries and read back the copied settings file.

The diagnostic `vint.exe` build used `diagnostics,bench`, SHA-256 `30115151155bcee34ff123745a9141d30ef7045a656192f42d97227ea55b60b5`. Both cache probes reported warm. Neither launch reported dropped draws from missing pipelines, dropped indirect commands or device removal. Both logged descriptor lifetime and GPU-owned buffer read diagnostics. The results cover the captured view and supported programs only.

## Reproduction and limits

Use an independent, writable copy of the [house save](walking.md) and the same camera, render resolution, lighting and exposure. For [scripted input](../../crates/vint-hle/src/modules/gameinput/script.rs#L25), append both lines below to `VINT_INPUT_LIVE` in a single write. This exercises the [same controller chord](../../crates/vint-hle/src/modules/gameinput.rs#L561) without moving keyboard focus.

```text
press VIEW 150
press MENU 150
```

Append one line such as `press DOWN 100` per action, allowing at least 230 ms between writes. On a fresh 16:9 launch the sixth visible row is Ray Regeneration. Ultrawide adds a row when loaded. Reopening remembers the cursor. From Default use A, Right, A to select Off, repeat for On and again for Default. Dismiss the overlay before each capture. Check both the menu log and the reported effective state. The [original investigation](effects.md) and [design notes](picture-design.md) describe the earlier evidence and test cases.

On the RX 9070 XT at 1440p with FSR 4 Quality, an isolated live test switched Ray Regeneration off and back on, then observed fresh history and bindings for the three reflection consumers in the experimental build. Binding alone does not establish picture quality on water. Depth of field selected the disabled and restored pipeline variants in the frames that accepted each change. That scene showed little focus blur. It establishes selection only. The vignette test's bright upper region changed from mean 201.42 to 143.69 and back to 201.56. These are picture checks, outside the FPS campaign.

The private catalog test needs a copied `created-shaders.bin` in `VINT_PICTURE_TEST_SHADERS` and the built replacements folder in `VINT_SHADER_REPLACE`. It runs separately because it configures the translator and reads the local graphics device. It never launches the title. The 27 December catalog check covered 32 unique programs. The test verified 12 DoF variants from 26 candidates, eight scene history edits, four joint variants, one heat mask and matching bindings for the two vignette composites. All four translation outputs were distinct for each shared program. Actual captures exercised one dual-output, DoF-aware scene resolve and the regular heat mask. Keep title data and outputs outside the repository.

```powershell
cargo test --locked --offline -p vint-hle --lib --features bench -- settings screenfx
cargo test --locked --offline -p vint-hle --lib --features bench -- picture_menu_languages_fit_the_overlay --ignored --test-threads=1
cargo test --locked --offline -p vint-gpu --lib --features bench -- picture:: nodof:: pipeline::variants:: temporal_aa:: heat_haze:: picture_program::
cargo test --locked --offline -p vint-gpu --lib --features bench -- verify_picture_variants_on_private_catalog --ignored --test-threads=1 --nocapture
cargo test --locked --offline -p vint-core --lib i18n
```
