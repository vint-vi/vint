# Mods

How a player uses mods with EngineHook, and how an author makes one. The
rules are the crate `enginehook-mods`; the one hook that hands the title a
mod's data file is `crates/enginehook-adapter/src/mod_files/`.

## What works today

| Part | State |
|---|---|
| The mods folder: reading, order, switches, conflicts, zip, log, report | built |
| `enginehook --check-mod <folder or zip>` for authors | built |
| Start once without mods (`--no-mods`), mods held off after a bad start | built |
| Data files replaced in the running game (`data/`) | built, not yet proven in a run |
| Texture packages and other whole files (`files/`) | studied, not built |
| Streamed models, textures, maps, sounds (`stream/`) | not built |
| Programs (DLL, ASI, scripts for a script host) | not loaded |

A good mod with none of the kinds that are built is read, listed and named in
the log as `not_used_yet`: the game runs as without it.

## For players

1. Open the data folder (the launcher shows where it is) and make a folder
   `mods` in it. It is never the game's folder: EngineHook does not write,
   rename or remove one file of the game, with or without mods.
2. Put each mod there as it came: **one folder or one zip per mod**.
3. Start the game. The log says which mods are in use and which are left out,
   each with the reason in a plain sentence.

- **Order**: a file that two mods carry is taken from the one that comes
  later. Without a list, mods go by folder name; `mods/load_order.json` gives
  another order. The launcher has no page for mods yet. The log names the winner
  and the loser of every shared file.
- **Off**: add `.disabled` to the mod's folder name.
- **One start without mods**: `enginehook --no-mods`. Nothing in the folder
  changes.
- **After a game that did not end in order** (a stop or a crash) with mods in
  use, the next start keeps every mod off and says so in the log. To turn them
  on again, delete the file `held-off` in `mods/.enginehook/`. No mod is blamed
  by guessing.
- **Removing a mod** is deleting its folder or zip. The game's files were
  never changed, so there is nothing to restore.
- Mods are for single-player. EngineHook has no online play.

`mods/.enginehook/` is the program's own: unpacked zips, the last report
(`report.json`), the notes about the last start. It can be deleted at any time.

## For authors

A mod is a folder. It needs no manifest: the folder's name is the mod.

```
my-mod/
  mod.json                               optional
  data/common/data/example/values.xml    -> the title's common:/data/example/values.xml
  files/<path under the game folder>     a whole file of the game folder
  stream/<name>.<ext>                    streamed content in the title's own format
```

Three layouts that authors already use are read as they are:

- `data/ stream/ files/` with or without `mod.json` (the `openrage-mod/1`
  standard);
- the title's mount names at the top: `common/ platform/ update/ g/` and
  `stream/`;
- `loose/<name>/...`.

A zip may hold the mod's folder, or one more folder around it (also an outer
`mods/`): that is stepped over.

### `mod.json`

Every field is optional. The form is the community's `openrage-mod/1`; other
keys are kept and ignored.

```json
{
  "schema": "openrage-mod/1",
  "id": "example-values",
  "name": "Example Values",
  "version": "1.0.0",
  "author": "example-author",
  "description": "Changes two made-up values.",
  "requires": [],
  "conflicts": [],
  "load_after": [],
  "load_before": [],
  "enginehook": { "min_version": "3.1" }
}
```

- `targets` (title, platform, builds): a mod that names builds is left out on
  another build, by name. Leave it out for content that does not depend on the
  build.
- `requires`, `conflicts`, `load_after`, `load_before` name other mods by `id`.
- `enginehook.min_version` is the only key of ours.

### What is never taken

- Programs: `.dll`, `.asi`, `.exe`, scripts for a script host. They are named
  and left out; the mod's content files are still used.
- Changes to the game's archives on disk (`.rpf` files, `patch/` folders).
- A path that leaves the mod's folder, a link, a name longer than 250 bytes.
- A zip that is encrypted, split, larger than 16 GiB unpacked, with more than
  65,536 entries, or that grows more than 200 times.

### Checking a mod

```
enginehook --check-mod my-mod
enginehook --check-mod my-mod.zip
```

It reads the mod as the game start would, alone, and prints what it found:
the layout, each file that is not taken and why, and whether the mod would be
used. It writes nothing. The exit code is 0 for a mod that would be used.

### Making the files

EngineHook carries no game content, no archive key and no reader of the
game's archives, and gives out none. A mod's files are made with the tools
authors already use on their own copy of the game. What a mod carries is the
file as the title reads it by name: plain, not packed into an archive.

An example with made-up content is in `docs/examples/mods/example-values/`.

### Data files

`data/<mount>/<path>` is the title's `<mount>:/<path>`: `common`, `platform`
and the other names the title mounts. The title asks its sources for a file
from the last mounted to the first, and a mod's folder is put last, so the
mod's file is the one it reads.

- The file must lie in the mod under the name the game opens (`mod.json`
  cannot give it another name for this kind).
- Names are matched without regard to case for the letters A to Z only.
- With the mod's folder the path may be 255 bytes at most; a shorter folder
  name helps.
- A file that is a packed resource or an archive of the game is not a data
  file and is left out by name.
- A reader of the title that does not look its file up by name never sees a
  mod's file. At the end of a game the log lists, for each mod, the files the
  title asked for and those it never asked for: the second list is how an
  author sees that a file is not reached this way.

## The log

```
mods: 1 in use of 3 found
mods: use 1 id="example-values" version="1.0.0" folder="example-values" data=1 files=0 stream=0 bytes=120
mods: skip id="old-pack" folder="old-pack.disabled" status=parked
mods: shared data/common/data/example/values.xml winner="b" over="a"
```

With data files in use the log goes on with `mods: mounted` for each mount
name, `mods: served` for a file the title took, and at the end `mods: run`,
`mods: asked for` and `mods: never asked for` for each mod.

The same is in `mods/.enginehook/report.json` (`openrage-loader-report/1`).
The texts a player reads are in one file, `crates/enginehook-mods/src/texts.rs`,
each with a fixed name, so that they can be translated.
