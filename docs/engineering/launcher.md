---
id: "launcher"
title: "VINT desktop launcher"
kind: "source"
revision: "934ba8cb5bc31e7a2d4b9983052a6f68a5b951d8df0df28e16ddd34d4aec4e69"
tags: ["launcher","Windows","WPF","Kumbh Sans","profiles","readiness","Direct","F10","graphics","VISE","No Filter","ASI","Luau","window frame","controller","motion","migration"]
symbols: ["Vint.Launcher.Shell","LaunchPlan","FullRenderer","FullRendererSettings","ViseNative","RateEditor","Retired","MigrationNotice","OldCache","UpdateSetupHeader","SettingLayout","CaptureSetup","QuietStatusAsync","RecallAsync","ClearForRebuild","MotionEffects","PadPrompts","WheelGoal"]
---

# VINT desktop launcher

The launcher finds the game, prepares the [renderer](full-renderer.md), writes its settings, starts it and updates the installation. It always uses the one renderer. Internal names still say `FullRenderer`, and the saved key `FullRenderer` stays On, so an earlier launcher can read the same file.

## Settings from earlier builds

[Preferences](../../launcher/Preferences.cs) read `vint.ini`, the five slots in `profiles.json` and shared INI files from any earlier build. Choices that only the removed renderer used are listed in `Retired`. They are skipped on load and not written again. Advanced switches keep only the names in [LaunchPlan](../../launcher/LaunchPlan.cs).

| Saved choice | Loads as |
|---|---|
| Standard renderer | Direct, with one notice that names the setup space and where saves stay |
| A file with the full renderer on and no conversion mode | Full, so its converted files stay in use |
| 936p or 720p | 1080p |
| Fullscreen or the No Signal window mode | Borderless |
| Ultra Performance | Performance |
| XeSS 2×, 3× or 4× frame generation | Off, with a line in the notice |
| XeSS or DLSS upscaling | FSR |

An installation without `bin/native/vint-native.exe` offers to download the renderer as part of the package. [Tools](../../launcher/OldCache.cs) can remove the old renderer's shader cache after confirmation. The [tests](../../launcher/tests/Checks.cs) load files from several earlier builds.

[Old cache cleanup](../../launcher/OldCache.cs) checks the pipeline marker and scans every selected tree again after confirmation. A changed total size, a link or a source marker stops removal. The [prepared file check](../../launcher/FullRendererFiles.cs) also compares the confirmed size on **Remove files** and **Clear & rebuild**. These checks do not detect a same-size content change.

## Displayed FPS and pacing

Overview, Display and Search share a slider and editable FPS cap. Whole numbers from 20 through 1000 match the renderer's range. Zero is Uncapped. Older launcher files with Auto still select **60 (recommended)**. New installs start at 60. The cap counts generated frames, so 60 at 2× generation asks for 30 rendered frames. F10 Auto follows the display instead.

