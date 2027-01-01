# Building

This page describes the build options, the caches and the tests. What to install
and how to build and play is in [Getting started](getting-started.md).

## Commands

Everything is plain cargo, from the folder of the source code:

| Command | What it makes |
|---|---|
| `cargo build --release` | the product, `target/release/enginehook.exe`: fully optimised, a few minutes for every build |
| `cargo build` | the everyday build, `target/debug/enginehook.exe`: optimised too, a change to one file takes seconds; not for frame rate figures |
| `cargo check` | nothing: it only checks the code. Run it before you propose a change |

The settings of the builds are the profiles in `Cargo.toml` and the processor
(`x86-64-v3`, which means AVX2) in `.cargo/config.toml`. On a processor without AVX2 the
program shows a message and ends before anything else runs. Where AVX-512 helps, the program
has a second form of that code and chooses at the start: no build option is needed. A
`RUSTFLAGS` variable of your own replaces the second file; the build then stops and says
which flag is missing.

The log names the build in its first line and in its `start:` line:
`build=release options=none` is the product.

## Libraries

The build needs four libraries of Microsoft and AMD: the D3D12 Agility SDK, the
DXC shader compiler, DirectStorage and the FidelityFX SDK. With `--features amd` it
also needs AMD GPU Services. Their versions, addresses, hashes and licences are in
one list, `crates/enginehook-d3d12/build_vendor.rs`.

What is missing from `vendor/` is downloaded, checked against its SHA-256 and
unpacked. What is there is used without the network, and `cargo clean` leaves it.
An interrupted download goes on at the next build. To build without a network, copy
`vendor/` from another computer.

The download uses `curl` and `tar`, which are part of Windows.

## Options

Add options with `--features`, to `cargo build` or `cargo build --release`.
Several go after a comma:

```powershell
cargo build                                        # standard, everyday build
cargo build --release                              # standard, the product
cargo build --release --features amd               # with AMD's AGS library
cargo build --features nvidia                      # for NVIDIA cards, experimental
cargo build --features intel                       # for Intel Arc B cards, experimental
cargo build --features amd,telemetry               # with performance counters
cargo build --features nvidia,telemetry-full       # with every draw and bind
cargo build --features diagnostics                 # with the Direct3D debug layer
```

| Feature | What it does |
|---|---|
| none | the standard build: plain Direct3D 12, for AMD cards |
| `amd` | for AMD cards too, through AMD's AGS library and its shader instructions. See [Build flavours](#build-flavours) |
| `nvidia` | for NVIDIA cards, experimental. Not together with `amd` |
| `intel` | for Intel cards of the Arc B series and newer, experimental. Not together with `amd` or `nvidia` |
| `telemetry` | performance counters. See [Architecture, "Measurement"](architecture.md#measurement) |
| `telemetry-full` | also each draw and bind. It costs GPU time: no frame times from it |
| `telemetry-memory` | also who holds the memory. It stalls frames |
| `diagnostics` | the Direct3D debug layer and longer crash reports |

There are more, each for one investigation, described in `apps/enginehook/Cargo.toml`:
`shader-capture`, `eager-variants`, `camera-bench` and the three `chunk-probe` ones.

### Build flavours

The GPU side is chosen when building, never at run time:

| Flavour | Command | Device | Translated shaders |
|---|---|---|---|
| standard | `cargo build --release` | `D3D12CreateDevice`; no AGS code, DLL or import | plain DXIL forms |
| `amd` | `cargo build --release --features amd` | through AMD GPU Services; without its DLL the open stops with `ags-library-missing` | the AGS intrinsics where the device reports them |
| NVIDIA, **experimental**: may not work correctly yet | `cargo build --release --features nvidia` | as standard, on NVIDIA cards only | plain DXIL forms for waves of 32 lanes |
| Intel, **experimental**: never run on a card, and it does not reach the game yet | `cargo build --release --features intel` | as standard, on Intel cards only | plain DXIL forms for waves of 8 to 32 lanes |

- All are built in the same folder: the last one replaces the others. To keep
  more than one, give each its own `CARGO_TARGET_DIR`.
- More features go after a comma: `--features nvidia,telemetry`. `nvidia` with
  `amd` does not build (`nvidia-with-amd`), nor does `intel` with either
  (`intel-with-another-maker`).
- The flavour is part of the translator fingerprint: each has its own set of
  translated shaders and its own mark of what is prepared. The first start (or `prewarm`) of another
  flavour translates and compiles everything once and leaves this one's
  stores as they are.
- `amd` and standard run on AMD GPUs only, the NVIDIA flavour on NVIDIA
  GPUs only, the Intel flavour on Intel GPUs only. Any other adapter is refused
  by name at the device open (`ags-device-not-amd`, `standard-device-not-amd`,
  `nvidia-device-not-nvidia`, `intel-device-not-intel`).
  The GPU facts are constants in `crates/enginehook-d3d12/src/gpu_build.rs`.
- Only with `amd`: `prewarm --fresh-driver-cache` (refused as
  `fresh-driver-cache-needs-amd`).
- Code only the standard flavour has, in a file the translator fingerprint
  reads, carries exactly `#[cfg(not(feature = "amd"))]`: the `amd`
  flavour's fingerprint is taken without it (`build_strip.rs`,
  `amd_ags_form`), so an edit there does not invalidate that one's caches.
