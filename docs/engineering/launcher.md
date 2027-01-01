---
id: "launcher"
title: "VINT desktop launcher"
kind: "source"
revision: "2f2a2bd26fb5bff83feb8647202b407d800789608bd99b9f5458a729e0a4149d"
tags: ["launcher","Windows","WPF","Kumbh Sans","profiles","F10","graphics","VISE","No Filter","ASI","Luau","window frame","controller","motion","migration"]
symbols: ["Vint.Launcher.Shell","LaunchPlan","FullRenderer","FullRendererSettings","ViseNative","RateEditor","Retired","MigrationNotice","OldCache","UpdateSetupHeader","ClearForRebuild","MotionEffects","PadPrompts","WheelGoal"]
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

An installation without `bin/native/` offers to download the renderer as part of the package. [System](../../launcher/OldCache.cs) can remove the old renderer's shader cache after confirmation. The [tests](../../launcher/tests/Checks.cs) load files from several earlier builds.

## Displayed FPS and pacing

Overview, Display and Search share a slider and editable FPS cap. Whole numbers from 20 through 1000 match the renderer's range. Zero is Uncapped. New installs start at 60. Auto also resolves to 60. The cap counts generated frames, so 60 at 2× generation asks for 30 rendered frames. F10 Auto follows the display instead.

