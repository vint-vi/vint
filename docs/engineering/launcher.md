---
id: "launcher"
title: "VINT desktop launcher"
kind: "source"
revision: "7f9a30373fc712ffde3bdec0cd7f7dc26ae4c5e5"
tags: ["launcher","Windows","WPF","Kumbh Sans","profiles","F10","graphics","save isolation","VISE","No Filter","ASI","Luau","window frame"]
symbols: ["Vint.Launcher.Shell","LaunchPlan","GameSettings","Runtime","ChildProcess","Get-Launch","VINT_RAY_REGENERATION","VINT_RAY_SCOPE","Vise.Configure","Set-Vise","ModMenu","IndoorQuality"]
---

# VINT desktop launcher

## Build and run

From the repository root, run `pwsh -NoProfile -File tools\build-launcher.ps1` with Visual Studio 2022 or later, MSBuild, the .NET desktop workload and .NET Framework 4.8 targeting pack installed. The [build script](../../tools/build-launcher.ps1) produces `target\release\vint-launcher.exe`. The [x64 WPF project](../../launcher/VintLauncher.csproj) embeds four Kumbh Sans weights and their OFL licence. The Windows runtime needs .NET Framework 4.8. No additional font installation, web runtime or NuGet restore is required.

Use the [packager](../../tools/package_vint.py) to place the launcher at the archive root beside [Vint Launcher.cmd](../../release/Vint Launcher.cmd), with the game runtime at `bin\vint.exe`. Extract the archive outside the source tree before playing. The command file opens the desktop app by default. An explicit argument or missing GUI executable selects the [Classic PowerShell entry point](../../release/vint.ps1).

## Settings and compatibility

