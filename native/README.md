# EngineHook

- **A native PC title.** EngineHook steps in where the engine creates, fills and uses its
  graphics resources, and does there what a PC game would do. There is no unified memory:
  what only the graphics card uses lives in video memory.
- **The way frames reach the screen, rewritten.** One frame cap of our own for the whole
  game, at any number or following your monitor. It waits before the game reads your
  controls, not after. The picture keeps its shape in every window. See
  [Frames on the screen](#frames-on-the-screen).
- **A new shader decompiler.** It turns the console's machine code back into clean
  programs, improves them, and writes all of the game's roughly 26,000 shaders again for
  the PC. The median shader has 17% fewer instructions than in version 2.1: see
  [Shaders](#shaders).
- **Asynchronous pipeline compilation.** Most pipelines are compiled before the game starts.
  When the game asks for one that is missing, it does not stop and stutter: the pipeline is
  compiled in the background, and its object appears as soon as it is ready.
- **DirectStorage, redone.** Textures and models go from the disk straight into video
  memory, and the graphics card unpacks them. Less is read twice, and less memory is used:
  see [From the disk to video memory](#from-the-disk-to-video-memory).
- **The game's own scripts, repaired.** Mistakes in missions, minigames and encounters are
  corrected in memory when the game loads them: 155 functions in 88 scripts so far, in 21
  fixes with a switch each. Seven fixes are on, and you can turn on the others. No
  file of the game is changed.
- **Real native resolution when you want it.** Set the upscaler to off in the F10 menu and
  none is left running, Rockstar's own included: see [Stats](#stats).

EngineHook shares code with the VIctory family of projects, but its design is different.
Most of those keep the console's memory and have to find and copy what changed in it while
the game runs. In EngineHook that work does not exist, because the engine itself says when
its data is written.

You can start a new game or load a save, and play in the open world with ray tracing
on. You need your own original copy of the game: EngineHook contains no game files.
To build and start it, follow [Getting started](docs/getting-started.md).

## Shaders

The game's shaders are machine code for the console's graphics card. The new
**decompiler** first turns that code back into a clean program, with values, conditions,
loops and named resources. It then removes the work done twice, and only at the end
writes the shader for Direct3D 12. A test tool compares the results with the
console's own code. Parts of the decompiler come from the VIctory projects
([credits](NOTICE)). [Shaders](docs/shaders/README.md) explains how it works.

## From the disk to video memory

Textures and models go through **DirectStorage** straight into video memory, where the
graphics card unpacks them. What the game drops is kept for a while, because it often asks
for it again moments later, and texture levels it no longer uses are given back. This saves
copies, repeated reads and memory.

## Frames on the screen

Until 3.0 up to three limiters followed each other in one frame, and the game had already
read your controls when it waited. Now one place holds the frame, right before the keyboard,
the mouse and the controller are read.

- **Frame cap:** any number from 20 to 1000, also with decimals, no cap, or automatic.
  Automatic takes the exact refresh rate of the monitor the game is on. A change in the F10
  menu works at once.
- **Shape:** the picture is never stretched. A window or a monitor of another shape gets
  black bars. F11, Alt+Enter and the launcher now open the same full screen.
- **FSR 4** moves the picture by AMD's own sequence between frames, as AMD's guide asks.

## Features

- **Resolution and upscaler change while you play.** AMD FSR 4, the game's own
  upscaler, none, or [one you add yourself](docs/upscaler.md).
- **AMD Anti-Lag 2**, for a faster answer to the controls. Off by default.
- **Screen effects you can turn off:** depth of field, vignette, dark edges, heat haze
  and the vignette while aiming.
- **Fixes for other faults of the game itself**, such as crashes, saves that fail at a high
  frame rate and wrong pictures, each with its own switch.
- **Keyboard and mouse** with the keys of GTA V on PC, all of which you can change, and
  button pictures that follow the device in use.
- **First person view**, on foot and in vehicles. Off by default.
- **The F10 menu in 12 languages.** English until you choose another, and
  [you can improve them](docs/translating.md).
- **A launcher for mouse, keyboard or controller**, which leads you through the first start.
- **PlayStation controllers:** the game's light and trigger effects, the battery level and
  the touchpad on the map.
- **Copies of your saves**, made by themselves before the first start of a new version, and
  [commands](docs/getting-started.md#saves-and-photos) to put one back or to bring saves over
  from other projects.
- **A folder for mods** that replace the game's data files:
  [how it works](docs/modding.md).
- **A benchmark** in the launcher: the same camera flight over the city every time.
- **A performance display** on F9: frame rate, what limits it, load, memory and the names of
  your graphics card and processor. **F6** records the time of every frame into a file.

## Stats

**60 fps at native resolution is not the same as 60 fps with an upscaler.** With
the upscaler off, EngineHook really draws at 1440p for a 1440p picture. With
Rockstar's upscaler the game draws at 960p and enlarges the picture. **Native is
more than twice the pixels in every frame.** Some projects keep that upscaler
running even with upscaling set to off.

The benchmark built into the launcher, 3.0 against 3.1, at **2560x1440 native, with no
upscaler, no frame cap and ray tracing on**. The mean of three runs each:

| Version | Average fps | 1% low |
|---|---|---|
| 3.0 | 64.2 | 46.9 |
| **3.1** | **65.2** | **49.4** |

The table below is older. It is from **version 2.1**, at **2560x1440 native, with no
upscaler and ray tracing on**. The frame rate limit was 120 fps:

| Scene | Average fps | Slow moments |
|---|---|---|
| **Opening scenes of a new game** | **83** | **64** |
| City, the camera moving along a street | 60 | 56 |
| **City, actual gameplay:** driving fast through heavy traffic | **58** | **53** |

"Slow moments" is the fps that 95% of the seconds reach or exceed. Each row comes from
one run of version 2.1, 40 to 65 seconds long; in the second row the camera flies along
the same street three times.

Our test PC. All results in this section come from it:

| Part | Model |
|---|---|
| Graphics card | AMD Radeon RX 7900 XTX, 24 GB |
| Graphics driver | AMD Software 26.12.1 |
| Processor | AMD Ryzen 7 7700X, 8 cores |
| Memory | 32 GB DDR5-6000 |
| Disk | NVMe SSD |
| System | Windows 11 Pro, 64-bit |

## What works today

| Area | State |
|---|---|
| Start, menus, loading a save | Works |
| Open world | Works, with ray tracing on. It cannot be turned off |
| Stability | Most sessions end without a crash |
| Display settings | Frame cap, V-sync, resolution and upscaler are in the launcher and the F10 menu, and change while you play. Tested at 2560x1440, and at 4K output with FSR 4 |
| Graphics settings | Every graphics setting of the game is in the launcher and the F10 menu. Values other than the default are marked experimental, and the launcher asks before it starts the game with them |
| Upscalers | AMD FSR 4 and the game's own upscaler both run. FSR 4 INT8 Lite is the default; a card that cannot run it starts with the game's own. You can add [your own upscaler](docs/upscaler.md), such as OptiScaler |
| HDR, screens wider than 16:9 | Unfinished and off. They can be [turned on in the settings file](docs/getting-started.md#hdr-and-wide-screens) |
| Mods | The game's data files can be replaced from a folder of your own |
| Sound, controllers, keyboard and mouse | Work, through a compatibility layer inherited from earlier projects |
| Online play | Not supported. The game runs with a local offline user |
| NVIDIA cards | Experimental: a [separate build](docs/building.md#the-nvidia-flavour-experimental) exists. It may not work correctly yet |
| Intel cards | Not supported. There is an [experimental flavour](docs/building.md#the-intel-flavour-experimental) to build yourself, which does not reach the game yet |
| Linux | Works, through Proton: [how to build it](docs/building.md#linux) |

### Known problems

- **The game can stop on purpose.** When the engine asks for something that
  EngineHook does not handle yet, it stops and writes the reason in the log.
  [Send us that log](#report-a-problem): it tells us what to add next.
- **5120x2880 needs an upscaler.** Without one the largest output is 3840x2160.
- **Single long frames.** Now and then one frame takes a tenth of a second or more.
- **Memory use is still high.** Version 2.1 used 10 to 13 GB of RAM while playing. Later
  ones need less.

## What you need

- Your own original copy of the game.
- Windows 11, 64-bit, or Linux with Proton.
- An AMD graphics card and driver with ray tracing, shader model 6.7 and
  Resizable BAR turned on. NVIDIA cards are experimental.
- **A processor with AVX2 is required:** an Intel Core from 2013 (Haswell), an AMD Ryzen, or
  newer. On one without it EngineHook says so in a message and does not start.
- **A processor with AVX-512 is recommended**, for example an AMD Ryzen 7000 or newer.
  EngineHook then uses wider instructions for finding hidden objects and for gathering the
  ray tracing scene. Without AVX-512 the same work is done with AVX2, and the picture is the
  same.
- About 190 GB of free disk space for the converted game data, on top of the
  game. An SSD is strongly recommended.
- 32 GB of RAM.
- A controller, or keyboard and mouse.
- The build tools listed in [Getting started](docs/getting-started.md#1-what-you-need).

A plain build uses Direct3D 12 alone. It can also be built with AMD's AGS library
([Build flavours](docs/building.md#build-flavours)).

The first start converts the game data before the game opens. This took about 45
minutes with version 2.1. After an update from 3.0 or 3.1 the converted game data stays, and
only the shaders are prepared again. After one from 2.1, part of the game data is too.

## How it works

The game is the Xbox Series version whose program file is
`game_scarlett_master.exe`. EngineHook loads that program and runs its own code
directly on the processor.

"Native" here means graphics and the memory behind them. Sound, controllers,
saves and system services still go through a compatibility layer, inherited from
earlier projects.

The points where EngineHook steps into the engine are called *seams*. At a seam it
does what a normal Direct3D 12 game would do, and gives the engine the result it
expects. Two rules shape the code:

1. Every graphics resource has one owner, a table called the `ResourceBook`.
2. A request is either handled or refused by name. Nothing falls back to a
   console path in silence.

[Architecture](docs/architecture.md) explains the parts and the terms.

## Report a problem

Open an issue in this repository and attach the log of that run. The logs are in
`data/logs`. Write:

- what you were doing, and what happened;
- whether it happens every time;
- your graphics card, driver version and Windows version.

One problem per issue. Look first whether someone has already reported it: if so,
add your log there.

Personal data in the log, such as your user name and folders, is replaced by
[tokens](docs/debugging.md#tokens-in-the-logs). The filter can miss an unusual
case, so give the log a quick look before you post it. The log also holds your
settings and the name of the other program that used the graphics card most. Other
files are not cleaned: [Getting started](docs/getting-started.md#5-when-it-stops)
lists what not to attach.

If you believe that something in this repository should not be here, open an issue
and name the file and your right to it. A part that is contested with a serious,
specific request is removed.

## Contribute

Logs from other PCs and graphics cards help as much as code. To change the code:

1. **Open an issue first.** Say what you want to achieve, why, and how. Wait for an
   answer before you write a large change.
2. **Send one change per pull request**, linked to its issue.
3. **Test it rigorously, and show the tests:** what you ran, on which hardware, and
   the result before and after.

**AI is welcome.** We only ask that the issue or pull request opens with a very
short explanation written by you. Below it, you can paste the part written by the
AI.

The full rules are in [CONTRIBUTING.md](CONTRIBUTING.md).

## Documentation

- [Getting started](docs/getting-started.md): build it and start the game
- [Building](docs/building.md): tools, build options, tests
- [Architecture](docs/architecture.md): how the code is organised, and why
- [Documentation index](docs/README.md): everything else
- [Legal](docs/legal.md)

## Licence and credits

EngineHook is free software under GPL-3.0-or-later ([LICENSE](LICENSE)); two of its
files are under version 3 only. It contains code derived from earlier GPL projects.
They are credited in [NOTICE](NOTICE), and
[docs/provenance.tsv](docs/provenance.tsv) lists the source files that hold their code. Third-party licences are in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

The game, its engine and its assets belong to their owners. EngineHook has no
connection with Rockstar Games, Take-Two, Microsoft or AMD. Nothing here grants
any right to them.