**Display → Frame rate** contains the frame pacing control. Immediate, Smooth, Smooth+ and EngineHook use the same saved selection, with Smooth as the default. Changing the pacer requires a restart. See [frame pacing](full-renderer.md#frame-pacing).

## Pages

The [sidebar](../../launcher/Shell.xaml) and controller shoulders visit the same nine pages. [SettingLayout](../../launcher/SettingLayout.cs) assigns each row a page, group, order and position above or below **More**. Search and the quick settings connect to these same rows.

| Page | Controls |
| --- | --- |
| Overview | Play, setup when needed, quick settings, launch summary and detected hardware |
| Profiles | Five saved setups, ready-made setups, import, export, reset and undo |
| Display | Screen, upscaling and sharpening, frame rate and HDR |
| Graphics | Console profile, quality level, light and shadows, reflections, world, textures, water, fog, effects and hair |
| Picture | Image, camera effects and weather |
| Controls | Input, first person, DualSense, panels, language and startup |
| Mods | VISE, Kerosene, custom plugins and scripts, Direct data mods |
| System | Setup, storage, shaders, content, saves and maintenance |
| Tools | Updates, logs, frame recordings, city benchmark, old cache and advanced switches |

The [layout](../../launcher/Shell.xaml.cs) gives the sidebar 426 device-independent pixels, or 150 when the window is narrower than 930. Destinations use 38-pixel rows. Below 780 pixels in height the captions disappear. Below 620 pixels the rows shrink to 29 pixels. The opaque `#26263D` sidebar has the left-aligned [wordmark](../../assets/vint-wordmark.png), 205 DIP wide, 165 in short windows and 102 in the narrow sidebar. The project README shows the same file. The [packaged copy](../../release/vint-wordmark.svg) wraps it at 600 pixels under its old name, because installed launchers [reject updates](../../launcher/PackageFiles.cs) that contain a file name they do not know.

[Overview](../../launcher/Pages.cs) shows the selected game, its folder and the launch action. Its five shortcuts share the console profile, upscaler, FSR preset, FPS cap and frame generation selection with Graphics and Display. Rows use a common minimum height and grow when descriptions wrap. The [background image](../../launcher/Shell.xaml) is blurred under a dark tint. The page keeps sharp controls and 16 DIP setting labels, with 14.5 DIP descriptions and 21 DIP line spacing.

[Page navigation](../../launcher/Shell.xaml.cs) commits pending FPS edits before replacing a view. [View state](../../launcher/LauncherView.cs) remembers the last page, per-page scroll positions, expanded groups, selected setup and window bounds in `launcher-view.json`. Search restores the previous page. The launcher maps old FullRenderer pages to System and World or Experiments to Graphics. It ignores an off-screen window position. Dismissed notices and errors stay out of this file.

The [More button](../../launcher/SettingRows.cs) announces the group, expansion state and count of changed hidden settings. Use Enter, Space or the controller select button. Following a search result opens the group and focuses its control or disabled row. Disabled controls retain the selected value and explain what to change first. For example, choose Varied weather for weather variance and reduce background opacity below 100% to see blur.

[Motion](../../launcher/Motion.cs) and the [control templates](../../launcher/Theme.xaml) fade sidebar hover and selection, highlight settings rows and slide and fade dropdowns into view. The page and sidebar each handle wheel input before a slider or closed dropdown can change value. Wheel steps accumulate toward a bounded target. Reversing direction cancels the remaining travel. These transitions take 145 ms. Disabling Windows client-area animations makes them immediate. Dropdowns also respect the Windows combo box animation preference.

**Console profile** is on Overview and Graphics. New installs and Reset use PS5 Pro. The old Auto value (`Console=Profile`) loads as Series X, the console it always resolved to. **Quality level** sets the same 24 detail rows as F10. **Use profile for all** clears individual title overrides. See [profiles and overrides](full-renderer.md#console-profiles-and-overrides).

**System → Content** has separate **Ultimate Edition** and **Vintage Vice City Pack** switches. Both start on. An older [INI or profile](../../launcher/Preferences.cs) with only `Ultimate` applies that choice to both packs. New profiles save each choice independently. Keep the same selection when loading saves that use those items. The renderer reads the [selection](../../crates/vint-game/src/addons.rs) on the next launch. The [advanced switch](../../launcher/LaunchPlan.cs) `VINT_OWNED_ADDONS` overrides both controls. Set it to `0` for neither, `1` for both, `ultimate` for Ultimate Edition alone or `vintage` for the Vintage Vice City Pack alone. Remove the override to use the switches again.

## Setup and Play

The [output check](../../launcher/Platform.cs) looks for `.vint-root` in the chosen path and its resolved ancestors. For long Windows paths it uses the extended form for both the marker lookup and the directory handle. Otherwise a marker can appear to be missing beyond `MAX_PATH`.

The main [Overview action](../../launcher/Actions.cs) follows the current setup. Choose the game folder, download the renderer if missing, then **Prepare** or **Resume** when prompted. Preparation requires confirmation. **Stop** keeps completed work. Open **System → Setup** for details, including the manual **Check** and any compatibility problems. Keep the original game installed. **System → Saves → Recover earlier saves** imports progress from early builds that kept separate saves. [Profiles and portable settings](../../launcher/Preferences.cs) cannot move the cache.

The [readiness record](../../launcher/RendererReadiness.cs) in the launcher data folder lets Overview offer **Play** while a matching setup is being checked. `renderer-readiness.json` carries a format number, Ready or Resume result, used space, game and cache folders, executable and manifest identities, storage mode, renderer version and file identity, GPU and driver, and four shader effects. Changing an unrelated graphics option leaves readiness intact. Missing, malformed or newer records require a check. Saving replaces the record atomically. Only a confirmed Ready result can support immediate Play on reopening.

The launcher checks on startup, after an update installs and when the game closes. Changing the game folder, cache folder, storage mode or a shader effect also triggers a check.

The [background check](../../launcher/RendererProbe.cs) reads the same merged settings as Play. It passes pending storage and effect changes directly to [native status](../../native/apps/enginehook/src/supervision/status.rs) and creates no settings, snapshots, logs or directories. A busy renderer or temporary read failure leaves a previous result intact for a retry. A definite negative replaces or removes it. A stopped or partial setup can offer Resume. The [coordinator](../../launcher/RendererConfirmation.cs) discards superseded results. Play, Prepare and the local installation stage of an update cancel the check and wait for it to release the native lock.

The foreground and background checks share the [status parser](../../launcher/FullRenderer.cs). Only a JSON boolean in `ready` counts as a decision. A missing or malformed value leaves the previous readiness record intact.

Without a matching record, **Play** stays disabled while checking. Ctrl+Enter or the controller Play button queues one request. Another page, a settings edit or any result other than Ready cancels it. A queued request can never start preparation. Even with a matching record, [Play](../../launcher/FullRenderer.cs) inspects the current files before running the game. A stale record leads back to setup.

The [setup header](../../launcher/FullRendererPage.cs) keeps setup actions and progress above the scroll area. When ready, Overview shows Play and System retains the manual Check. The upper progress bar has one equal segment for each reported stage. Within the active segment, the [current group fraction](../../launcher/FullRenderer.cs) contributes one group’s share. The lower bar shows items in that group. These fractions measure work units. Stage durations vary. A runner without stage counts supplies just the lower bar. During preparation, use the sidebar, controller shoulders or search to browse. Edits, updates and another launch are locked. Stop remains available on every page. On other pages, Details opens System and Dismiss clears the result when available.

[Conversion mode](../../launcher/ConversionMode.cs) starts at Direct. Allow 6 GiB for Direct. It prepares an archive index, shaders and known pipelines and reads original archives during play. **System → More → Check game files** can verify streamed ranges. A Direct rebuild preserves converted data. Removing earlier conversions requires a successful Direct session and separate confirmation. Selective reads CPU data from the original archives and may use more CPU during play. Switching modes keeps the files and requires another check. Allow 190 GiB for a new Full conversion or 150 GiB for Selective. In Full or Selective mode, **Clear & rebuild** permanently removes the recognized converted files after confirmation. The [rebuild checks](../../launcher/FullRendererFiles.cs) verify title support, available space, folder safety and the confirmed size before removal, then inspect the cleared cache before starting preparation. Removal cannot be undone. A failed check after removal leaves the selected mode in place so the player can fix the issue and prepare again.

**System → Shaders → Shader warmup** [compiles previously seen effects](../../launcher/PipelineWarmup.cs) without starting the game. Stop keeps what is finished. See [the two-stage warmup](full-renderer.md#warming-pipelines-before-play) and [launcher checks](../../launcher/tests/PipelineChecks.cs).

**Texture readers** appears under System → More for [Full and Selective](../../launcher/ConversionMode.cs). This experimental local choice accepts 1, 2, 4 or 8. It applies to future Prepare and Resume operations without invalidating existing files. One preserves the earlier schedule. The control stays disabled during a job. See [the I/O measurements](full-renderer.md#texture-read-concurrency).

### Desktop startup splash

During Play, [initialisation](../../native/apps/enginehook/src/prepare.rs) opens a [borderless window](../../native/apps/enginehook/src/launcher/progress_window.rs) before opening the graphics device. It takes no focus and closes at device handover. The [splash](../../native/apps/enginehook/src/launcher/splash.rs) uses the in-game panel’s display face and theme on a CPU canvas. **Loading graphics driver** has no measurable total. A moving segment shows activity, or stays centred when Windows animations are off. For counted work the bar shows completed items in the current group. A new stage clears the old count.

[Progress routing](../../native/apps/enginehook/src/progress.rs) keeps checks, benchmarks and linked preparation workers from opening a second window. The launcher keeps Stop. The splash observes existing work and leaves the [in-game pipeline wait](../../native/crates/enginehook-contract/src/menu_hold.rs), counts and skip input unchanged.

## Saved setups and F10

[Setup capture](../../launcher/SetupSettings.cs) uses the settings Play would send, including native-only rows and F10 choices such as 2880p or a fractional FPS cap. Saving a slot or exporting does not consume pending changes. Older files apply the keys they know and leave missing Direct settings alone. The confirmation explains partial coverage. Unknown imported keys are ignored. [Undo](../../launcher/Tools.cs) restores the previous selection after a batch change while the launcher revision, F10 file and snapshot still match.

The [merge](../../launcher/FullRendererSync.cs) keeps an F10 edit until the launcher explicitly changes the same field. An unlisted value stays visible and survives unrelated changes. [Timing information](../../launcher/SettingRows.cs) comes from the [native catalog](../../launcher/NativeGraphics.g.cs) and a fallback for launcher-only choices. Help always describes timing. While the game runs, **After a short pause** and **Next launch** distinguish delayed changes. The launcher sends its own settings on launch.

[Recommended settings](../../launcher/Preferences.cs) chooses Series S at 1080p with FSR Quality on [smaller systems](../../launcher/Platform.cs). Other systems start with PS5 Pro at monitor resolution. The suggested cap is 40 FPS below 12 logical processors and 60 otherwise. Direct keeps the selected tier. **4K Native AA** selects PS5 Pro with Smooth pacing and expanded F9. **1440p Quality** retains the console profile. Both set a 60 FPS cap and turn off frame generation and Ray Regeneration.

## Console profiles and controls

PS5 Pro uses the Series X device model. The [shared preset](../../crates/vint-game/src/ps5_pro.rs) is based on LMB v0.8.1. The renderer [maps 42 controls plus the scaling choice](full-renderer.md#console-profiles-and-overrides) and preserves explicit settings. Some title fields are untested in gameplay.

Button icons are independent of graphics. Auto follows the physical input device after a short hold. Fixed choices bypass live switching.

Direct maps [trigger strength and optional USB or Bluetooth haptics](full-renderer.md#dualsense-over-usb-and-bluetooth) to its HID and mixer paths. The launcher shows a saved haptics Auto as Off and preserves Auto until an edit. First-person field of view becomes available with first person enabled.

[Controls → Language](../../launcher/NativeControls.cs) separates **VINT menus** from **Game** and **Subtitles**. The launcher routes `Language` to `interface_language` and `game_language` to `language` to avoid a collision in its case-insensitive tables. Game Auto follows Windows. F10-only menu languages survive until explicitly changed. The Turkish [catalog](../../native/crates/enginehook-text/lang/tr.ftl) awaits speaker review.

## On-screen panels

On 27 December 2026, the desktop launcher stopped responding at “Reading settings” while `SDL_Init` was blocked. Hardware detection and settings parsing had already returned. The [input helper](../../launcher/PadReader.cs) now starts after the initial page loads. A separate process owns native input. If it exits or sends no samples for 2.5 seconds, the launcher retries with XInput only. A second failure leaves keyboard and mouse navigation available. A controller that requires SDL may be unavailable in the launcher during fallback. Game input is independent.

The [launcher tests](../../launcher/tests/Program.cs) exercise a stalled helper when the packaged library is absent. Repeat with the release SDL3 DLL beside the test executable under `bin`. Check that the window reaches “Settings loaded”, responds beyond the timeout and releases its helper on close.

**Controls → Panels in the game** sets the initial performance overlay. Off starts hidden, On starts compact and Expanded starts with the full panel. F9 cycles from hidden to compact to expanded and back to hidden. Background opacity defaults to 80%. Background blur starts off and is visible behind translucent panels. Both apply to [in-game overlays](osd-typography.md) independently of the initial panel. More exposes the counter corner and size, F10 text size and the frame log key. The shortcut guide shows the chosen key or explains that recording is off.

The [controller reader](../../launcher/Controller.cs) polls packaged SDL3 with XInput fallback while the window is active. The [navigation layer](../../launcher/PadNavigation.cs) waits for neutral before accepting the first press and repeats only directions. [Controller glyphs](../../launcher/Motion.cs) use padded slots inside buttons, toggles, fields and dropdowns. The ring and symbol share one vector drawing. The 1.75 DIP outline surrounds a symbol centered on its visible bounds, with a slight upward adjustment for the triangle. Dark outlines preserve contrast on light buttons. The controls retain their original slot sizes. The glyphs use the connected controller’s labels, ignore pointer input and disappear on disconnect. Find a setting opens a QWERTY keyboard. Left and right wrap within a row. Up and down move to the nearest key in the next row. Cancel discards edits and Done applies them.

| Action | Xbox | PlayStation |
| --- | --- | --- |
| Previous or next page | LB / RB | L1 / R1 |
| Search or insert a space while typing | Y | Triangle |
| Shift or switch to symbols while typing | LB / RB | L1 / R1 |
| Activate the focused control or type a key | A | Cross |
| Erase a character | X | Square |
| Cancel or go back | B | Circle |
| Request Play or finish editing | Menu | Options |

Use left and right to change a slider or dropdown. In long confirmation dialogs, up and down scroll the details while left and right select an action. Keyboard users can scroll with Page Up and Page Down. The [shortcut guide](../../launcher/Actions.cs) before ordinary Play defaults to On and can be restored from Controls. Cancelling leaves the preference unchanged. Shader precompilation skips the guide. See the [launcher design guidance](osd-design-system.md#launcher).

## Build and run

From the repository root, run `pwsh -NoProfile -File tools\build-launcher.ps1` with Visual Studio 2022 or later, MSBuild, the .NET desktop workload and .NET Framework 4.8 targeting pack installed. The [build script](../../tools/build-launcher.ps1) produces `target\release\vint-launcher.exe`. The [x64 WPF project](../../launcher/VintLauncher.csproj) embeds Kumbh Sans, Bebas Neue and VINT Figures with their OFL licences. Body text resolves digits from VINT Figures and letters from Kumbh Sans. The Windows runtime needs .NET Framework 4.8. No additional font installation, web runtime or NuGet restore is required.

Use the [packager](../../tools/package_vint.py) to place the launcher at the archive root beside [Vint Launcher.cmd](../../release/Vint Launcher.cmd). Extract the archive outside the source tree before playing. The command file starts only the desktop launcher. A missing executable prompts the player to extract the complete package.

## Interface and files

The [startup worker](../../launcher/Shell.xaml.cs) reads the local package, [hardware](../../launcher/Platform.cs#L122), MicrosoftGame.Config and existing profiles. The UI uses [Kumbh Sans controls](../../launcher/Theme.xaml), [custom caption buttons](../../launcher/Shell.xaml) and [vector icons](../../launcher/Art.cs). Ctrl K searches settings. Ctrl Enter invokes the main action. [Navigation](../../launcher/Shell.xaml.cs) reuses visited pages until their values or layout change. The desktop UI is English. The three buttons route to Windows system commands. The [maximised frame](../../launcher/WindowFrame.cs) compensates for the actual monitor work area and DPI while preserving native dragging and resizing. The compositor controls the resize border and shadow. The launcher asks Windows 11 for square corners. The hidden-window test asserts the native frame contract. Offscreen UI images show only the client area.

[Writes](../../launcher/Shell.xaml.cs) are debounced, serialized and checked for external edits. Portable INI exports exclude private paths, credentials and advanced switches. Fresh installations leave VISE off.

The [settings catalogue](../../launcher/Options.cs) supplies the controls and wire values. [Settings mapping](../../launcher/FullRendererSettings.cs) turns them into the renderer's INI, and [LaunchPlan](../../launcher/LaunchPlan.cs) supplies the variables it reads at Play. Quick settings, Display and Search use the same `Choice` control factory, labels, Auto state and `Settings` entry. The launch summary describes overrides without writing them back. The [UI tests](../../launcher/tests/Program.cs) cycle every choice, warm and invalidate cached pages, apply search edits and read the saved INI.

Play runs without elevation, with a cleaned environment for the child. [Output checks](../../launcher/Platform.cs) reject source-tree destinations. [Play backups](../../launcher/Runtime.cs) retain three timestamped ZIP files under the title’s auto-backups folder. The launcher downloads [verified updates](releases.md) from GitHub and never uploads gameplay data or reports.

The [city benchmark](../../launcher/NativeBenchmark.cs) supervises both laps, uses `native-data/benchmark/run` without a player save and opens the current result from `native-data/benchmark/results`. The [benchmark child](../../launcher/tests/NativeBenchmarkChecks.cs) receives exposure, palette and FSR generation override. Controllers, audio haptics, save locations and mod switches stay out of its launch environment. F6 toggles a CSV log by default. The launcher reads `frame_log_key` and lists the last 20 recordings under **Tools → Frame logs**.

## VISE, ASI and No Filter

The [renderer](full-renderer.md#vise-and-kerosene) reads the VISE and Kerosene switches and uses its own [isolated installation](../../launcher/ViseNative.cs). The bundled menus work without custom extensions. To run your own code, turn on **VISE loader** and **Custom VISE plugins and scripts**, then enable the ASI plugins and Luau scripts you trust. [Mods](../../launcher/ModsPage.cs) counts selected files separately from the bundled menus. Turning off the loader prevents staging and preserves the custom-file preference. Loose DLL and ASI files in `bin\mods` are not loaded. The page says so when any are present.

[Custom imports](../../launcher/Mods.cs) keep the checked bytes through the trust and replacement prompts. Names must be unique within the selection, ignoring case. The same size limits apply at import and staging, 128 MiB per file and 256 MiB total. The launcher rolls back the batch together if a write fails. These checks do not establish whether a plugin is trustworthy.

The [packager](../../tools/package_vint.py) pins the original [VISE v1.2.2 runner archive](https://github.com/letilav0/VISE/releases/tag/v1.2.2), [No Filter](https://github.com/keiranross/nofilter) and its GPL text.

[Direct data mods](full-renderer.md#direct-data-mods) pause while the VISE loader is enabled. The Mods page offers to turn the loader off without discarding the file selection.

The [Mods page](../../launcher/ModsPage.cs) switches the loader, the VISE menu, Kerosene and each user plugin or script. [Mods](../../launcher/Mods.cs) moves a disabled file to `.disabled` beside it, the folder VISE skips and its own menu uses. The older `.luau.off` name still reads as off. Nothing is deleted, and a replaced file moves to `backups/mods`. Plugin changes are refused while the game runs. The renderer uses the [verified script selection](full-renderer.md#vise-and-kerosene) until exit. Adding an ASI plugin checks for a 64-bit DLL and asks for trust first.

Kerosene is MIT licensed and starts off. Its [first switch-on](../../launcher/ModsPage.cs) installs the 0.15.0-alpha copy that VISE packs as `optional/kerosene.zip`. Add ZIP installs another version. Both copy only `Kerosene.asi` and its data folder, never the loader, SDL or programs beside them. A first install turns its update check and extra shortcuts off because they overlap F6, F9 and F10. Both upstream menus default to RB / R1 + D-pad Left. [VINT's Kerosene defaults](../../launcher/Mods.cs) set `menu_pad=LB+Down`. Reinstallation preserves existing settings, including manual controller bindings. Kerosene takes VINT for a VIctory runner, so its automatic menu key is F7. In an open VISE menu F7 also marks an option as on by default, so keep one menu open at a time.

[Offline checks](../../launcher/tests/ModChecks.cs) cover switching, updates, rollback and ZIP path escapes.

Run `powershell.exe -NoProfile -File tools/test-vise.ps1 -OutputDirectory <external-scratch>` after building the launcher. Pass `-Package <fresh-extraction>` to check the shipped version. Use a normal local path for the Windows PowerShell assembly loader.

## Verification

Run `pwsh -NoProfile -File tools\test-launcher.ps1` for the [offline suite](../../tools/test-launcher.ps1). Pass `-OutputDirectory` outside the repository to retain PNGs at a known location. The [UI harness](../../launcher/tests/Program.cs) renders synthetic screens at 100%, 125%, 150% and 200%, checks font resources and exercises page navigation with a hidden native handle. [Core tests](../../launcher/tests/Checks.cs) cover INI and JSON handling, F10, output guards, backups and a harmless child process. The harness never runs the game. Timings measure off-screen launcher work and exclude game performance.

[Inventory](../../launcher/tests/Inventory.cs) checks each row’s owner and the five allowed Overview shortcuts. Inspect `settings.tsv`, `page-*.png` and the 680 × 510 `compact-*.png` captures in the output folder. [Setup tests](../../launcher/tests/SetupSettingsChecks.cs) exercise migration, native choices and round trips. [Readiness checks](../../launcher/tests/RendererReadinessChecks.cs) use synthetic files to cover reopening, invalidation and the read-only check. [UI checks](../../launcher/tests/ReadinessUi.cs) exercise queued Play requests, cancellation and saved page state.

[Motion checks](../../launcher/tests/MotionChecks.cs) exercise wheel accumulation, reversal, limits, dropdown and sidebar state, pad family changes, disconnect and the virtual keyboard. Glyph checks cover Xbox and PlayStation prompts from 100% to 200% display scale. Inspect `overview-controller.png` and `controller-keyboard.png` for glyph placement. The hidden window renders the final states. Verify transition timing, reduced motion and physical pad input separately in a visible window.

[Setup checks](../../launcher/tests/FullRendererUi.cs) cover profile isolation, low space, resuming, removal consent and the missing frame generation library prompt in a compact window. Inspect `full-renderer.png`, `full-renderer-small.png` and `full-renderer-consent.png`. The compact views use a 700 × 520 client area at 150%. [Preparation checks](../../launcher/tests/PreparationChecks.cs) simulate nested jobs and validate live browsing, fixed positions, equal bar thickness, late progress after Stop and rebuild guards without starting a conversion. Compare `preparation-resume.png` with `preparation.png` and inspect `preparation-tools-small.png` and `rebuild-consent.png`. [Progress diagnostics](../../launcher/LauncherFault.cs) log a failed presentation update once per job and allow subsequent updates to render. A synthetic failure tests this path. It does not identify the cause of an earlier untraced crash. [Backend checks](../../launcher/tests/FullRendererChecks.cs) use synthetic files. These tests leave the original game and saves untouched.
