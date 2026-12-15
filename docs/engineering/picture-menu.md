---
id: "picture-menu"
title: "Live picture controls in the F10 menu"
kind: "source"
revision: "7f9a30373fc712ffde3bdec0cd7f7dc26ae4c5e5"
tags: ["picture quality","F10","live settings","depth of field","vignette","motion blur","temporal history","scene TAA","heat haze","ray regeneration","shader variants","gamepad"]
symbols: ["ray_regeneration","dof","vignette","motion_blur","motion_blur_limit","motion_blur_scale","temporal_aa","heat_haze","taa","picture::frame_boundary","Variants::selected","shader_replace::apply_vignette","nodof::disabled_container","screenfx::ask_vignette","temporal_aa::disabled_container","heat_haze::disabled_container","queue_reset","verify_picture_variants_on_private_catalog"]
---

# Live picture controls in the F10 menu

Open **F10 → Picture** or press **View + Menu** together. Move with Up/Down, press Enter or A to edit, choose with Left/Right, then confirm with Enter or A. Escape or B cancels an edit. The same button closes the menu when browsing. The selected row's status updates as rendering catches up. A requested effect can still be waiting for a matching pass.

## Controls and defaults

The [settings table](../../crates/vint-game/src/settings.rs#L403) defines the `[picture]` section of `settings.ini`. Confirming a choice [writes that one setting](../../crates/vint-hle/src/settings/menu.rs#L853). The live overrides offer **Default**, **Off** and **On** in that order. Default restores the value at process launch. The [launcher](launcher.md) reasserts its preferences for keys it writes as `default` before launch. The environment supplies defaults without locking these rows.

| Control | Key | What changes |
| --- | --- | --- |
| [FSR Ray Regeneration](ray-regeneration.md) | `ray_regeneration` | Requests AMD denoising within the runtime's eligible surface scope. Off returns to the game's denoiser. `VINT_RAY_REGENERATION=1` requests On at launch. F10 does not expand the scope to experimental surfaces. Read the status line for actual bindings. |
| Depth of field | `dof` | Off neutralizes recognized focus radii. On restores the original programs. Defaults to On unless `VINT_DOF=off` or another negative switch value was supplied. |
| Vignette | `vignette` | On restores the game's darkened edges. Off suppresses both vignette requests and edge gradients. Defaults to Off unless enabled by `VINT_VIGNETTE=on` or an equivalent positive value. |
| Motion blur | `motion_blur` | A game setting. Default returns control to the title. Switching requires the game's renderer reset. The game process stays open. |
| Motion blur limit and scale | `motion_blur_limit`, `motion_blur_scale` | Live game settings for maximum blur length and strength. Changing the switch preserves both. If the title settings hook is unavailable, the menu indicates that the next launch is required. |
| Scene TAA | `temporal_aa` | Off bypasses the game's half-resolution scene colour history before upscaling. Camera jitter, mirror AA and FSR remain independent. Defaults to On. `VINT_TEMPORAL_AA=off` requests Off at launch. |
| Heat haze | `heat_haze` | Off neutralizes the above-water heat shimmer. The underwater shader, fog and regular motion processing still run. Defaults to On. `VINT_HEAT_HAZE=off` requests Off at launch. |

## Rendering path

The [menu](../../crates/vint-hle/src/settings/menu.rs#L1229) passes live layer preferences through [the HLE settings dispatch](../../crates/vint-hle/src/settings.rs#L415). [Presentation](../../crates/vint-gpu/src/queue.rs#L1032) publishes the latest [picture request](../../crates/vint-gpu/src/picture.rs) and [Ray Regeneration request](../../crates/vint-gpu/src/ray_regeneration.rs) at a frame boundary. The menu thread creates no GPU resources. The layer reports when a picture program is selected. Only the Ray Regeneration status tracks recent consumer bindings. Neither establishes that the scene contains visible blur, distortion or reflections.

The [pipeline worker](../../crates/vint-gpu/src/pipeline/make.rs) creates the optional [shader and host pipeline variants](../../crates/vint-gpu/src/pipeline/variants.rs) only when retaining a matching title pipeline. The title recipe and preload identity remain unchanged. The translation cache uses container content, and the host cache uses the resulting shader code. A disk-only warmup can therefore leave first-use work for a new variant. Both host objects stay alive across switches. An unsupported variant leaves a working primary, logs the failure and reports the unavailable override.

- [Depth of field](../../crates/vint-gpu/src/nodof.rs) changes recognized circle-of-confusion clamps in a private copy. A classification or indirect-argument pass that has no clamp needs no alternate. The renderer keeps the dispatches, focus calculation and temporal outputs.
- [Vignette](../../crates/vint-hle/src/screenfx.rs) uses a checked title hook and the same frame preference as the [composite shader](../../crates/vint-gpu/src/shader_replace.rs). The hook restores the title's values on return. The `vignette` subfolder beside the stock composite must ship with the replacements. A missing title hook leaves the inherited choice. A missing or rejected alternate shader leaves the base composite.
- [Motion blur](../../crates/vint-game/src/settings.rs#L433) uses the [settings manager](../../crates/vint-hle/src/settings.rs#L1027) at its existing update boundary. The old numeric `taa` key remains readable for compatibility. Keep `taa=default` with FSR. Forcing mode 0 can produce black or blurred frames, so the raw mode is hidden in F10. The [post-load renderer reset](../../crates/vint-hle/src/settings/menu.rs#L237) briefly changes it in memory and restores the requested value about two seconds later. A simultaneous menu save cannot persist the temporary mode.
- [Scene TAA](../../crates/vint-gpu/src/temporal_aa.rs#L28) selects the title's existing current-sample branch while retaining both outputs. Four programs also compute a focus radius. Each supports the original, each override independently and a joint variant. The original digest must match before the history edit. The focus edit then operates on this private copy.
- [Heat haze](../../crates/vint-gpu/src/heat_haze.rs#L15) changes the four mask values before their existing export. The [program checks](../../crates/vint-gpu/src/picture_program.rs) reject an unexpected digest, stage or instruction pattern. The shared scattering pass remains in place.

## Reproduction and limits

Use an independent, writable copy of the [house save](walking.md) and the same camera, render resolution, lighting and exposure. For [scripted input](../../crates/vint-hle/src/modules/gameinput/script.rs#L25), append both lines below to `VINT_INPUT_LIVE` in a single write. This exercises the [same controller chord](../../crates/vint-hle/src/modules/gameinput.rs#L572) without moving keyboard focus.

```text
press VIEW 150
press MENU 150
```

Append one line such as `press DOWN 100` per action, allowing at least 230 ms between writes. On a fresh 16:9 launch the sixth visible row is Ray Regeneration. Ultrawide adds a row when loaded. Reopening remembers the cursor. From Default use A, Right, A to select Off, repeat for On and again for Default. Dismiss the overlay before each capture. Check both the menu log and the reported effective state. The [original investigation](effects.md) and [design notes](picture-design.md) describe the earlier evidence and test cases.

On the RX 9070 XT at 1440p with FSR 4 Quality, an isolated live test switched Ray Regeneration off and back on, then observed fresh history and bindings for the three reflection consumers in the experimental build. Binding alone does not establish picture quality on water. Depth of field selected the disabled and restored pipeline variants in the frames that accepted each change. That scene showed little focus blur. It establishes selection only. The vignette test's bright upper region changed from mean 201.42 to 143.69 and back to 201.56. These are picture checks, outside the FPS campaign.

The private catalog test needs a copied `created-shaders.bin` in `VINT_PICTURE_TEST_SHADERS` and the built replacements folder in `VINT_SHADER_REPLACE`. It runs separately because it configures the translator and reads the local graphics device. It never launches the title. The catalog covered 29 unique programs. The test verified nine DoF variants from 23 candidates, eight scene history edits, four joint variants, one heat mask and matching bindings for the two distinct composites. All four translation outputs were distinct for each shared program. Actual captures exercised one dual-output, DoF-aware scene resolve and the regular heat mask. Keep title data and outputs outside the repository.

```powershell
cargo test --locked --offline -p vint-hle --lib --features bench -- settings screenfx
cargo test --locked --offline -p vint-hle --lib --features bench -- picture_menu_languages_fit_the_overlay --ignored --test-threads=1
cargo test --locked --offline -p vint-gpu --lib --features bench -- picture:: nodof:: pipeline::variants:: temporal_aa:: heat_haze:: picture_program::
cargo test --locked --offline -p vint-gpu --lib --features bench -- verify_picture_variants_on_private_catalog --ignored --test-threads=1 --nocapture
cargo test --locked --offline -p vint-core --lib i18n
```