- **A maker in one place.** `gpu_build::NVIDIA`, `gpu_build::INTEL` and the
  features `nvidia` and `intel` are written in `gpu_build.rs`, the manifests,
  the device opening (`device.rs`, `device_standard.rs`, `device_start.rs`)
  and the choice of the translator's `Driver`. Everywhere else the code asks
  `gpu_build.rs` a named fact of the card (`STAND_IN_TARGETS`,
  `MASK_IN_EVERY_STAGE`, `ROOT_DATA_VOLATILE`, `VIEW_SLOTS`, `COMPILE_STACK`),
  a constant with its reason and source written once, there: another maker is
  one more column of those facts. Code only one maker has is a module of its
  own behind one call that every flavour makes (`card_probe.rs`,
  `pipeline/make/first_bind.rs`, `pipeline/prepare/compile_stack.rs`). `tools/check_card.py`
  refuses a maker named anywhere else (`card-maker`).

The log says once at the device open which build and GPU it is, and every stop
repeats it as `STRICT STOP start`:
`start: flavour=.. commit=.. build=.. options=.. windows=.. gpu=".." id=vendor:device driver version=.. lanes=min..max
descriptors=view/sampler/rtv/dsv uses=..` (`uses`: what the title needs and no device open checks, 1 yes, 0 no;
`points_cut` is no need: 1 is a device whose point samplers cut a place where the console's round it).
`tight_buffers=width>size/alignment,..`: what the device takes for a tightly placed buffer of five widths, `none` without the tier.
The NVIDIA flavour adds `formats_refused=..`: which uses of the title's target formats the card refuses, and the
format made instead (`86:uav+load>28`), or `none`; and `card=..`: the card's tiers and heap sizes (`?` for no answer).
The Intel flavour adds both too, `card=..` with the resource heap tier and whether the card has doubles.
A few seconds later it writes `card probe`, the time of a small known piece of work.
Under Wine the line also names Wine, its Direct3D 12 layer and the launch variables.

#### The NVIDIA flavour (experimental)

This build is experimental and may not work correctly yet. It is written from what
other projects saw on those cards, and has the fixes for them that Vodka found and
that fit here. Logs from people who try it are welcome.

What the card and Windows need:

- Resizable BAR on, in the firmware and in the driver. Without it the start
  stops with `gpu-upload-required`. GTX 16 and RTX 20 cards do not have it.
  Windows 10, and Windows 11 before 24H2, also need Developer Mode on.
- Other projects report that the title loses the device (`0x887A0005`) until
  the driver's own shader heap for the program is set to 2048 MiB: driver
  profile setting `0x001ABC0F`, a size in bytes, so `0x80000000` (`0x40000000`
  is 1024 MiB, for cards of 8 to 10 GB). The loss comes right after the loading screen, when the
  driver's default of 512 MiB is full. This needs a driver profile
  editor run as administrator, with a profile for `enginehook.exe`. EngineHook
  does not touch driver settings; the log says the size it finds
  (`driver's heap of compiled programs`).
- The driver's shader cache (NVIDIA settings, "Shader Cache Size") is best set to 10 GB or
  more: other projects saw the default of about 2 GB fill up, and the pipelines compile again at each start.

What to send: the line that starts with `start:`, the whole
`STRICT STOP` report if there is one, the log file, and a picture if something
is drawn wrong. Lines with `the driver refused a pipeline` in the log name shaders the
card's driver does not take; a crash report is as useful as a stop. Say if Resizable BAR is on and if the shader heap was set.

#### The Intel flavour (experimental)

This build is experimental. It has never run on an Intel card, and today it cannot
reach the game: it stops with `descriptor-increment` when the game creates its
device, because Intel's driver keeps a view in 64 bytes where the game counts 32
. It exists so that a
start on such a card says what the card is and where it stops.

Which cards:

- Arc B series (B570, B580), the Xe2 chips of Core Ultra 200V and the Xe3 ones
  after them: their drivers report everything the game's shaders use.
- Arc A series (A310 to A770) and the chips before Xe2 (those of Core Ultra
  100, for one): the start stops with
  `intel-card-without-64-bit-atomics-on-typed-views`, which some of the game's
  shaders use. The Arc A also lacks the second resource heap tier.

What the card and Windows need: Resizable BAR on, in the firmware (without it
the start stops with `gpu-upload-required`), and a current driver.

What to send: the line that starts with `start:`, the whole `STRICT STOP`
report, and the log file.

### Special builds

`RUSTFLAGS` must repeat `-C target-cpu`. In PowerShell, for this computer's
processor only (do not give such a build to others):

```powershell
$env:RUSTFLAGS = "-C target-cpu=native"; cargo build --release
```

A profile-guided build (PGO) needs `rustup component add llvm-tools`. Build with
`-C target-cpu=x86-64-v3 -C profile-generate=<folder>`, play a normal session,
merge the files with `llvm-profdata merge -o merged.profdata <folder>`, then build
with `-C target-cpu=x86-64-v3 -C profile-use=<full path>/merged.profdata`. Do not
measure the frame rate with the first of the two.

## Warming the shader and pipeline caches after a translator change

A change to the code in `crates/enginehook-decompiler/src`, other than to comments,
makes the next start translate every shader again. Pipelines whose shaders came
out different are compiled again too. This takes minutes. A change to a row of
`crates/enginehook-shader-tuning/src` redoes the shaders the row is for and no
other: seconds. You can do either ahead of time, without starting the game:

```powershell
cargo build --release
target\release\enginehook.exe prewarm <game folder>\game_scarlett_master.exe
target\release\enginehook.exe prewarm <game exe> --limit 200   # a quick test
```

`prewarm` follows the [archive storage mode](#archive-storage) used for play.
Direct prepares an archive index and acceleration structure data. Full and
Selective convert the selected archive data and textures. All modes then prepare
shaders and available pipeline recipes. The command loads no game code.

- It needs the game closed: only one of the two runs at a time on the same data.
- Use the same `enginehook.exe` that you play with: the driver keeps a separate
  cache for each program.
- `--limit N` takes only the first `N` pipelines and their shaders. The next start
  still does the rest.
- `--dry-run` checks the archive catalog in Direct mode and counts missing
  converted textures in Full and Selective modes.
- `--fresh-driver-cache` starts an empty driver cache and compiles every pipeline
  again (this can take 15 minutes or more). This frees the space taken by old
  builds.
- The last lines say how many entries the driver's cache files hold. The list a
  release brings fills about 70,000 in one. Past 131,072 the driver takes 256 MB more
  RAM. That is only said, but after `--fresh-driver-cache` it ends as the error
  `driver-cache-over-index`.

## Tests

Run the tests of the crate you changed, for example:

```powershell
cargo test -p enginehook-core
cargo test -p enginehook-seam
cargo test -p enginehook
```

`cargo test` replaces `target/debug/enginehook.exe` with a build of its own, which
refuses to play or prepare (`test-build`). Run `cargo build` afterwards.

All of them run on the software adapter of Windows. No test, example or bench
opens the graphics card, whatever the command: the few that need it are listed as
`ignored, needs the card`, and even with `--ignored` they fail by name until
`ENGINEHOOK_CARD_TEST` names that one test.

```powershell
cargo test -p enginehook-d3d12
```

Tests marked `#[ignore]` are run on purpose, one at a time, with
`-- --exact --ignored <name>`. They are benchmarks, or they set something for the
whole process. For one that needs the card, close the game first and do not stop it
in the middle: this has left the driver in a state that only a restart cleared.

With `cargo-nextest` each test runs in a process of its own
(`cargo nextest run -p enginehook-seam`).

## Configuration

Everything has a place beside the program. To keep something elsewhere, name it in
`enginehook.toml` beside the program (`enginehook.example.toml` is an example) or
in an environment variable. The first one that is set counts:

| Folder | Order |
|---|---|
| data, everything the program writes | `ENGINEHOOK_HOME`, `data_dir`, `data/` beside the program |
| cache | `ENGINEHOOK_CACHE_DIR`, `cache_dir`, `cache/` in the data folder |
| game, only read | the command's argument, `ENGINEHOOK_GAME_DIR`, `game_dir`, `game/` beside the program |

The keys are under `[paths]`. A relative path starts at the folder of
`enginehook.toml`. `ENGINEHOOK_CONFIG` names another settings file. The command
`enginehook config` says what chose each folder and changes nothing.

For a program in cargo's `target`, "beside the program" is the folder
`EngineHook-play` beside the source code, because `cargo clean` deletes `target`.
A program anywhere else uses its own folder. To play from another folder, copy
`enginehook.exe`, the DLLs, `D3D12/` and `licenses/` there from `target/release/`.

### Archive storage

VINT reads this setting from `enginehook-settings.ini` in the data folder.
A new profile and a profile with neither storage key use Direct.

```ini
storage_mode = direct
```

- `direct` reads the original game archives during play. This saves disk space
  and adds CPU work while streaming.
- `full` converts CPU data, geometry and textures in advance.
- `selective` reads CPU data from the originals and converts geometry and textures.

Keep the original game files for every mode. Existing `storage_mode` choices
take precedence regardless of line order. Older files with only `compact_cache`
keep their selection, with `off` mapped to Full and `on` mapped to Selective.
The next settings save writes the equivalent `storage_mode`.

### The list of pipelines of a release

`pipelines.list` beside `enginehook.exe` is what a new player's first preparation
compiles. VINT packages take it from `native/pipelines.list` when the checkout has
that file (`tools/package_vint.py`). Make it anew for each release, last of all:

1. Let the program that is to be released finish a preparation on the data folder of
   the test runs. Its answers say which listed pipelines are of this build.
2. Close the game and, with the same `--features`:
   ```powershell
   cargo run --release -p enginehook-d3d12 --features amd --example pipeline_list -- `
     make <BLAKE3 of the title's executable> pipelines.list <data folder>\cache\enginehook
   ```
   More cache folders may follow: their lists are joined. They are only read.
3. Read the counts it prints (`show <file>` prints those of a file) and put the file
   beside `enginehook.exe` in every flavour's archive: one list serves them all.

An old list does no harm but helps less: a change of the shader translator, of the
way linked mesh shaders are named, of the root signatures EngineHook derives or of the
source key's format leaves records in it that nothing asks for, or whose shader is
not found and is skipped by name. A list made for another build of the game is not
taken. A player who is already prepared gets a new list too: the next start prepares
once more, for what it adds.

If the data folder cannot be written, the program stops and says so; it never
uses another place instead. It also refuses a data folder inside the source code
or a build folder, and a data or cache folder inside the game folder
(`data-folder-in-game-folder`), where it writes nothing. To go on, move EngineHook's
own files (`saves`, `cache`, `logs` and the settings) to another folder, leave the
game's, and name that folder; when the program itself is in the game folder, move
the program out with them. The folder names are in `crates/enginehook-host/src/layout.rs`.

`[shaders.savings]` in the same file turns single passes of the shader translator on
or off, for tests: `neighbours = false`. Only passes that make a shader cheaper and
leave its values alone can be named; the list, with the drivers each is on for, is
`crates/enginehook-decompiler/src/savings.rs`, and a wrong name stops the start and
lists them. Each choice keeps a set of translated shaders of its own.

The tunings of single shaders (`crates/enginehook-shader-tuning`) are named in the same
table. A change of one translates only its own shaders again. Three are off unless asked for,
because they gained nothing on the card: `sun-march`, `step-reads-cloud` and
`step-reads-clear`, all for the march through the fog.

`gpu_events = true` under `[diagnostics]` names the game's passes and EngineHook's own
work for a GPU profiler ([GPU events](gpu-events.md)). `gpu_validation = true` there is
for a diagnostics build.

The site tables are data: `crates/enginehook-adapter/sites/<seam>.toml`,
compiled into the binary; there is no override file or environment variable.

## Linux

EngineHook works on Linux through Proton.

The build needs a few more tools:
[`cargo-xwin`](https://github.com/rust-cross/cargo-xwin) (the Windows libraries and
the linker), `clang`, Wine (it runs the shader compiler), `curl` and `unzip`.

```bash
cargo install --locked cargo-xwin
rustup component add llvm-tools
cargo xwin build --release --target x86_64-pc-windows-msvc
```

Add options with `--features`, as on Windows. A build without `--target` stops,
because it would be for Linux.

The program is `target/x86_64-pc-windows-msvc/release/enginehook.exe`. Start it with
Proton; nothing else is needed. Plain Wine does not do: it has another Direct3D 12. A
Linux path is written `Z:\home\...` in `enginehook.toml`.
