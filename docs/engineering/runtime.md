---
id: "runtime"
title: "From title startup to a presented frame"
kind: "source"
revision: "3b97bc37fdca6be84b7e2a239c64eaed615ffdb5cedb55a688f199f4e58b2e28"
tags: ["architecture","build","windows","rust","d3d12x","loader","hle","shader","recording"]
symbols: ["run","identify","HleResolver","with_state","State::bind","submit_cut","Host::submit","relay_land"]
---

# From title startup to a presented frame

Start with [the executable path through the CLI](../../apps/vint/src/main.rs#L124). The Rust workspace targets Windows x64. VINT loads the title image, resolves imports and translates the console graphics interface onto host D3D12. Treat title simulation, CPU command recording, submission, GPU execution and presentation as separate work.

## Where to investigate

| Question | First source to read | Next boundary |
|---|---|---|
| Which build and options are running? | [run](../../apps/vint/src/run.rs#L16) prepares the image and looks up its original BLAKE3 via [identify](../../crates/vint-game/src/lib.rs#L34). | Check the printed build label, console and binding counts. [Binding](../../apps/vint/src/run.rs#L136) returns before running title code unless `--execute` is supplied. |
| Who handles graphics calls? | [D3D12.X module](../../crates/vint-hle/src/modules/d3d12x.rs#L20) connects the allocator, device and caches. [GPU entry notes](../../crates/vint-gpu/src/lib.rs#L1) explain why calls reach the layer instead of staying in the title's inline packet writer. | Start in [list state](../../crates/vint-gpu/src/list.rs#L165), then [draw binding](../../crates/vint-gpu/src/draw.rs#L4067) and [draw](../../crates/vint-gpu/src/draw.rs#L8457). Record counts per title frame as well as time per call. |
| Why does a draw wait or disappear? | [Shader translation cache](../../crates/vint-gpu/src/shader_cache.rs#L44) and [pipeline readiness](../../crates/vint-gpu/src/pipeline/make.rs#L681) are distinct. | Check the [pipeline wait policy](../../crates/vint-gpu/src/pipeline/make.rs#L765), cache deltas and missing draws. A cache hit alone cannot establish host pipeline readiness. |
| When is work handed off? | [Queue execute](../../crates/vint-gpu/src/queue.rs#L665) calls [submit_cut](../../crates/vint-gpu/src/queue.rs#L238). An immediately runnable prefix can detach into [execute_late](../../crates/vint-gpu/src/host.rs#L11418). | Follow [held lists](../../crates/vint-gpu/src/queue.rs#L344), [submission](../../crates/vint-gpu/src/host.rs#L11619) and [completion](../../crates/vint-gpu/src/host.rs#L10604). See [queue ordering](queues.md). |
| Is pacing intentional? | [Frame interval](../../crates/vint-gpu/src/frame.rs#L83), [event wait](../../crates/vint-gpu/src/frame.rs#L306), [queue present](../../crates/vint-gpu/src/queue.rs#L991), [host present](../../crates/vint-gpu/src/host.rs#L16493). | Inspect effective cap, even pacing, generated frames, wait time, swap-chain call and intervals between title presents. These measure different events. |
| Does streaming starve a frame? | [Storage workers](../../crates/vint-hle/src/modules/dstorage.rs#L624), [unpacking](../../crates/vint-hle/src/modules/dstorage.rs#L1382), [mip handles](../../crates/vint-gpu/src/mips.rs#L1) and [graphics uploads](../../crates/vint-gpu/src/host.rs#L8641). | Follow an asset from request to first consumer. See [streaming](streaming.md) and [buffer ownership](memory.md). |

## Startup, profile changes and shutdown

- [Shader setup](../../apps/vint/src/main.rs#L286) checks the shader cache directory and opens replacements. Surface startup errors before entering the title. Keep the output root outside the checkout and check resolved descendants, including any junctions.
- [Profile loading](../../crates/vint-hle/src/settings.rs#L568) loads controller preferences from `pad.ini` alongside settings and HUD preferences. Changing profiles resets stale menu state. Missing preferences use the new profile's defaults. [Language selection](../../crates/vint-hle/src/settings.rs#L336) treats `VINT_LANGUAGE=auto` and `system` as explicit requests for the OS choice, even if the profile stores another language.
- [Save recovery](../../crates/vint-hle/src/modules/xgamesave.rs#L350) verifies the newer manifest and its files before retiring a previous version. Migration must succeed before a later update can shadow legacy data. Exercise interruption and recovery on independent copies only.
- [Queue cancellation](../../crates/vint-hle/src/modules/xasync.rs#L115) removes tasks for their owner. A previously cancelled callback cannot run another operation that reused its block. On shutdown, unregistering a callback can suppress a later callback. Closing a child window should leave the title running.
- `vint zip-logs` redacts Windows profile paths. Review the contents before sharing any archive.

## Build and compare like with like

The VINT fork builds the [application package](../../apps/vint/Cargo.toml#L2) as `bin/vint.exe`. The [desktop launcher](launcher.md) sits at the root of an extracted archive. [Vint Launcher.cmd](../../release/Vint Launcher.cmd) starts it without arguments and retains the [Classic entry point](../../release/vint.ps1#L58) for arguments or a missing desktop executable. Use `vint.ini`, `.vint-root`, `vint-*` crates and `VINT_*` switches. The direct command, desktop and Classic launchers all use these names. The [launcher allowlist](../../release/launch-variables.txt) excludes private harness switches. `VINT_QUAD_PREWARM` names a selection file, while `VINT_QUAD_PREWARM_ALL=1` builds every mask variant. The default shared cache is `%LOCALAPPDATA%\vint\cache`. Explicitly select the existing cache folder to reuse another location. The game save layout is unchanged.

The [translator inputs](../../crates/vint-shader/src/key_sources.rs) and [cache codec](../../crates/vint-gpu/src/shader_cache/identity.rs) retain prior key bytes only for reviewed, hash-matched source files. Stable serialized field names, the DXIL compiler ID and the DirectStorage format signature are data identifiers. No old environment variables are read. The key includes each current switch value. Remove the corresponding exception on a real translator change and explicitly review the digest tests. Never change a pinned digest just to get a warm cache. The public branch starts from a fresh snapshot. Original binary names and digests in measurement tables identify the builds that actually ran.

Use [build-launcher.ps1](../../tools/build-launcher.ps1) and a standard release CLI build for the [offline ZIP packager](../../tools/package_vint.py). Its `--runtime` input is a trusted runtime bin directory with the reviewed DLLs. It takes the launcher, runner and shader replacements from the current build, pins the [AMD bundle](ray-regeneration.md) and includes the [font notices](osd-typography.md). It excludes cache, data, launch preferences and logs. Verify the exported `SHA256SUMS.txt` after extraction.

[Toolchain](../../rust-toolchain.toml) pins Rust 1.100.0 and `x86_64-pc-windows-msvc`. Verify the compiler actually selected by PATH. [Cargo profiles](../../Cargo.toml#L70) set code generation. [Application features](../../apps/vint/Cargo.toml#L28) select instrumentation separately. Commands below run from the checkout root in PowerShell. Use the [release checks](releases.md) when producing a public build.

```powershell
git rev-parse HEAD
rustc -Vv
cargo metadata --locked --offline --no-deps --format-version 1
cargo build --locked --release -p vint
./tools/build-launcher.ps1
python tools/package_vint.py --runtime $TrustedBin --output $LocalStage --version 2026.12.14.1
cargo build --locked --release -p vint --features bench --target-dir target/bench
cargo build --locked --profile diag -p vint --features diagnostics,bench
cargo build --locked --profile tracy -p vint --features tracy,bench
```

Keep each binary and its matching symbols. The bench executable above is `target/bench/release/vint.exe`. [build.rs](../../apps/vint/build.rs#L211) still writes replacements to the repository's `target/shader-replace`. Check [DXC selection](../../apps/vint/build.rs#L153), replacement hashes, runtime DLLs and the working directory when staging a comparison. A Cargo binary alone does not reproduce a launcher profile.

[Config](../../crates/vint-core/src/config.rs#L22) separates `VINT_GAME_DIR`, `VINT_CACHE_DIR` and `VINT_DATA_DIR`. Use dedicated test data and cache folders. Preserve real saves. [run.rs](../../apps/vint/src/run.rs#L28) selects shader and storage cache subfolders. [d3d12x.rs](../../crates/vint-hle/src/modules/d3d12x.rs#L53) also selects the pipeline cache. Freeze all three for warm repeats and label first-use runs separately. The launcher constructs options in [vint.ps1](../../release/vint.ps1#L430), applies [Extra settings](../../release/vint.ps1#L656) and can still add benchmark settings later. Record resolved settings and startup messages.

For a change, first run the relevant tests, for example `cargo test --locked -p vint-gpu copy_runs_into`, `cargo test --locked -p vint-gpu kept_limit_tests` or `cargo test --locked -p vint-gpu only_one_racing_request`. Then run the [capture protocol](capture.md). These are suggested engineering commands, not recorded build results.

## Windows release checks

Run `cargo test --workspace --lib --bins --locked` before publishing. The [loader tests](../../crates/vint-loader/src/callhook.rs) exercise callbacks, return slots and register preservation. The loader owns the saved register layout used by mouse input, controller icons, screen effects and CPU worker wakeups. [Keyboard prompts](../../crates/vint-game/src/prompts/font.rs) fall back to built-in Enter and Backspace outlines when the corresponding Windows glyphs are missing.
