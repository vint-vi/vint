# Architecture

This page explains how EngineHook is built and which rules new code follows. It
is for people who want to read or change the code. To only run the game, see
[Getting started](getting-started.md).


## Terms

| Term | Meaning |
|---|---|
| **title** | the game: its own program, `game_scarlett_master.exe` |
| **engine** | RAGE, the engine inside the title |
| **seam** | one point in the engine where EngineHook replaces a decision, for example "create this texture" |
| **site** | the exact place of a seam in the title's program: a position, the instruction bytes expected there and their hash |
| **RVA** | a position in a program, counted from where the program is loaded |
| **plan** | a plain description of what to create: kind, size, format, purpose |
| **`ResourceBook`**, book | the one table that owns every graphics resource |
| **refusal** | a named "no": the request is not handled, and the name says why |
| **strict stop** | what a refusal leads to: a `STRICT STOP` line in the log, then the program ends |
| **contract** | the written facts behind a seam: what it replaces, the evidence, and how the resource is made and released |
| **HLE** | "high-level emulation": the inherited layer that answers the console's system calls in software. Still used for sound, input and saves |
| **UMA** | the console's unified memory, shared by processor and graphics card |

Direct3D terms such as heap, fence, descriptor and pipeline state object (PSO)
have their usual meaning.

## 1. Goal

The title should run as a PC game would. A buffer is a D3D12 buffer in the heap
that a PC renderer would choose. A texture is a D3D12 texture. CPU memory is
Windows memory. The engine keeps its renderer, scene, draw lists, materials,
shaders, allocators and scheduling. Only the platform work below them changes.