The [startup worker](../../launcher/Shell.xaml.cs#L142) reads the local package, [hardware](../../launcher/Platform.cs#L89), MicrosoftGame.Config and existing profiles. The UI uses [Kumbh Sans controls](../../launcher/Theme.xaml), [custom caption buttons](../../launcher/Shell.xaml) and [vector icons](../../launcher/Art.cs). Ctrl K searches settings. Ctrl Enter selects the game folder or starts Play. [Navigation](../../launcher/Shell.xaml.cs#L252) reuses visited pages until their values or layout change. The desktop UI is English. Classic retains its existing translations, tuning, repairs and add-on management. The three buttons route to Windows system commands. The [maximised frame](../../launcher/WindowFrame.cs) compensates for the actual monitor work area and DPI while preserving native dragging and resizing. The compositor controls the resize border, corner radius and shadow. The hidden-window test asserts the native frame contract. Offscreen UI images show only the client area.

[Preferences](../../launcher/Preferences.cs#L108) read `vint.ini`. Keep legacy field names and unknown keys. [Writes](../../launcher/Shell.xaml.cs#L361) are debounced, serialized and checked for external edits. [Five local profile slots](../../launcher/Preferences.cs#L183) use `profiles.json`. Portable INI exports exclude private paths, credentials, advanced switches and reporting preferences. Fresh installations leave VISE off and use the current migration marker. Both launchers can enable the bundled copy offline. The historic Purple token selects Mocha accents on the original neutral surfaces in the desktop launcher’s OSD environment. Existing alternate OSD choices remain available.

The [settings catalogue](../../launcher/Options.cs#L72) supplies the controls and wire values. The [launch plan](../../launcher/LaunchPlan.cs#L17) derives game settings, environment and arguments. Keep it aligned with Classic `Get-Launch` and its [variable allowlist](../../launcher/LaunchPlan.cs#L204). [Overview](../../launcher/Pages.cs#L331) shows launch requests. Quick settings and full pages share one option catalogue and the same labels, including Auto. Check runtime logs for active hardware features. See [performance captures](gameplay.md) for the live session recorder.

## Performance and picture preset

[Desktop defaults](../../launcher/LaunchPlan.cs#L107) and [Classic defaults](../../release/vint.ps1#L573) select the four [indoor improvements](indoor.md), adaptive mip retention, fast descriptor lookups and eight recording workers on hosts with at least 16 threads. Environment options in Tools take precedence. The [1440p Quality preset](../../launcher/Preferences.cs#L156) applies the display and image options separately. It preserves unrelated switches and add-ons. The original 39.18 FPS median describes the warm indoor route with no VISE. No new throughput measurement was taken for this release.

## VISE, ASI and No Filter

[Desktop Play](../../launcher/Runtime.cs#L99) and [Classic Set-Vise](../../release/vint.ps1#L1074) call the same [offline setup](../../launcher/Vise.cs#L64). The [packager](../../tools/package_vint.py) pins the original [VISE v0.5.0 runner archive](https://github.com/letilav0/VISE/releases/tag/v0.5.0), [No Filter](https://github.com/keiranross/nofilter) and its GPL text. Keep the seed separate from the upstream archive. The reviewed No Filter blob is `93ecf56d3ddd23493ca9d2b3c06898d6ab156b03`. The runtime loads native extensions from `bin/plugins`, Luau scripts from `bin/scripts` and loose files from `bin/mods`. The existing [generic mod loader](../../apps/vint/src/mods.rs#L98) has its own switch and search paths. Avoid installing one plugin twice.

A previous VISE installer cache reproduced the installer error `SHA256SUMS.txt has no checksum for plugins/hello.asi`. All 133 checksummed files matched the published ZIP. Four additional files were present in managed paths. The sample plugin belongs in `plugins/.disabled/`. The active sample, `profiles/natives.example.json`, `scripts/reminder.luau` and `scripts/vise_trainer.luau` came from the older layout. Preserve extras outside the source bundle. Never invent a checksum. A clean source and the repaired source both passed the original installer against an isolated runner directory. An explicit manual target is the folder containing `vint.exe`. The 0.5.0 installer does not auto-detect this executable name.

When enabled, verify both input digests before writing. Install compatible ASI plugins, ViceHook, profiles, libraries, notices, config and No Filter before activating the proxy. The sample plugin, duplicate keyboard plugin and example scripts stay out. Preserve user files and refuse mismatched runtime binaries. Off removes only the recognized loader and core. [Tools](../../launcher/Tools.cs#L156) links the live folders. F4 or Insert opens the stock VISE menu. F5 belonged to the older optional patched menu. To opt out of the bundled filter, rename the live script to `nofilter.luau.off`. VISE can independently neutralize the vignette even if the F10 control requests the title effect.

Run `powershell.exe -NoProfile -File tools/test-vise.ps1 -OutputDirectory <external-scratch>` after building the launcher. Pass `-Package <fresh-extraction>` to check the shipped version. Use a normal local path for the Windows PowerShell assembly loader. [Offline tests](../../tools/test-vise.ps1) cover a stale installer cache, both front ends, checksums, disabling, missing ViceHook, conflicting binaries and edited files.

**Live check, 2026.12.14.3.** Release runner SHA-256 `b577e25e3680666aca4474548dc1ea1802cacb25a3ae19c35e272021c8847883`. The first launch waited at the menu. For the second launch use an independent house save, private warm cache, VISE on, the generic mod loader off, 1440p Quality, no frame generation or Ray Regeneration. Supply `VINT_LOG=info` and a lab-only [live pad file](../../crates/vint-hle/src/modules/gameinput/script.rs#L25). Following the input-ready message, append one `press A 200` line. The menu reported a live player. Three plugins loaded with zero failures, ViceHook attached and No Filter held 11 of 11 vignette and gradient values and both colour values. Film grain and lens effects followed the title. The test closed with status 0 after the first effect report. The runtime log confirmed both CPU masks, the 16 MiB graphics threshold, 128 MiB local cap and an actual local allocation. Private VISE log SHA-256 `0bc4a45ab287c3c37ecbdcaf6901ac87591d8a75a9ef2281010dffb9f77aa592`. Runtime log SHA-256 `e26ce3a94c0f9a7b9818782d5a734621b4f24233f30f86e856a2da0bb4912608`. This checks initialization and script operation only. Third-party ASI compatibility varies.

## Picture controls

Ray Regeneration starts off. On sets `VINT_RAY_REGENERATION=1`. Auto leaves `VINT_RAY_SCOPE` unset for opaque and glass. Explicit All, Opaque, Water and Glass send the lowercase value even when the initial switch is off, so F10 can enable the selected surfaces later. Water is experimental and may look softer. These switches leave upscaling and frame generation independent. Depth of field defaults on and sends `VINT_DOF=on` or `off`. Vignette uses `VINT_VIGNETTE=on` when enabled.

[Game settings](../../launcher/GameSettings.cs#L59) compare `settings.ini` with `launcher-wrote.ini` and import supported F10 edits only when the launcher has no newer choice. [At Play](../../launcher/GameSettings.cs#L91), reset `ray_regeneration`, `dof`, `vignette` and the old `taa` key to `default`. Leave the F10 keys `heat_haze` and `temporal_aa` intact. Advanced switches also accept `VINT_HEAT_HAZE` and `VINT_TEMPORAL_AA`. The runtime resolves [shader variants](../../crates/vint-gpu/src/shader_replace.rs#L215) beside `bin\vint.exe` unless explicitly overridden with `VINT_SHADER_REPLACE`.

## Files, launches and isolation

[Play and Precompile](../../launcher/Actions.cs#L78) run locally with a per-child environment. [Direct log handles](../../launcher/ChildProcess.cs#L79) let the child continue if the launcher closes. The [runtime](../../launcher/Runtime.cs#L24) uses `VINT_DATA_DIR`, `VINT_CACHE_DIR` and `VINT_FSR_PATH` with the existing folder layout. Prefer the configured cache, then a warm shared cache or an existing local cache. The launcher never moves those trees. [Output checks](../../launcher/Platform.cs#L23) reject source-tree destinations. [Play backups](../../launcher/Runtime.cs#L144) retain three timestamped ZIP files under the title’s auto-backups folder.

Missing managed components require an explicit handoff to Classic, which can access the network. The desktop app itself performs no downloads or report uploads. The [Classic benchmark handoff](../../launcher/Runtime.cs#L179) requires a prepared `bench\save` copy and watcher. Classic runs `-NoGui -Benchmark` using a separate data tree. For routine performance experiments follow the [indoor test budget](walking.md) with independent save copies.

## Verification

Run `pwsh -NoProfile -File tools\test-launcher.ps1` for the [offline suite](../../tools/test-launcher.ps1). Pass `-OutputDirectory` outside the repository to retain PNGs at a known location. The [UI harness](../../launcher/tests/Program.cs) renders synthetic screens at 100%, 125%, 150% and 200%, checks font resources and exercises page navigation with a hidden native handle. [Core tests](../../launcher/tests/Checks.cs) cover INI and JSON handling, F10, output guards, backups and a harmless child process. The PowerShell harness extracts only selected helpers from Classic and compares generated launch plans. It never runs a real game. Timings measure off-screen launcher work and exclude game performance.
