# Reading a log

For anyone who wants to understand a stop or report one. A **seam** is a place
where EngineHook takes over a decision of the game's engine
([Architecture](architecture.md) explains this).

## What to look for

The program prints the path of its log at the start, on the line `Log:`. The ten
newest logs of the game (`enginehook-play-`) are kept, and the ten newest of the
preparations before it (`enginehook-prepare-`), each in a file of its own.

1. **Look for the first `STRICT STOP`.** EngineHook writes this line when it stops
   on purpose. `seam=` says which part stopped and `refusal=` gives the reason.
   Lines after the first one are often consequences.
2. **If the graphics card hung or was reset,** the stop has lines with
   `gpu-trail`. They name the last graphics work that the card had started and not
   finished. Always include them in a report.
3. **Without a `STRICT STOP`, look for a panic or a crash report** near the end of the
   log.
4. **Without either, the game may have hung.** Some known stops, such as
   `present-stalled`, mean that no picture was shown for a long time. While the
   first window prepares the game's files, the line `[hang] preparing` above the
   stop names the stage and the archive.

For slow or wrong graphics work, a profiler can show the names of the game's passes:
[GPU events](gpu-events.md).

A log says what failed. It does not always say why, and a counter alone never
does.

A file that the game asked for and did not get is named in an `[io]` line:
`title file not opened path="<game>/x64/a.rpf" error=2 call="CreateFileW"`.
`error` is the Windows error code; the C file functions give `errno` instead.
There is one line for each path and call, and at most 1024 of them; then one
line says that further paths are not listed. A question about a file (its
attributes) answered with "not found" is an `INFO` line, `title file not
found`, because a program asks this about files that need not exist. Every
other failure is a `WARN`, including a failed open of a missing file. Not
listed: folder searches (`FindFirstFile`), deleting, moving and copying, and
names that the game looks up inside an archive.

The line `a thread waited for the disk` names a thread that stood still for 50 ms or more
until a load was done: `ms`, the thread's name, the place in the code that needed the content (`by`),
and how many there were so far with their sum. The first 64 are all said, then one in 64. Behind a long frame
it is the cause when the thread is one the game draws with. The waits the game makes itself, for its own
loads, are not in it.

The game's folder is never written. A call of the game that would create, change,
rename or delete a file there gets "access denied" and the line `title write into
the game's folder refused`. The guard stands on the calls the game and its libraries
import (`crates/enginehook-hle/src/modules/files.rs`).

Personal data in a log is replaced by [tokens](#tokens-in-the-logs). The filter
can miss an unusual case, so give the log a quick look before you post it. Crash
dumps made by Windows, `stall-screen.png`, saves, the `enginehook-settings` files
and `enginehook.toml` are not cleaned: do not attach them.

[Getting started](getting-started.md#5-when-it-stops) says where to send a report
and what to include.

## Frame log on a key (every build)

For developers and testers. **F6** in the game starts a recording and the same key
ends it. While it runs the screen says `Recording frames` with the time; at the end it
names the file, for ten seconds. The file is `enginehook-frames-<time>.csv` in the
logs folder, beside the game's log (the `Log:` line names the folder). The twenty
newest are kept.

- **The key** is `frame_log_key` in `enginehook-settings.ini`: `F1` to `F6`, `F12` or
  `off`, read at the start. The game no longer gets the key named there. F6 is never
  a key of the keys file.
- **A row for each presented frame.** `time_s` and `frame_ms` are measured at the
  present. `gpu_wait_ms`, `gpu_busy`, `over_vram_budget` and `driver_compile` are the
  marks of the late frames' line in the log, for this
  frame. `in_play` is 0 on a loading screen. The video memory, the pipelines in the
  driver and the disk waits are read when the row is written, at most 0.1 s after the
  frame; the last six columns are the input's age at the present, the cap's hold, the
  `Present` call and what Windows says was shown,
  empty where not known; the file's head says what each column is. The graphics card's own time for a
  frame is not there: only a telemetry build measures it.
- **The head** names the build, the picture, the frame cap, the graphics card, the
  driver, Windows and the quality settings, in the words of a benchmark result. No
  name of a person, PC or folder is in the file, so it can be sent on.
- **The last lines** give the average, the 1 % and 0.1 % low, the 99th percentile and
  the worst frame over the frames in play, counted by the benchmark's own code, and
  the five slowest frames with their `time_s`.
- **Lines that start with `#`** are the head, the last lines and notes; a reader has
  to skip them (`pandas.read_csv(file, comment="#")`). The format was not tried with
  the readers of other programs.
- **Limits.** A recording ends by itself after 30 minutes or 360,000 frames and says
  so in its last lines. Press the key again for the next one.
- **A stop or a crash** keeps the rows written until then, up to 0.1 s before it, and
  the file then has no last lines. Closing the game ends the recording properly.
- **Cost.** While a recording runs Windows is asked after each present what it has shown;
  nothing else is measured or noted differently: the rows come from the ring every build notes its frames in, read by a thread of its own
  ten times a second. The present thread only draws the sign.

## Tokens in the logs

Everything the program writes as text passes one filter
(`enginehook_contract::privacy`), which prepares a log for a public report. It can
miss an unusual case: give the log a quick look before you post it. It is always
on: no setting, environment variable or build feature turns it off. Personal values are replaced by the tokens below, always spelled
like this. After a folder token the path goes on with `/`, whatever slashes the
text had, so the same error on two computers gives the same line
(`<game>/x64/a.rpf`).

| Token | Stands for |
| --- | --- |
| `<data>` | the data folder: `data` beside the program, or the place chosen instead |
| `<cache>` | the cache folder, wherever it is (by default `cache` in `<data>`) |
| `<saves>` | the saves folder, wherever it is (by default `saves` in `<data>`) |
| `<game>` | the game's folder |
| `<exe>` | the program's folder, when it is not `<game>` |
| `<windows>` | the Windows folder |
| `<user>` | a user profile folder, or the user's name |
| `<path>` | any other folder; its name and the folders below it are left out |
| `<pc>` | this computer's name or domain |
| `<host>` | the name of another computer |
| `<ip>` | an IP address (not loopback) |
| `<mac>` | a MAC address |
| `<mail>` | an e-mail address |
| `<id>` | a Windows account id or an Xbox user id |
| `<device>` | the system's name of an attached device (it holds serial numbers) |
| `<arg>` | the value of a command-line argument |

- Below `<user>` and `<path>` only the file name stays, except under `AppData`
  and in a source tree (`<path>/crates/...`).
- A name is replaced as a whole word, in any case. A user or computer name that
  is an ordinary word (`game`), a number or one or two letters is replaced only
  where the text says it is a name: a profile folder, `user=`, `name@`. The list
  is `privacy/words.rs`.
- A four-part number that could be an address is shown as `<ip>` unless
  `version` stands right before it. Write versions as `version=1.2.3.4`.
- New code writes with `tracing`/`elog!`, `println!`/`eprintln!` (the product
  crates use the filtered ones), or `privacy::write_file`/`privacy::Lines` for a
  text report. The test `privacy_sinks` lists every other writer with the reason
  it needs no filter, and fails on a new one.
- Not text, so not filtered: `stall-screen.png` (the game's picture at a stall).
- The settings files (`enginehook-settings.txt`, `enginehook.toml`) hold the real
  folders, because the program reads them back. Do not attach them.