**Frame pacing** is on Overview and Display. Immediate, Smooth, Smooth+ and EngineHook use the same saved selection, with Smooth as the default. A change needs a restart. See [frame pacing](full-renderer.md#frame-pacing).

## Pages

The [sidebar](../../launcher/Shell.xaml) starts with Overview and Profiles. Display, Picture, World detail, Controls and Mods appear under Game settings. System, Renderer and Tools follow under VINT. The [section order](../../launcher/Options.cs) also determines controller navigation. System → Shaders contains warmup and setup. System → Diagnostics contains the logs, frame logs and city benchmark.

The [layout](../../launcher/Shell.xaml.cs) gives the sidebar 426 device-independent pixels, or 150 when the window is narrower than 930. Destinations use 38-pixel rows. Below 780 pixels in height the captions disappear. Below 620 pixels the rows shrink to 29 pixels. The opaque `#26263D` sidebar has the left-aligned [wordmark](../../assets/vint-wordmark.png), 205 DIP wide, 165 in short windows and 102 in the narrow sidebar. The project README shows the same file. The [packaged copy](../../release/vint-wordmark.svg) wraps it at 600 pixels under its old name, because installed launchers [reject updates](../../launcher/PackageFiles.cs) that contain a file name they do not know.

[Overview](../../launcher/Pages.cs) shows the selected game, its folder and the launch action. Quick settings follow in a single column, with console profile, resolution, frame generation, upscaler, FSR preset, FPS cap and Frame pacing in that order. The launch summary and detected hardware follow the settings. Rows use a common minimum height and grow when descriptions wrap. The [background image](../../launcher/Shell.xaml) is blurred under a dark tint. The page keeps sharp controls and 16 DIP setting labels, with 14.5 DIP descriptions and 21 DIP line spacing.

[Page navigation](../../launcher/Shell.xaml.cs) commits pending FPS edits before replacing a view. It remembers each page’s scroll position for the session. Leaving search restores the original page, including setup.

[Motion](../../launcher/Motion.cs) and the [control templates](../../launcher/Theme.xaml) fade sidebar hover and selection, highlight settings rows and slide and fade dropdowns into view. The page and sidebar each handle wheel input before a slider or closed dropdown can change value. Wheel steps accumulate toward a bounded target. Reversing direction cancels the remaining travel. These transitions take 145 ms. Disabling Windows client-area animations makes them immediate. Dropdowns also respect the Windows combo box animation preference.

**Console profile** is on Overview and World detail. New installs and Reset use PS5 Pro. The old Auto value (`Console=Profile`) loads as Series X, the console it always resolved to, so an existing picture stays the same. Recommended settings picks Series X on low-memory cards.

**System → Content** has separate **Ultimate Edition** and **Vintage Vice City Pack** switches. Both start on. An older [INI or profile](../../launcher/Preferences.cs) with only `Ultimate` applies that choice to both packs. New profiles save each choice independently. Keep the same selection when loading saves that use those items. The renderer reads the [selection](../../crates/vint-game/src/addons.rs) on the next launch. The [advanced switch](../../launcher/LaunchPlan.cs) `VINT_OWNED_ADDONS` overrides both controls. Set it to `0` for neither, `1` for both, `ultimate` for Ultimate Edition alone or `vintage` for the Vintage Vice City Pack alone. Remove the override to use the switches again.

## Renderer page

The [setup page](../../launcher/FullRendererPage.cs) prepares files and shows the graphics controls that F10 also has. Check inspects compatibility and space. Prepare and Resume each require confirmation. Stop preserves completed work. Check again to resume. Keep the original game installed. **Recover earlier saves** can import progress from early builds that kept separate saves. [Profiles and portable settings](../../launcher/Preferences.cs) cannot move the cache. See [Renderer](full-renderer.md) for preparation, storage and save recovery.

The [setup header](../../launcher/FullRendererPage.cs) keeps both action slots fixed above the scroll area. The upper progress bar has one equal segment for each reported stage. Within the active segment, the [current group fraction](../../launcher/FullRenderer.cs) contributes one group’s share. The lower bar shows items in that group. These fractions measure work units. Stage durations vary. A runner without stage counts supplies just the lower bar. During preparation, use the sidebar, controller shoulders or search to browse. Edits, updates and another launch are locked. Stop remains available on every page. If preparation ends on another page, Details reopens setup and Dismiss clears the result.

[Conversion mode](../../launcher/ConversionMode.cs) starts at Direct. Allow 6 GiB for Direct. It prepares an archive index, shaders and known pipelines and reads original archives during play. **Check game files** can optionally verify streamed ranges. A Direct rebuild preserves converted data. Removing earlier conversions requires a successful Direct session and separate confirmation. Selective reads CPU data from the original archives and may use more CPU during play. Switching modes keeps the files and requires another check. Allow 190 GiB for a new Full conversion or 150 GiB for Selective. **Clear & rebuild** permanently removes the recognized converted files after confirmation. The [rebuild checks](../../launcher/FullRendererFiles.cs) verify title support, available space, folder safety and the confirmed size before removal, then inspect the cleared cache before starting preparation. Removal cannot be undone. A failed check after removal leaves the selected mode in place so the player can fix the issue and prepare again.

**Warm up pipelines** on [Overview](../../launcher/Pages.cs) or [System → Shaders](../../launcher/Tools.cs) prepares saved work without launching the title. Stop keeps what is finished. [Renderer setup](../../launcher/FullRendererPage.cs) also offers the [two-stage warmup](full-renderer.md#warming-pipelines-before-play) once the Direct index or converted stores are ready. See [the launcher checks](../../launcher/tests/PipelineChecks.cs).

**Texture readers** in [setup](../../launcher/ConversionMode.cs) is an experimental, local choice of 1, 2, 4 or 8. It applies to future Prepare and Resume operations without invalidating existing files. One preserves the earlier schedule. The control stays disabled during a job. See [the I/O measurements](full-renderer.md#texture-read-concurrency).

The [graphics controls](../../launcher/FullRendererSync.cs) read the same merged INI that Play sends. The [native catalog](../../launcher/NativeGraphics.cs) provides the fields to this page and search. F10 Auto follows the display and can show a fractional rate. Choosing Auto in the launcher still requests 60 FPS. The [fixture](../../launcher/tests/FullRendererSyncChecks.cs) checks control reachability, search and an F10 write between launches.

## Console profiles and controls

PS5 Pro uses the Series X device model. The [shared preset](../../crates/vint-game/src/ps5_pro.rs) is based on LMB v0.8.1. The renderer [maps 42 controls plus the scaling choice](full-renderer.md#console-profiles-and-overrides) and preserves explicit settings. Some title fields are untested in gameplay.

Button icons are independent of graphics. Auto follows the physical input device after a short hold. Fixed choices bypass live switching.

Direct maps [trigger strength and optional USB or Bluetooth haptics](full-renderer.md#dualsense-over-usb-and-bluetooth) to its HID and mixer paths. The [menu language](../../launcher/GameLink.cs) maps seven shared languages to the renderer’s interface setting. F10-only languages survive until explicitly changed. The Turkish [catalog](../../native/crates/enginehook-text/lang/tr.ftl) awaits speaker review. Language selection leaves the game's own text unchanged.

## On-screen panels

On 27 December 2026, the desktop launcher stopped responding at “Reading settings” while `SDL_Init` was blocked. Hardware detection and settings parsing had already returned. The [input helper](../../launcher/PadReader.cs) now starts after Overview loads. A separate process owns native input. If it exits or sends no samples for 2.5 seconds, the launcher retries with XInput only. A second failure leaves keyboard and mouse navigation available. A controller that requires SDL may be unavailable in the launcher during fallback. Game input is independent.

The [launcher tests](../../launcher/tests/Program.cs) exercise a stalled helper when the packaged library is absent. Repeat with the release SDL3 DLL beside the test executable under `bin`. Check that the window reaches “Settings loaded”, responds beyond the timeout and releases its helper on close.

**Controls → In-game panels** sets the initial performance overlay. Off starts hidden, On starts compact and Expanded starts with the full panel. F9 cycles from hidden to compact to expanded and back to hidden. Background opacity defaults to 80%. Background blur starts off and is visible behind translucent panels. Both apply to [in-game overlays](osd-typography.md) independently of the initial panel.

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

The [startup worker](../../launcher/Shell.xaml.cs) reads the local package, [hardware](../../launcher/Platform.cs#L112), MicrosoftGame.Config and existing profiles. The UI uses [Kumbh Sans controls](../../launcher/Theme.xaml), [custom caption buttons](../../launcher/Shell.xaml) and [vector icons](../../launcher/Art.cs). Ctrl K searches settings. Ctrl Enter selects the game folder or starts Play. [Navigation](../../launcher/Shell.xaml.cs) reuses visited pages until their values or layout change. The desktop UI is English. The three buttons route to Windows system commands. The [maximised frame](../../launcher/WindowFrame.cs) compensates for the actual monitor work area and DPI while preserving native dragging and resizing. The compositor controls the resize border and shadow. The launcher asks Windows 11 for square corners. The hidden-window test asserts the native frame contract. Offscreen UI images show only the client area.

[Writes](../../launcher/Shell.xaml.cs) are debounced, serialized and checked for external edits. Portable INI exports exclude private paths, credentials and advanced switches. Fresh installations leave VISE off.

The [settings catalogue](../../launcher/Options.cs) supplies the controls and wire values. [Settings mapping](../../launcher/FullRendererSettings.cs) turns them into the renderer's INI, and [LaunchPlan](../../launcher/LaunchPlan.cs) supplies the variables it reads at Play. Quick settings, Display and Search use the same `Choice` control factory, labels, Auto state and `Settings` entry. The launch summary describes overrides without writing them back. The [UI tests](../../launcher/tests/Program.cs) cycle every choice, warm and invalidate cached pages, apply search edits and read the saved INI.

Play runs without elevation, with a cleaned environment for the child. [Output checks](../../launcher/Platform.cs) reject source-tree destinations. [Play backups](../../launcher/Runtime.cs) retain three timestamped ZIP files under the title’s auto-backups folder. The launcher downloads [verified updates](releases.md) from GitHub and never uploads gameplay data or reports.

The [city benchmark](../../launcher/NativeBenchmark.cs) supervises both laps, uses `native-data/benchmark/run` without a player save and opens the current result from `native-data/benchmark/results`. The [benchmark child](../../launcher/tests/NativeBenchmarkChecks.cs) receives exposure, palette and FSR generation override. Controllers, audio haptics, save locations and mod switches stay out of its launch environment. F6 toggles a CSV log by default. The launcher reads `frame_log_key` and lists the last 20 recordings under Logs.

## VISE, ASI and No Filter

The [renderer](full-renderer.md#vise-and-kerosene) reads the VISE and Kerosene switches and uses its own [isolated installation](../../launcher/ViseNative.cs). The bundled menus work without custom extensions. To run your own code, turn on **VISE loader** and **Custom VISE plugins and scripts**, then enable the ASI plugins and Luau scripts you trust. [Mods](../../launcher/ModsPage.cs) counts selected files separately from the bundled menus. Turning off the loader prevents staging and preserves the custom-file preference. Loose DLL and ASI files in `bin\mods` are not loaded. The page says so when any are present.

The [packager](../../tools/package_vint.py) pins the original [VISE v1.2.2 runner archive](https://github.com/letilav0/VISE/releases/tag/v1.2.2), [No Filter](https://github.com/keiranross/nofilter) and its GPL text.

The [Mods page](../../launcher/ModsPage.cs) switches the loader, the VISE menu, Kerosene and each user plugin or script. [Mods](../../launcher/Mods.cs) moves a disabled file to `.disabled` beside it, the folder VISE skips and its own menu uses. The older `.luau.off` name still reads as off. Nothing is deleted, and a replaced file moves to `backups/mods`. Plugin changes are refused while the game runs. The renderer uses the [verified script selection](full-renderer.md#vise-and-kerosene) until exit. Adding an ASI plugin checks for a 64-bit DLL and asks for trust first.

Kerosene is MIT licensed and starts off. Its [first switch-on](../../launcher/ModsPage.cs) installs the 0.15.0-alpha copy that VISE packs as `optional/kerosene.zip`. Add ZIP installs another version. Both copy only `Kerosene.asi` and its data folder, never the loader, SDL or programs beside them. A first install turns its update check and extra shortcuts off because they overlap F6, F9 and F10. Both upstream menus default to RB / R1 + D-pad Left. [VINT's Kerosene defaults](../../launcher/Mods.cs) set `menu_pad=LB+Down`. Reinstallation preserves existing settings, including manual controller bindings. Kerosene takes VINT for a VIctory runner, so its automatic menu key is F7. In an open VISE menu F7 also marks an option as on by default, so keep one menu open at a time.

[Offline checks](../../launcher/tests/ModChecks.cs) cover switching, updates, rollback and ZIP path escapes.

Run `powershell.exe -NoProfile -File tools/test-vise.ps1 -OutputDirectory <external-scratch>` after building the launcher. Pass `-Package <fresh-extraction>` to check the shipped version. Use a normal local path for the Windows PowerShell assembly loader.

## Verification

Run `pwsh -NoProfile -File tools\test-launcher.ps1` for the [offline suite](../../tools/test-launcher.ps1). Pass `-OutputDirectory` outside the repository to retain PNGs at a known location. The [UI harness](../../launcher/tests/Program.cs) renders synthetic screens at 100%, 125%, 150% and 200%, checks font resources and exercises page navigation with a hidden native handle. [Core tests](../../launcher/tests/Checks.cs) cover INI and JSON handling, F10, output guards, backups and a harmless child process. The harness never runs the game. Timings measure off-screen launcher work and exclude game performance.

[Motion checks](../../launcher/tests/MotionChecks.cs) exercise wheel accumulation, reversal, limits, dropdown and sidebar state, pad family changes, disconnect and the virtual keyboard. Glyph checks cover Xbox and PlayStation prompts from 100% to 200% display scale. Inspect `overview-controller.png` and `controller-keyboard.png` for glyph placement. The hidden window renders the final states. Verify transition timing, reduced motion and physical pad input separately in a visible window.

[Setup checks](../../launcher/tests/FullRendererUi.cs) cover profile isolation, low space, resuming, removal consent and scrolling long disclosures. Inspect `full-renderer.png`, `full-renderer-small.png` and `full-renderer-consent.png`. The compact views use a 700 × 520 client area at 150%. [Preparation checks](../../launcher/tests/PreparationChecks.cs) simulate nested jobs and validate live browsing, fixed positions, equal bar thickness, late progress after Stop and rebuild guards without starting a conversion. Compare `preparation-resume.png` with `preparation.png` and inspect `preparation-tools-small.png` and `rebuild-consent.png`. [Progress diagnostics](../../launcher/LauncherFault.cs) log a failed presentation update once per job and allow subsequent updates to render. A synthetic failure tests this path. It does not identify the cause of an earlier untraced crash. [Backend checks](../../launcher/tests/FullRendererChecks.cs) use synthetic files. These tests leave the original game and saves untouched.