A layer that recreates the console's memory is therefore excluded: one address
space for CPU and GPU, pages mapped in and out, mirrors, and repeated copies of
unchanged data. [Section 11](#11-forbidden-shapes) has the list.

The aim is a game that runs well on every PC it supports: the right picture, no
hang, no stutter, no waste of time or memory. Each change is also judged by what it costs
per frame.

## 2. Layering

```
RAGE engine
   |  calls, records, function tables
   v
seam            crates/enginehook-seam
   |  checks and patches the sites
   v
adapter         crates/enginehook-adapter
   |  reads the engine's record once and turns it into a plan
   v
contract        crates/enginehook-contract
   |  the plan types: data only
   v
core            crates/enginehook-core
   |  the ResourceBook
   v
backend         crates/enginehook-d3d12
   |  D3D12, DXGI and Win32 calls
   v
Windows and the graphics driver
```

The console interface, `crates/enginehook-d3d12/src/console`, stands beside this
path ([section 8](#8-the-console-abi-layer)).

| Layer | Does | Must not |
|---|---|---|
| seam | Finds code through the site table, checks it, patches it, and lets the engine's own code run around the patch. | Know what a resource is, or choose between two paths. |
| adapter | The only code that reads engine records. Returns a plan or a refusal, and writes the results back for the engine. | Pass an engine address or record further down. |
| contract | Describes resources, descriptors and refusals. | Contain title addresses or call the operating system. |
| core | Owns the entries: keys, state, fences, delayed destruction. | Create something during a lookup, or know a title layout. |
| backend | Creates and drives the D3D12 objects. | Read an engine record. |
| console interface | Maps the console's function tables onto D3D12 calls. | Record, replay, watch memory or keep a copy of state. |

In short: the seam learns the facts, the plan carries them, the backend carries
out the plan. A new case is a new kind of plan or a new table row, not a special
check in the backend.

Other crates: `enginehook-decompiler` (shader translation), `enginehook-shader-tuning`
(what single shaders need on a PC, and what a few gain when they are written otherwise),
`enginehook-cache` (disk caches), `enginehook-loader` and `enginehook-pe` (loading the title's program),
`enginehook-hle` (the inherited system layer), `enginehook-saves` (the saves on the
disk: the store, copies and restore, import, the phone's photos; the system layer's
game save provider and the `saves` command call it), `enginehook-pads` (the PC's pads:
found, read and written to, by family; it knows nothing of the title),
`enginehook-host` (settings and logs), `enginehook-keys` (keyboard and mouse in place of
the title's pad: which key does what, and the keys file), `enginehook-settings` (the F10 menu),
`enginehook-text` (its words, one file a language), `enginehook-formats` (file
formats), `enginehook-game` (title data), `enginehook-simd`,
`enginehook-telemetry` (measurement) and `enginehook-test-card` (the only way a
test may open the graphics card). The program is `apps/enginehook`.

## 3. Seams

Choose the engine decision that knows both the object and its purpose: above the
system call, below the renderer's algorithms. Prefer a narrow call site, and
leave the title's own logic around it alone.

### The site table

Sites are data, in `crates/enginehook-adapter/sites/<seam>.toml`, compiled into
the program. Each row has the RVA, the whole instruction bytes and their BLAKE3
hash. The table also names the one title image it was made for. Handlers contain
no addresses.

Before anything is written, the image and the bytes are checked. A mismatch is a
refusal and a stop. The title never runs partly hooked. No file or environment
variable can replace a table.

### The hook contract

1. **Handle or refuse.** A request gets a native result, or a named refusal and
   a stop. The engine's original code is never run as a replacement for a request
   that EngineHook could not handle.
2. **Book, then publish.** The `ResourceBook` entry exists before the engine can
   see the object.
3. **Write back what the engine reads.** The addresses, layout and descriptors
   are in place before the pointer is published.
4. **Read facts at the decision.** Kind, format, size and use come from the
   engine fields at that point. They are not guessed from bytes, sizes or
   callers. If a fact is missing, the seam is in the wrong place.

A seam may replace only part of a function while the engine runs the rest. That
is not a fallback: the engine is doing its own work.

Each seam has a contract. It lists the evidence for the decision,
the fields read, the allocation, completion, release and failure. An unknown
line means that the seam still needs research, not code.

## 4. The purpose model

The adapter decides the purpose of a resource once, when the engine creates it.
The purpose chooses the memory:

| Purpose | Used for | Memory |
|---|---|---|
| `GpuOnly` | textures, render targets, most vertex and index buffers | default heap (video memory); content arrives by upload |
| `Upload` | data the CPU writes and the GPU reads | GPU upload heap: video memory that the CPU writes directly. It needs Resizable BAR |
| `Readback` | data the GPU writes and the CPU reads | readback heap |
| `CpuOnly` | data that is proven to have no GPU reader | normal memory, no D3D12 object |

The types are in `crates/enginehook-contract/src/plan.rs`. Rules:

- A plan has no address in it, of the engine or of ours.
- Each combination of engine fields has a table row with its evidence. An unknown
  combination is refused. There is no default row.
- What the engine gets back (resource pointer, GPU address, CPU pointer) is a
  separate value, `Published`.
- The console's texture layout is converted once, on import. After that a texture
  is an ordinary D3D12 texture.

Buffers are placed in shared heaps by one allocator; large ones get a heap of
their own.

## 5. Content: copied once, asynchronously

Three facts are kept apart:

1. **Allocated**: the object exists and is booked.
2. **Written**: something has put data into it.
3. **Ready**: the GPU has finished that work, proven by a fence.

An upload returns a fence value and does not wait for the GPU. Copies are
recorded in batches and submitted before the engine work that needs them. The CPU
waits only when the staging memory is full; that wait has a limit, and passing it
is a named stop.

In Full, DirectStorage reads converted textures and models into video memory and
decompresses them on the GPU. Selective can also inflate CPU reads from the archives.
Textures
and buffers have a queue each. An upload that touches content still being loaded is kept
on the CPU until the load is proven done, so no engine queue waits for the disk.

VINT, 2026-12-31. Direct loads CPU data and geometry from the original files.
Preparation records the title image, source identities and acceleration structure
facts. Launch verifies this stamp, checks the stored payloads and holds the
archives read-only. For each request it checks identity and range before reading.
CPU jobs inflate into the named CPU span. A geometry destination is a token.
DirectStorage reads the archive and asks the bounded worker pool to inflate into
its staging buffer. The existing completion fence and batch status still own
readiness. A bad size or stream fails by name. No converted geometry is opened
on this path. A pending poll affects decode priority only.

For Direct textures, the title's staging addresses are offsets only. A held
level returns its current proof without a read. Otherwise a request ID refers
to a validated recipe retained through copy completion or retry. Independent
DirectStorage memory queues carry the zlib and BCPack results. Below-normal
workers read into bounded scratch and detile into the requested D3D12 layout.
A texture can depend on both queues. The book checks both clocks and the
geometry clock independently. All levels named by the view must be ready.
Direct never opens the converted texture payload.

Content the engine drops stays in video memory for its next ask, up to 1 GiB, and the
oldest goes first. The engine's own memory check does not count it as used.

A missing source is never replaced by zeros. Completion is never reported early.
If a wait does not end, the cause is above it; making the wait time out is not a
fix.

## 6. The ResourceBook and lifetimes

The `ResourceBook` (`crates/enginehook-core/src/resources/`) is the only owner of
graphics resources. There is no second table, no creation during a lookup and no
stand-in object.

```
create -> publish -> upload or load -> ready -> release -> collect
```

- **Create** makes the object, books it and then returns what the engine needs.
  If it fails, nothing is booked or published.
- **Keys** hold an index and a generation. A key of a freed entry is refused,
  even if its slot is in use again.
- **Ready** is a comparison with the completed fence value.
- **Release** marks the entry and notes the last work that can use it, on the
  upload queues and on each engine queue. **Collect** destroys it when all of them
  have passed that point.
- The book holds its own reference to the D3D12 object, so the engine cannot free
  it too early.

## Caches

The caches are in the folder `enginehook` inside the cache folder. Each kind has
its own folder:

| Folder | Content |
|---|---|
| `assets` | streamed textures, converted to the PC layout and compressed with GDeflate |
| `pieces` | parts of the game archives, models among them, converted for fast loading |
| `direct` | archive identities and prebuilt acceleration structure facts for Direct |
| `p2` | translated shaders (DXIL), the pipelines that the game asked for and those it drew with |
| `pipelines` | what says that the pipelines are prepared, per card, driver and build. The compiled code itself is in the graphics driver's own cache |

In Full and Selective, `assets` and `pieces` are filled before play, by the first start or by
`enginehook prewarm`. Each has one data file and one sorted manifest, which is
loaded at start and searched in memory. An interrupted conversion continues from
its last checkpoint. The shaders in `p2` are in numbered pack files with an index and a
journal, so a torn write at the end does not damage earlier entries.

Rules:

- `cache.toml` names what produced a cache. Another producer gets its own folder
  (`<kind>-<16 hex digits>`) and deletes nothing. Old folders go only after a
  complete new fill.
- Entries are found by the identity of the request, never by scanning content.
- An entry that fails its checksum is not used.
- During play, one background thread per cache writes. The frame only reads.

## 7. CPU memory the engine allocates

The engine keeps its own allocators. EngineHook provides the memory under them
with normal Windows calls at the engine's own allocation points. Large pages are
not used, because they need a special user right. This memory has no GPU use, so
it is not in the `ResourceBook`.

The engine builds its small per-frame data in one fixed area of normal memory
that the GPU reads. This is what PC games do with such data. EngineHook makes
that area as one D3D12 heap of cached system memory, maps it once and gives the
engine its address, instead of copying the data each frame. The heap is booked
once like every other resource. Every
other request of this kind is refused.

## 8. The console ABI layer

The engine does not hold a normal `ID3D12Device`. It calls objects with the
console's function tables. `crates/enginehook-d3d12/src/console` provides these
objects: device, queue, command list, command allocator and fence.

- A call reads its console structure once and then uses native D3D12.
- A call that would need memory of earlier calls, or a search by address, points
  to a missing seam higher up.
- A call that is not ported stops by name. It never reports success for work
  that was not done.
- The engine receives real `ID3D12Resource` pointers.

## 9. Descriptors

A descriptor tells the GPU where a resource is and how to read it. The engine
keeps its own records in the console format. EngineHook does not read them back
to translate them. It creates the D3D12 descriptors from the engine's inputs, at
the points where the engine creates a view or fills a table.

## 10. Failure, measurement and gates

### Failure

An unknown or invalid request ends in a refusal and a strict stop, with the seam,
the reason and the values. There is no fallback, no stand-in, no setting that
chooses another path, and no timeout that hides a missing result. A stop is
unfinished work: fix the cause and check similar cases.

### Measurement

`crates/enginehook-telemetry` counts and times. It is compiled out by default.
There are three levels:

- **`telemetry`** measures per frame, per command list and per engine pass: frame
  rate, CPU and GPU time, memory, locks and threads.
- **`telemetry-memory`** also walks the program's memory to show who holds it.
  Each walk stalls a frame.
- **`telemetry-full`** adds figures per draw, per bind and per program. It costs
  GPU time of its own, so do not take frame times from it.

Code that runs more than about ten thousand times a second uses `count_hot!` and
`sampled!`, which only the full level contains. Messages on such paths use
`once!` or `every!`. No timestamp is placed between two draws, because on AMD
cards this makes the second draw wait for the first.

A counter shows a number. It does not prove that a path is correct, and it never
chooses a path.

### Gates

Run from the repository root:

- `python tools/check_legacy.py` looks for the forbidden shapes below;
- `python tools/check_card.py` refuses test code that could open the graphics card;
- `python tools/check_private.py` looks for local paths and personal data.

The pre-commit hook runs these three. They look at words, so passing them does not
replace a review. A `.rs` file may not grow past 1200 lines.

## 11. Forbidden shapes

These are signs that the console's memory system is coming back. New code does
not use them:

- page pools, page tables, page-in, memory windows, scatter or alias tables;
- mirrors, shadows, twins, write-watch, rings over the title's memory;
- a D3D12 heap or placed resource over title memory, except the one area in
  [section 7](#7-cpu-memory-the-engine-allocates);
- a plan with an engine address, record word or pool number in it;
- a lookup of a resource's owner by scanning its content;
- running the original code after a failed request, or a setting that chooses
  between two paths;
- a wait that passes because it was reset or timed out.

Normal PC mechanisms are fine, even when they look similar: a staging ring for
uploads, a CPU descriptor heap copied into the visible one, small copies of
per-frame constants.
