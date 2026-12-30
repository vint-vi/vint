# Shaders

A shader is a small program that runs on the graphics card. The game contains its
shaders already compiled for the console's GPU (AMD RDNA2, instruction set
GFX10). A PC driver does not accept them, so EngineHook translates each one once
to DXIL, the format of Direct3D 12. The driver then compiles the DXIL for the
card in the PC.

The translator is a **decompiler**. It does not turn one instruction into another. It
first finds out what the program means, and only then writes it for the PC:

| Step | What goes in | What comes out |
|---|---|---|
| read | registers, jumps, masks of running lanes, reads at raw addresses | values with a type, `if`, loops, returns, named resources and fields |
| improve | the clean program | the same program with less to do: a question or a read stands once, reads side by side are one, tests that can never matter are gone |
| write | the clean program and the facts of the card | DXIL in the form that suits the card and its driver |

Why it is done this way:

- **Every step can be checked.** A clean program has rules: a value has one definition, a
  read has a type and a place, the order of effects is the order of the lines. They are
  checked behind the reading and again before the DXIL is written, in every build. A
  program that breaks one is refused by name.
- **The result can be compared.** A test tool of ours runs the console's code and the
  clean program on the same made-up inputs, on the processor, and compares every value
  they store. It cannot judge how a texture is filtered, or two groups of threads that race.
- **A general rule helps every shader.** What only a single program needs is kept apart, in
  `enginehook-shader-tuning`: a few corrections without which a program is wrong on a PC,
  and a few tunings. A change there redoes those programs alone.
- **Cards differ in one place.** The console runs many compute programs in waves of 64
  threads. On a card with waves of 32, 754 of them need another form: some are small enough
  for one wave, some never ask their wave anything, and in the others each lane does the
  work of two.
- **Saving is a choice.** The passes that only make a program cheaper have names, and
  `[shaders.savings]` in `enginehook.toml` turns each on or off. That helps to find out
  whether a driver does badly with one of them.

This page explains the translator. [Architecture](../architecture.md) has the rest of
the program.

## Ids

The same shader has several names, depending on where you meet it.

- **Stage id** (telemetry): FNV-1a 64 of the console container
  bytes. The GPU telemetry names a program `Vertex:<id>+Pixel:<id>`,
  `Mesh:<id>+Pixel:<id>` or `Compute:<id>`
  (`enginehook-d3d12/src/console/device/pipeline_probe.rs` `stage_id`).
- **Source key** (replacements): BLAKE3 of the container and the pixel form asked for.
- **Stage key** (stage store): the source key and what the translator is told of the
  card and of the screen effects left out. Both are in
  `enginehook-d3d12/src/pipeline/stage/stage_key.rs`.
- Related projects use the first 16 hex digits of BLAKE3 of the container.
- Names: the title's `shaders.rpf` records carry `effect:ENTRY_<hash>_Wrapped`
  names.

## From the game to the driver

```
console container ──► read ──► improve ──► tune ──► write ──► DXIL
   (title stream)     enginehook-decompiler   enginehook-shader-tuning
        │
        ▼
 stage store (memory → disk pack) ──► replacement table ──► root signature ──► PSO create
 enginehook-d3d12/src/pipeline/       pipeline/stage/replace.rs     derived_root.rs     create.rs
 stages.rs, stage_store.rs, precompile.rs
```

1. **Container.** The PSO create (or the boot precompile) receives the title's stage
   bytes. `pipeline/stage/translator.rs` hands them to the decompiler with the facts of the
   card and what the create asks of the stage.
2. **Read.** Console code becomes a clean program: values, `if`, loops, resources.
3. **Improve and tune.** Passes over the clean program; then the corrections and
   tunings of single programs, which are not the decompiler's.
4. **Write.** The clean program becomes DXIL for the card's driver.
5. **Stage store.** `enginehook-d3d12/src/pipeline/stage/stages.rs` keeps one
   translation per distinct console program: a process map, then pack files on disk
   (`pipeline/stage/stage_store.rs`, `p2/` in the cache). Each set is named after
   the translator's fingerprint, so a translator change retranslates every
   stage once. `pipeline/prepare/precompile.rs` translates every shipped stage in
   the first window, before the title starts.
6. **Replacements.** `enginehook-d3d12/replacements/<source key>.<stage>.hlsl`
   are hand-written PC HLSL for single stages. `build.rs` compiles them with
   a pinned DXC and embeds the table; `pipeline/stage/replace.rs` resolves a stage
   against it at the create. There is none now: what a title program needs or
   gains is a row of `enginehook-shader-tuning`.
7. **Root signature and PSO.** `pipeline/make/derived_root.rs` derives the host
   root signature from the title's once at its create (title parameters in
   order, host-read parameters appended; `table_cbv_param.rs`,
   `root_layout.rs`). `pipeline/make/create.rs` creates the PSO. The compiled code is kept
   by the graphics driver in its own cache; `pipelines/` in ours only says what is
   prepared (`pipeline/prepare/marks.rs`).
