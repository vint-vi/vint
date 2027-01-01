# Getting started

This page takes you from the source code to the running game.
[Building](building.md) has the details and the other build options. If the
state of the project is new to you, read
[What works today](../README.md#what-works-today) first.

## 1. What you need

- Your own original copy of the game: the folder that contains
  `game_scarlett_master.exe`. EngineHook contains no game files and does not
  help you get them.
- Windows 11, 64-bit, and an AMD graphics card. Linux works too, through Proton:
  [Building](building.md#linux) says what differs. The card and driver must support
  ray tracing, shader model 6.7 and Resizable BAR. Windows 10, and Windows 11 before
  24H2, also need Developer Mode on. Without one of these, EngineHook
  stops and names what is missing.
- Space for the shader and pipeline caches. VINT defaults to [Direct storage](building.md#archive-storage).
  Full conversion also needs space for converted game data.
- A processor with AVX2 (Intel Haswell, AMD Zen or newer). This is required: without it
  EngineHook shows a message that says so and ends, before anything else. In a virtual
  machine AVX2 may have to be turned on in the machine's settings.
- Recommended: a processor with AVX-512 (AMD Zen 4 or newer, for example). EngineHook uses
  it where it is there, and AVX2 where it is not. There is nothing to choose.
- [Rust](https://rustup.rs), installed with `rustup`. The first build installs
  the right version by itself.
- The Visual Studio Build Tools with the C++ workload. Rust needs their linker.

## 2. Build

In the folder of the source code:

```powershell
cargo build --release
```

This is the standard build, for AMD cards. Others, for example for NVIDIA cards
(experimental), are one option away: `cargo build --release --features nvidia`.
[Building](building.md#options) lists them all.

The first build takes several minutes. It downloads about 300 MB of Microsoft and
AMD libraries into `vendor/`, each under its own licence. The build names every
library with a link to its licence, and puts the licence texts in
`target/release/licenses/`.

The program is then `target/release/enginehook.exe`, with all it needs beside it.

## 3. Where things are

The program keeps its files in a folder `EngineHook-play` beside the folder of
the source code. It is made at the first start:

```text
enginehook/                  the source code
  target/release/
    enginehook.exe           the program
EngineHook-play/
  game/                      optional: your own copy of the game
    game_scarlett_master.exe
  data/                      made at the first start
    enginehook-settings.ini
    saves/                   only saves
    cache/                   preparation data, shaders and pipelines
    logs/                    logs and crash reports
  enginehook.toml            the folders you chose in the launcher
```

Your game can stay where it is: the launcher asks for its folder. A copy in
`EngineHook-play/game` is found by itself. EngineHook writes nothing into the game
folder, and refuses the game's own attempts to do so.

Your saves are outside the source code, so neither a new build nor `cargo clean`
touches them.

## 4. Play

Start `target/release/enginehook.exe`. The launcher opens: choose the folder of
your game, look at the settings if you like, and press **Play**. To start the
game without the launcher, for example from a shortcut, use `enginehook.exe play`.

At the very first start the launcher leads you in three steps: the game folder,
what this PC has against what the game needs, and the preparation. **Skip the
guide** shows the whole launcher at once. The guide is not shown again once the
game has started for the first time.

The launcher works with the mouse, the keyboard or a controller, and you can
change between them at any moment. The bar at the bottom shows what the keys or
the controller's buttons do where you are.

- Left is the list of pages: **Play**, then the settings by theme. The arrow keys
  or the controller's cross and left stick move; right goes into the page, left
  back to the list. Enter or the lower button chooses, Esc or the right button
  goes back. The shoulder buttons change the page from anywhere.
- With a controller, **Browse** opens the launcher's own list of folders, since
  the Windows window for choosing a folder cannot be used with one.
- **F11**, or the View button of the controller, puts the launcher over the whole
  screen and back. The window can also be resized and maximised; on a small
  screen it opens maximised.
- Which controllers are read follows **PlayStation controllers** and **Other
  controllers** under **Controls**. The launcher reads a controller only while
  its window is in front, and not at all while the game runs.

To update EngineHook, get the new source code and build again.

**First start.** Direct prepares an archive index and acceleration structure
data, then reads streamed content from the game files during play. If you
choose Full or Selective, preparation converts archives and textures first.
Every mode prepares shaders and available pipelines for your graphics card.

You can press **Stop** or close the launcher. Later starts skip completed work. In the last step **Skip** starts the
game at once and leaves the rest for later. After an update of EngineHook or of the
graphics driver, part of the work can be needed again. The update from 3.0 or 3.1 translates all
shaders again and compiles the pipelines that changed; the converted game data stays. The
update from 2.1 also converts part of the game data again. **Prepare now** on
the launcher's Play page does this work without starting the game. A game started
without the launcher shows the same progress in a small window.

If the preparation meets a damaged file of the game, it stops and the launcher names the
file. Copy that file again and press **Play**: what is already converted is kept. If a new
copy ends the same way, check the PC's memory and disk.

The number of threads for this work follows the PC's processors and free memory.
To set it yourself, change **Conversion threads** in the launcher, under
**Preparation**. The setting also holds for `enginehook prewarm`.

A new version of EngineHook often translates the shaders again and keeps the old
ones, about 1 GB for each version. Nothing deletes them by itself. The launcher
shows their size under **Preparation**; **Delete old shaders** removes them and
leaves the set in use, the converted game files and your saves alone.

In the AMD version the graphics driver's own shader cache grows with each
update. Past a limit the driver takes 128 MB more RAM for each of its two files.
The launcher's Play page then shows **Clean cache**: every shader compiles again,
which can take 15 minutes or more. It never starts by itself.

The game can still ask for a combination of shaders that the preparation did not know.
The graphics driver compiles it then: the object appears a moment later, and the frame rate
can be lower meanwhile. What you play is remembered, and the next preparation covers it.
A release brings a list of the pipelines our own test runs used, `pipelines.list` beside the
program: the next preparation compiles those too. A build of your own has no such list.

What a preparation that ended did not make is made when the game runs. The main menu takes
no input until that is done, and the progress is shown at the top of the screen. To go on
without waiting, hold **Backspace** or **B / Circle** for a second. The menu also opens by
itself when nothing has moved for a minute. F9 and F10 work meanwhile.

The first start chooses the largest output resolution your main monitor shows, up
to 5120x2880, and the upscaler FSR 4 INT8 Lite. If your graphics card cannot run
it, the game's own upscaler is chosen instead, up to 2560x1440, and the F10 menu
says so. Until then the launcher shows "The game chooses" for what you have not
picked yourself; what you pick there is kept. To play without an upscaler, set it to off
in the launcher or the F10 menu. The largest output is then 3840x2160: 5120x2880 is
offered only with an upscaler. A settings file you already have is not changed.

The frame cap starts at 60 fps. **Frame cap** offers 30 to
240, uncapped, and an automatic cap that follows the monitor; the settings file takes any
number from 20 to 1000, also with decimals. A change in the F10 menu works at once.
**Present** chooses between V-sync and no V-sync, which is the default and has the
lowest delay. Without V-sync the picture tears on a monitor without VRR (FreeSync,
G-Sync): choose V-sync there. A minimised window is held to 30 fps.

### Your own upscaler (DLSS, XeSS and others)

DLSS, XeSS and other upscalers are not part of EngineHook. You can add them with
OptiScaler: [the guide on upscalers](upscaler.md) explains why and how. The launcher opens the
same guide from the last entry of the list under **Upscaler**, in grey.

The launcher's settings are kept in `data/`. **Start in full screen** and **Skip
intro** hold only for a game started from the launcher.

**Benchmark** in the launcher, beside Play, measures how fast the game runs on your
PC. The game starts by itself in the city, a camera flies one street for a minute
to warm up and a second time to measure, then the launcher shows the result:
average, 1 % and 0.1 % low, worst frame, and whether the picture was upscaled. It
takes about three minutes and more at the first start. It uses your settings and
does not touch your saves. The frame cap and V-sync are off for the run only; if the
result names a frame limit of the graphics driver, turn that off yourself. Results are in
`data/benchmark/results`; compare only those with the same route number.
Without the launcher: `enginehook.exe benchmark`.

**Fixes** in the launcher corrects faults of the game itself, such as crashes, freezes,
spoken lines that never came, and prompts that ran too fast at a high frame rate. They
work in memory: no file of the game is changed. Each has its own switch and says what it
does. Most are on. Those that are off may be meant that way by the game, or have a side
effect. Two of those that are on change how the game looks: **Unstick the
weather** and **Add missing raindrops**. Saves made with the first one keep the new
season, even after you turn it off: to go without it, turn it off before you play, and
copy your saves first.

Keys in the game:

- **F10** opens the EngineHook settings. In them you can use the keyboard, the
  mouse or a controller: every graphics setting of the game, frame cap, V-sync, resolution,
  upscaler, language and subtitles. The game gets no input while they are open.
  The menu itself is English until you choose another language under Overlay,
  "Menu language" ([translating](translating.md)). The launcher's own texts are still
  English.
  Each setting says whether a change applies now or at the next start.
  - **Texture detail**, on the Graphics page, lowers the detail of all streamed textures, down
    to 50 %, to save video memory. It starts at 100 %, the game's own.
  - **Console profile** sets the graphics as on that console. Resolution and frame
    cap stay as they are.
  - **Screen effects**, last on the Graphics page, leaves out depth of field, the
    vignette, the dark screen edges, heat haze or the vignette while aiming. The
    vignette and the dark edges, the dark border around the screen, are off by
    default; the others are on. A change applies at the next start, which first prepares a
    few shaders.
  - **AMD Anti-Lag 2**, off by default, makes the game react sooner to the
    controls when the graphics card is the limit. It needs an AMD card and applies
    at the next start. It does not raise the frame rate.
  - **First person view**, under **Game** and off by default, lets a key (B)
    switch to the game's own first person camera and back. The game does not
    offer this view to the player, so some scenes may look wrong in it. In
    cutscenes the game keeps its own camera. **First person field of view** makes
    it wider.
  - **Advanced** has experimental settings. Each says what may go wrong.
    Below them are the ones this version of the game does not support.
  - **Del**, or **Reset** beside a changed setting, puts it back to its default.
    Two buttons reset all graphics settings or only the advanced ones.

  The upscaler, its render scale and the FSR 4 model change after a short pause.
  Leave the quality levels on "Default" if the game stutters, loads slowly or
  shows a low-detail world: the higher ones need more memory.

  The launcher has the same settings, with a search. Both write the same file. If graphics
  settings of the game are not at their default, **Play** asks first: you can cancel, go
  back to the defaults, or start anyway.
- **F11** or **Alt+Enter** switches between a window and full screen. The picture is
  never stretched: a monitor or a window of another shape gets black bars.
- **F9** switches the performance display: off, frames a second, compact (also
  the frame's time and the 1 % low), full (what limits the frame rate, load,
  memory, and the names of the graphics card, the processor and the kind of disk the
  game is on). Its corner and its size are in the F10 menu, under Overlay.
- **F8** gives the mouse back to the desktop, or to the game again.
- **F6** records the time of every frame into a file, until it is pressed again. For
  testers: [Frame log on a key](debugging.md#frame-log-on-a-key-every-build).
- **F7** changes when the vehicle camera turns back by itself: when the mouse
  rests, never, always.
- **[** and **]** make the mouse slower and faster until the game ends.

The game is played with a controller, or with keyboard and mouse. Both work at
any time, with nothing to choose. The keys are those of GTA V on PC, and of Red
Dead Redemption 2 for what GTA V does not have. On foot:

| Key | Does |
|---|---|
| W A S D | Walk |
| Mouse, left and right button | Look, fire and aim |
| Shift | Sprint |
| Space | Jump, climb, open the parachute |
| Ctrl | Crouch; in the water, dive |
| R | Reload; without a gun, hit. Nothing else: an interaction the game has on the same button is on F |
| Q, side button 5 | Cover |
| E | Interact, talk |
| F | Enter or leave a vehicle; on foot, the other interactions a prompt shows with it. Where the game offers two at once, F is the one of the Y button and E the one of the button that reloads |
| Tab | Weapon wheel: the mouse picks, the wheel goes through a kind. A tap puts the weapon away |
| Mouse wheel | Next and previous weapon; while aiming, zoom, for as long as it turns. With the phone in the hand: its camera's zoom, and up and down in its lists |
| X | Aim over the other shoulder |
| G | Throw a grenade, set off a bomb |
| C | Look behind |
| Caps Lock, side button 4 | Special ability |
| V | Change the camera |
| B | First person view and back, on foot and in vehicles. Only with **First person view** on (F10, **Game**) |
| Middle button | Focus the camera |
| M | Map |
| Z | Radar |
| Alt, held | The choice of the character. With it Q or side button 4 is Jason, E or side button 5 is Lucia; the one you play already does nothing. X switches to a partner in danger, F meets up, G hands over a bag, T asks your partner for what the game offers: to join you, to distract the cops, to split up, and C takes the weapon out of your partner's hand. These keys do nothing else until Alt is up |
| T | WAiNK, also while a message is on the screen. The game does not open it in a vehicle |
| Up arrow | Phone; the other arrows are the directional pad |
| Esc, P | Pause; with the phone in the hand Esc goes back |
| Enter, Backspace | Confirm, cancel. Alt+Enter is the window's and does nothing else |
| Weights, a drill on a safe | The right and the left mouse button are the two triggers. A weight comes down gradually once you let go; a drill turns with the left button and is pushed by degrees with the right one: too far stops it. The mouse wheel sets the weight pressed last, or the push of the drill, more finely |
| Locks and wires of a car | The mouse moves the stick to its spot; where two are asked for, A and D turn the left one, which stays where you let go |
| Fishing | The left mouse button casts and strikes. Space held reels in: let go when the line is about to break, then go on. A and D move the rod to the sides, Shift lets the line out |
| N, held | The mouse moves the right stick elsewhere |
| I J K L | The right stick, for tasks that ask for it |

In a car or a boat:

| Key | Does |
|---|---|
| W S, A D | Throttle and brake, steer |
| Mouse, left and right button | Fire and aim |
| Space | Handbrake |
| E | Horn |
| Shift, Ctrl | Lean forward and back |
| Q | Radio: tap for the next station, hold for the wheel. Period and comma: next and previous |
| H | Lights; held, the roof |
| X | Duck |
| Mouse wheel | Next weapon |

In a helicopter or a plane:

| Key | Does |
|---|---|
| W S | Throttle |
| A D | Turn |
| Num 8 and 5, or Shift and Ctrl | Nose down and up |
| Num 4 and 6, or Q and E | Roll |
| Space, left button | Fire |
| Tab, mouse wheel | Next weapon |
| G | Landing gear |

In menus and on the map, Enter confirms and Esc goes back, Tab and Q are the
shoulder buttons, and the mouse points, clicks and scrolls. In a shop a click buys
nothing: Enter does, and the left button held turns what you look at. R, Space, Shift and
Ctrl follow the controller layout that is chosen in the game's settings.

The buttons the game shows on the screen are those of what you used last: your
keys, or the controller's buttons.

The launcher changes the keys under **Keys**. They are in
`data/enginehook-keys.ini`, which the game reads again when you save it. A file
from before these keys gets them at the next start: the keys you had changed
stay, and the old file is kept as `enginehook-keys.old.ini`.

**Controls** in the launcher holds for a game started from there. It sets the
button pictures (Xbox or PlayStation), PlayStation and other controllers, the mouse
speed, an inverted mouse and when the vehicle camera turns back. Keyboard and
mouse can be turned off there.

Only one copy of the game can run at a time from the same EngineHook data.

### Saves and photos

Everything the program writes is in `data/`. To back up your saves, copy
`data/saves`. Before the first start of another version EngineHook also makes a copy by
itself; it keeps the newest ten of such copies, up to 1 GB. These commands do the rest. Close
the game first:

| Command | Does |
|---|---|
| `enginehook.exe saves list` | shows your saves, the copies and the photos folder |
| `enginehook.exe saves copy` | makes a copy now. EngineHook never deletes this one |
| `enginehook.exe saves restore <copy>` | puts a copy back. The saves of now are copied first |
| `enginehook.exe saves find [folder]` | looks for saves of other projects that run the game |
| `enginehook.exe saves import <folder>` | brings them over. A slot that is in use is refused, unless you add `--replace` |

The other project's folder is only read. The photos you take with the phone in the game are
also written as picture files into the folder that `saves list` names. If you delete a photo
in the phone's gallery, its file goes to the recycle bin.

### Mods

EngineHook reads mods from the folder `data/mods`, one folder or zip for each, and never
changes a file of the game. Today a mod can replace the game's data files; models, textures
and programs are not taken. `enginehook.exe
--no-mods` starts once without them. If a game with mods stops or crashes, all mods stay off
from the next start on, until you delete the file `held-off` in `data/mods/.enginehook`.
[Mods](modding.md) explains the rest, also for authors.

### HDR and wide screens

Both are unfinished, off, and only in `data/enginehook-settings.ini`. They work from the next
start:

- `hdr = on` asks for the game's own HDR picture, while HDR is on in Windows for the main
  monitor.
- `wide_output = 3440x1440` draws for a screen wider than 16:9. The file lists the other
  sizes. Title cards and videos are not adapted. A picture wider than 4096 needs an upscaler.

### Other folders

To keep the data or the cache somewhere else, choose another folder
in the launcher, under **Folders**. It moves nothing: copy your files yourself.
[Building](building.md#configuration) describes the same choices in
`enginehook.toml`.

## 5. When it stops

EngineHook stops on purpose when the engine asks for something it does not
handle yet. The log then has a line that starts with `STRICT STOP` and names the
reason. A crash also writes a report in the log.

After an error the launcher comes back, shows that line and offers the log.

The logs are in `data/logs`; the launcher has a button for the folder. Started
from a command line, the program prints the name of its log on a line that begins
with `Log:`; `<data>` there means the `data` folder.
The ten newest logs of the game are kept, and the ten newest of its preparations
(`enginehook-prepare-`).

To report a problem, open an issue in the repository and attach the log. Say what
you were doing, whether it happens every time, and which graphics card, driver
version and Windows version you have.

In the log, personal data such as your user name, computer name, folders and
addresses is replaced by [tokens](debugging.md#tokens-in-the-logs). The filter can
miss an unusual case, so give the log a quick look before you post it. The log also holds
your settings, facts about your PC such as the graphics card and its clocks, and once a
minute what other programs took of the graphics card, with the name of the one that took
most. Do not attach these files, because nothing removes personal data from them:

- crash dumps made by Windows (`.dmp`);
- `stall-screen.png`, a picture of the game when it stalled;
- your saves;
- `enginehook-settings.txt` and `enginehook-settings.ini`;
- `enginehook.toml`, which holds your folders.

[Debugging](debugging.md) explains how to read a log.
