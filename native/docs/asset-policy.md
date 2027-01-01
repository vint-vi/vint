# Asset policy

This repository contains source code and the data tables it needs, and no
prebuilt program. It does not contain the title, its files or its assets.

## Not in the tree

- game executables, packages, archives or any extracted content;
- textures, models, audio, video, fonts, shaders or metadata taken from the
  title, in any converted form;
- save data, profiles, screenshots or captures from a running title;
- generated caches: translated shader containers, pipeline libraries, prepared
  images, dumps;
- logs, timelines, traces and reports from a run;
- keys, tokens, certificates or account data of any kind.

## The `.enginehook-root` marker

The workspace root contains a file named `.enginehook-root`. Tools that write
anything derived from the title refuse to write below a directory that holds
this marker: caches, converted assets, prepared images and logs that carry game
data belong **outside** the source tree, in the data folder.

That is why the program refuses a data folder inside the checkout or a build
folder. It is `data/` beside the program, `EngineHook-play/data` for a build in
`target/`, or the folder named by `data_dir` or `ENGINEHOOK_HOME`.

## The site table

The files `crates/enginehook-adapter/sites/<seam>.toml` describe the places in the
title's program that EngineHook replaces. A row holds a position, the few
instruction bytes expected there and their hash. `[image]` holds the size and the
hashes of the one program file that was measured. None of this is the program: it
lets EngineHook recognise your own copy. Another version of the program does not
match, and is refused by name.

Two tables, `script-fix-rows.toml` and `script-time-rows.toml`, do the same for the
game's scripts: a row holds the script's hash, the place, the few bytes expected there
and the bytes that replace them in memory.

## The list of pipelines

A release may bring `pipelines.list`, the pipelines our own runs of the game asked
for. It holds hashes of the
title's shaders, never a shader or a part of one, the graphics states as D3D12
numbers, and the parameters of EngineHook's own root signatures. It names the
title's executable by the hash this repository already holds. The tool that makes
it refuses by name what it does not know to be so, and leaves out everything about
the PC the runs were made on. VINT keeps the merged list at `native/pipelines.list`.

## Tests and fixtures

Fixtures are written by hand or generated: byte patterns, arrays and temporary
directories. No file of the title is shipped as a sample. Where a test needs a
shape from the title, it holds the values that describe it: a record, a size, a
few instruction bytes, a list of numbers.
