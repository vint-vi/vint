# GPU events: the names a profiler shows

EngineHook can name the GPU work it records, so that Radeon GPU Profiler (RGP),
PIX or RenderDoc show which pass each draw, dispatch, copy and barrier belongs
to. Code: `crates/enginehook-d3d12/src/measure/gpu_events.rs`.

## Turning them on

Off by default. Either one is enough, before the start:

- in `enginehook.toml`: `[diagnostics]` and `gpu_events = true`;
- on Windows, for one program and without its settings file:
  `d3dconfig device force-driver-retail-annotations=on`. EngineHook reads the
  mode the device was made with.

The log says `GPU events on` and `to_driver=true` when the runtime and the driver
take them.

**Windows.** RGP needs a driver with annotation support (AMD: 26.20.12.02 or
newer, RX 7000 and later) and RGP 2.7 or newer. The Agility SDK we ship (1.621)
has the interface (1.620 is the first retail one).

**Linux.** The layer passes names on only with `VKD3D_CONFIG=debug_utils`, and
the driver writes them only while it records a trace (`MESA_VK_TRACE=rgp`).

## What has a name

Blue, the title's:

- **Draw list**: the title's draw list that was being recorded when the native
  list got its first command. One without a known
  name goes by its number.
- **Pass**: from one marker of the title to the next. The title marks where a
  pass begins and never where it ends, so passes are flat inside their draw list,
  and the last one of a list lasts to the list's end. A marker without a known
  name goes by its value.
- **Acceleration structure builds**: a run of them, up to the next pipeline bind.

Each native list opens and closes its own events. Where our layer cuts a list at
a wait, the events close, open again in the next list, and the point is marked.

Not named: single draws (their shader pair), and queues' own work.

## Encoding

`BeginEvent`, `EndEvent` and `SetMarker` of the command list, with the event blob
of Microsoft's PixEvents (MIT), metadata 2 (`WINPIX_EVENT_PIX3BLOB_VERSION`,
`include/PIXEventsLegacy.h`). It is the one its header sends to D3D12 on Windows by
default, and the one vkd3d-proton reads. The newer metadata of the same header is
refused there. No library is shipped or loaded: the words are made here, once per
name.

| word | content |
| --- | --- |
| 0 | event type at bit 10: 2 begin, 8 marker, both without arguments |
| 1 | colour, `0xffRRGGBB` |
| 2 | string information: chunks of 8 bytes, ANSI |
| 3… | the text, ended and filled with zeros |

Queue events are not used: vkd3d-proton does not implement them and writes a log
line for each.

## Cost

Off, no call is made. One flag is read where a native list gets its first command,
at a marker, at a bind after one, and at the start of a run of builds.

On, D3D12 calls the driver for each event and keeps a copy of its data until the
allocator is reset, with or without a tool attached. That is why the names are not
always on.

Events change neither what is recorded, nor its order, nor any barrier. They are no
command of a list: a list with events only cannot exist, because the first command
is what opens them.

## Sources

- D3D12 PIX markers: <https://microsoft.github.io/DirectX-Specs/d3d/D3D12PIXMarkers.html>
- PixEvents: <https://github.com/microsoft/PixEvents>
- RGP, user markers: <https://gpuopen.com/manuals/rgp_manual/user_debug_markers/>
- Agility SDK 1.620 on AMD: <https://gpuopen.com/learn/amd-directx12-agility-sdk-october-2026/>
- vkd3d-proton, `libs/vkd3d/command.c` (`decode_pix_blob`): <https://github.com/HansKristian-Work/vkd3d-proton>
- RADV, `src/amd/vulkan/layers/radv_sqtt_layer.c`: <https://gitlab.freedesktop.org/mesa/mesa>
