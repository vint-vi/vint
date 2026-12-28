//! Checkerboard shadow masks. One live 8x8 tile per dispatch keeps atomic
//! allocation order deterministic. Compare the raw counters and append lists
//! as well as both pixel masks and the tile indirection texture.
use super::{replay::Surface, resolved};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::PathBuf};
use vint_shader::emit::{ConstantView, ResolvedWord};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

type Texel = [u32; 4];
const POISON: Texel = [0xc0a0_0000; 4];
const SIDE: usize = 32;
const PIXELS: usize = SIDE * SIDE;
const VIEW: usize = 24;
const B: usize = 256;
const BIASES: usize = 512;
const PACKET: usize = 768;
const BLOCK: usize = 1024; // dwords per buffer view
const SHARED: usize = 606_783;
const LAST_BIAS: usize = 2_097_151;
const RAW: [usize; 14] = [
    0,
    7,
    22,
    24,
    27,
    31,
    42,
    174,
    178,
    B + 1,
    B + 3,
    B + 4,
    B + 16,
    B + 17,
];
const BITSET: usize = RAW.len() + 1;
const TEXTURES: [usize; 12] = [46, 54, 73, 94, 109, 110, 124, 125, 137, 146, 158, B + 5];
const SRV: usize = BITSET + 1;
const TILES: usize = SRV + TEXTURES.len();
const SHADOW: usize = TILES + 1;
const UAV: usize = SHADOW + 1;
const OUTPUTS: [usize; 6] = [B + 7, B + 8, B + 9, B + 12, B + 13, B + 14];
const BUFFER_BYTES: usize = 3 * BLOCK * 4;
const MASK_BYTES: usize = PIXELS * 16;
const ENTRY: usize = 2 * SIDE + 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Dark,
    Clear,
    Secondary,
    Point,
    Inverted,
    Packed,
    Inline,
    Capacity,
}

fn biased(slot: usize) -> bool {
    (RAW.contains(&slot) && !matches!(slot, 174 | 178) && slot < B + 16)
        || OUTPUTS[..3].contains(&slot)
}

fn layout() -> Vec<ResolvedWord> {
    let mut slots = Vec::from(RAW);
    slots.extend(TEXTURES);
    slots.extend(OUTPUTS);
    slots.extend([13, B + 6]);
    slots.sort_unstable();
    let mut index = 0;
    slots
        .into_iter()
        .map(|slot| {
            let word = ResolvedWord {
                index,
                slot: (slot / B) as u8,
                dword: ((slot % B) * 8) as u32,
                needs_bias: biased(slot),
            };
            index += 1 + u32::from(word.needs_bias);
            word
        })
        .collect()
}

fn descriptor(slot: usize) -> usize {
    1 + RAW.iter().position(|s| *s == slot).unwrap()
}

fn row(slot: usize) -> usize {
    let id = descriptor(slot);
    id * BLOCK + if biased(slot) { 1 + id % 3 } else { 0 }
}

fn floats(data: &mut [u32], at: usize, values: &[f32]) {
    for (out, value) in data[at..].iter_mut().zip(values) {
        *out = value.to_bits();
    }
}

impl Case {
    fn packed(self) -> bool {
        matches!(self, Self::Packed | Self::Inline)
    }

    fn inputs(self) -> Result<Vec<u32>> {
        let mut data = vec![0; (BITSET + 1) * BLOCK];
        for slot in RAW {
            let id = descriptor(slot);
            data[slot] = id as u32;
            data[BIASES + id] = (4 * (row(slot) % BLOCK)) as u32;
        }
        data[13] = BITSET as u32;
        for (i, slot) in TEXTURES.into_iter().enumerate() {
            data[slot] = (SRV + i) as u32;
        }
        data[B + 6] = TILES as u32;
        for (i, slot) in OUTPUTS.into_iter().enumerate() {
            data[slot] = (UAV + i) as u32;
        }
        data[BIASES + UAV + 1] = 8;
        data[BIASES + UAV + 2] = 12;
        if self == Self::Inline {
            for slot in [174, 178, B + 16, B + 17] {
                data[slot] = 0x8000_0000 | (row(slot) / 4) as u32;
            }
            // The control reads the last clamped bias before selection.
            data.resize(BIASES + LAST_BIAS + 1, 0);
            data[BIASES + LAST_BIAS] = 12;
        }

        let camera = row(B + 4);
        let extent = VIEW as f32;
        floats(
            &mut data,
            camera + 2,
            &[1., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1.],
        );
        floats(
            &mut data,
            camera + 17,
            &[extent, extent, 1. / extent, 1. / extent],
        );
        data[row(24) + 1520 / 4] = u32::from(self.packed());
        floats(&mut data, row(24) + 308 / 4, &[1.]);
        floats(&mut data, row(31), &[1., 0., 0., 0., 0., -1.]);
        floats(&mut data, row(174) + 20, &[0.5, 0.25, 0.125, 0.25]);
        for i in (BITSET * BLOCK..(BITSET + 1) * BLOCK).step_by(4) {
            data[i] = 0x5555_5555;
        }

        // Four mask slots per row. Light 2 starts at pixel (16, 8), so
        // group (1, 1) updates exactly atlas texel (3, 2). Threshold zero
        // asks for the append record even when no second samples are needed.
        let config = row(178);
        data[config + 20..][..4].copy_from_slice(&[
            4,
            if self == Self::Capacity { 0 } else { 16 },
            0,
            0,
        ]);
        data[config + 34] = u32::from(self.packed());
        data[config + 36] = 511;
        data[config + 40] = 511;
        data[config + 134..][..2].fill(SRV as u32);
        data[row(B + 3) + 4..][..2].copy_from_slice(&[16, 8]);

        // 512-byte point lights. Give the first a wide radius and an
        // enabled mask index. The second exercises the disabled 0x1ff ID.
        let light = row(27);
        floats(&mut data, light, &[0., 0., 3.5]);
        data[light + 3] = 0x1800;
        data[light + 4] = if matches!(self, Self::Dark | Self::Clear | Self::Secondary) {
            511 << 9
        } else {
            0
        };
        data[light + 6] = 0x3c00;
        data[light + 11] = 0x5000;
        data[light + 14] = if self == Self::Dark {
            0
        } else {
            1f32.to_bits()
        };
        data[light + 21] = 2;
        if self == Self::Secondary {
            data[light + 34] = 0x5000_0000;
        }
        data[light + 128 + 21] = 511;

        // Identity projection, translated to straddle all six cube faces.
        let shadow = row(0);
        data[shadow + 1] = SHADOW as u32;
        floats(
            &mut data,
            shadow + 4,
            &[1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., -2.],
        );
        floats(&mut data, shadow + 23, &[0.5, 0., 0.]);
        floats(&mut data, shadow + 28, &[1. / 16.]);

        let words = layout();
        let packet = resolved::replay_packet(
            &words,
            [0, (B * 32) as u32],
            |slot, dword| data.get(slot as usize * B + dword as usize / 8).copied(),
            |id| data.get(BIASES + id as usize).copied(),
        )
        .context("checker packet")?;
        ensure!(packet.len() == 47);
        data[PACKET..PACKET + packet.len()].copy_from_slice(&packet);
        Ok(data)
    }

    fn texel(self, slot: usize, x: usize, y: usize, z: usize) -> Texel {
        // The tile range is inclusive. Invalid, reversed, empty and
        // disabled ranges all have different guards. Valid lists outside
        // the viewport must survive until the camera bounds test.
        if slot == B + 6 {
            let word = match (x, y, z) {
                (0, 0, 0) => u32::MAX,
                (1, 0, 0) | (2, 2, 0) => 1,
                (_, _, 0) | (0, 1, 1) | (1, 2, 1) => 0,
                (0, 2, 1) => 2,
                _ => 1,
            };
            return [word, 0, 0, 0];
        }
        if slot == B + 5 {
            return [if (x, y) == (1, 0) { 64 } else { 0 }, 0, 0, 0];
        }
        if slot == SHADOW {
            let raised = ((x / 4 + y / 4 + z) & 1 != 0) ^ (self == Self::Inverted);
            return [(if raised { 0.9375f32 } else { 0.0625 }).to_bits(), 0, 0, 0];
        }
        let material = (5 * x + 7 * y) & 31;
        let rgba: [f32; 4] = match slot {
            46 => [0.375, 0.75, 0., 0.],
            54 => return [0, ((x + 3 * y) & 7) as u32, 0, 0],
            73 => [0.25, 0.5, 0.75, (material as f32 + 0.125) / 255.],
            94 => [0.75, 0.625, 0.375, 0.375],
            109 => [0.25, 0.75, 0.5, 1.],
            110 | 124 => {
                let d = match (x + 3 * y) % 5 {
                    0 => 0.,
                    1 => 0.3125,
                    2 => 0.625,
                    _ => 0.5,
                };
                [if slot == 124 && x % 3 == 1 { -d } else { d }; 4]
            }
            125 => [0.375, 0.25, 0., 0.],
            137 => [((3 * x + y + z) % 17) as f32 / 16.; 4],
            146 => [0.625, 0.5, 0.75, 0.25],
            158 => [0., 0., 0.25, 0.5],
            _ => unreachable!(),
        };
        rgba.map(f32::to_bits)
    }
}

struct Source {
    surface: Surface,
    offset: usize,
    slices: u32,
}

fn source(device: &ID3D12Device, case: Case, slot: usize, data: &mut Vec<u32>) -> Result<Source> {
    let side = SIDE as u32;
    let array = matches!(slot, 137 | SHADOW);
    let volume = slot == B + 6;
    let surface = if array || volume {
        let (width, height, depth, format) = match slot {
            137 => (64, 64, 2, DXGI_FORMAT_R32_FLOAT),
            SHADOW => (16, 16, 6, DXGI_FORMAT_R32_FLOAT),
            _ => (4, 4, 2, DXGI_FORMAT_R32_UINT),
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: if volume {
                D3D12_RESOURCE_DIMENSION_TEXTURE3D
            } else {
                D3D12_RESOURCE_DIMENSION_TEXTURE2D
            },
            Width: width as u64,
            Height: height,
            DepthOrArraySize: depth,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: One mip. Each array slice is copied separately. The 3D
        // tile list has a single subresource containing both depth slices.
        unsafe {
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut texture,
            )?;
        }
        Surface {
            texture: texture.context("checker texture")?,
            footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: format,
                Width: width,
                Height: height,
                Depth: if volume { depth.into() } else { 1 },
                RowPitch: D3D12_TEXTURE_DATA_PITCH_ALIGNMENT,
            },
        }
    } else if slot == 54 || slot == B + 5 {
        Surface::flags(device, side, side)?
    } else {
        Surface::with_format(
            device,
            side,
            side,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
            16,
            D3D12_RESOURCE_FLAG_NONE,
        )?
    };
    let slices = match slot {
        137 => 2,
        SHADOW => 6,
        _ => 1,
    };
    let f = surface.footprint;
    let offset = data.len() * 4;
    let pitch = f.RowPitch as usize / 4;
    let channels = if volume || array { 1 } else { 4 };
    ensure!(offset.is_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize));
    for z in 0..(slices * f.Depth) as usize {
        for y in 0..f.Height as usize {
            let end = data.len() + pitch;
            for x in 0..f.Width as usize {
                data.extend_from_slice(&case.texel(slot, x, y, z)[..channels]);
            }
            data.resize(end, 0);
        }
    }
    Ok(Source {
        surface,
        offset,
        slices,
    })
}

// A[0] has one 136-byte shadow. A[27] has two complete 512-byte lights.
// Short views exercise a final eight or sixteen bytes followed by OOB.
#[derive(Clone, Copy)]
struct RowView {
    shift: usize,
    packet: bool,
    short: bool,
}

impl RowView {
    fn dwords(self, slot: usize) -> usize {
        match (slot, self.short) {
            (0, false) => 34,
            (0, true) => 30,
            (27, false) => 256,
            (27, true) => 152,
            _ => unreachable!(),
        }
    }

    fn install(self, data: &mut [u32]) -> Result<()> {
        let words = layout();
        for slot in [0, 27] {
            let id = descriptor(slot);
            let start = id * BLOCK + self.shift;
            data.copy_within(row(slot)..row(slot) + self.dwords(slot), start);
            let bias = (self.shift * 4) as u32;
            data[BIASES + id] = bias;
            let w = words
                .iter()
                .find(|w| w.slot == 0 && w.dword == slot as u32 * 8)
                .unwrap();
            ensure!(w.needs_bias);
            let idx = PACKET + w.index as usize;
            ensure!(data[idx] == id as u32);
            data[idx + 1] = bias;
        }
        Ok(())
    }
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    views: &[ConstantView],
    case: Case,
    rows: Option<RowView>,
) -> Result<Vec<u32>> {
    let device = &h.device;
    let mut data = case.inputs()?;
    if let Some(layout) = rows {
        layout.install(&mut data)?;
    }
    let sources = TEXTURES
        .into_iter()
        .chain([B + 6, SHADOW])
        .map(|slot| source(device, case, slot, &mut data))
        .collect::<Result<Vec<_>>>()?;
    let targets = (0..3)
        .map(|_| Surface::new(device, SIDE as u32, SIDE as u32, true))
        .collect::<Result<Vec<_>>>()?;
    let buffers = h
        .uav_buffer(Pool::Bind, BUFFER_BYTES as u64)
        .context("checker counters and lists")?;
    let initial = data.len() * 4;
    data.resize(data.len() + BLOCK, 0);
    data.resize(data.len() + 2 * BLOCK, POISON[0]);
    let poison = data.len() * 4;
    data.resize(data.len() + MASK_BYTES / 4, POISON[0]);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("checker upload")?;
    let bytes = BUFFER_BYTES + targets.len() * MASK_BYTES;
    let back = h
        .read_back_buffer(Pool::ReadBack, bytes as u64)
        .context("checker readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    let inline = case == Case::Inline;
    // SAFETY: The upload contains disjoint table, raw, typed, texture and
    // initialization ranges. All CPU/GPU resources live through execute.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if inline {
                    SHARED + 1
                } else {
                    UAV + OUTPUTS.len()
                } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        for i in (0..SRV).chain(inline.then_some(SHARED)) {
            let typed = i == BITSET;
            let (first, length) = if i == SHARED {
                (0, BITSET * BLOCK)
            } else if typed {
                (i * BLOCK / 4, BLOCK / 4)
            } else if let Some(r) = rows
                && let Some(slot) = [0, 27].into_iter().find(|&slot| descriptor(slot) == i)
            {
                (i * BLOCK, r.shift + r.dwords(slot))
            } else {
                (i * BLOCK, BLOCK)
            };
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: if typed {
                    DXGI_FORMAT_R32G32B32A32_FLOAT
                } else {
                    DXGI_FORMAT_R32_TYPELESS
                },
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first as u64,
                        NumElements: length as u32,
                        Flags: if typed {
                            D3D12_BUFFER_SRV_FLAG_NONE
                        } else {
                            D3D12_BUFFER_SRV_FLAG_RAW
                        },
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(&upload, Some(&desc), at(i));
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let read = D3D12_RESOURCE_STATE_COPY_SOURCE;
        l.ResourceBarrier(&[transition(&buffers, D3D12_RESOURCE_STATE_COMMON, copy)]);
        l.CopyBufferRegion(&buffers, 0, &upload, initial as u64, BUFFER_BYTES as u64);
        l.ResourceBarrier(&[transition(&buffers, copy, write)]);
        for i in 0..3 {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: (i * BLOCK) as u64,
                        NumElements: BLOCK as u32,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            device.CreateUnorderedAccessView(&buffers, None, Some(&desc), at(UAV + i));
        }
        for (i, src) in sources.iter().enumerate() {
            let tex = &src.surface;
            device.CreateShaderResourceView(&tex.texture, None, at(SRV + i));
            for n in 0..src.slices {
                let mut dst = tex.location();
                dst.Anonymous.SubresourceIndex = n;
                let placed = tex.buffer(&upload, src.offset + n as usize * tex.bytes());
                l.CopyTextureRegion(&dst, 0, 0, 0, &placed, None);
            }
            l.ResourceBarrier(&[transition(
                &tex.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        for (i, dst) in targets.iter().enumerate() {
            ensure!(dst.bytes() == MASK_BYTES);
            device.CreateUnorderedAccessView(&dst.texture, None, None, at(UAV + 3 + i));
            l.CopyTextureRegion(&dst.location(), 0, 0, 0, &dst.buffer(&upload, poison), None);
            l.ResourceBarrier(&[transition(&dst.texture, copy, write)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        let base = upload.GetGPUVirtualAddress();
        let table = if rows.is_some_and(|r| r.packet) {
            PACKET
        } else {
            BIASES
        };
        l.SetComputeRootShaderResourceView(2, base + (table * 4) as u64);
        if !views.is_empty() {
            l.SetComputeRootConstantBufferView(3, base + (PACKET * 4) as u64);
            let addresses = resolved::constant_addresses(views, &data[PACKET..], |slot| {
                let i = slot as usize;
                if i == SHARED && inline {
                    Some((base, (4 * BITSET * BLOCK) as u64))
                } else if (1..BITSET).contains(&i) {
                    Some((base + (i * BLOCK * 4) as u64, (BLOCK * 4) as u64))
                } else {
                    None
                }
            })
            .context("unbounded checker payload")?;
            for (i, &address) in addresses[..views.len()].iter().enumerate() {
                l.SetComputeRootShaderResourceView(4 + i as u32, address);
            }
        }
        let words = [0u32, 0, 0, 0, 0, (B * 32) as u32, 0, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.Dispatch(4, 4, 1);
        l.ResourceBarrier(&[transition(&buffers, write, read)]);
        l.CopyBufferRegion(&back, 0, &buffers, 0, BUFFER_BYTES as u64);
        for (i, dst) in targets.iter().enumerate() {
            l.ResourceBarrier(&[transition(&dst.texture, write, read)]);
            l.CopyTextureRegion(
                &dst.buffer(&back, BUFFER_BYTES + i * MASK_BYTES),
                0,
                0,
                0,
                &dst.location(),
                None,
            );
        }
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let output = std::slice::from_raw_parts(ptr.cast::<u32>(), bytes / 4).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(output)
    }
}

fn check(case: Case, output: &[u32]) -> Result<()> {
    let (buffers, pixels) = output.split_at(BUFFER_BYTES / 4);
    let (first, rest) = pixels.split_at(4 * PIXELS);
    let (second, atlas) = rest.split_at(4 * PIXELS);
    ensure!(first == second, "{case:?} masks disagree");
    let word = atlas[4 * ENTRY];
    ensure!(
        word <= 256,
        "{case:?} missing tile or invalid mask index {word:#x}"
    );
    for (i, value) in atlas.chunks_exact(4).enumerate() {
        ensure!(
            value == if i == ENTRY { [word; 4] } else { POISON },
            "{case:?} atlas texel {i}: {value:x?}"
        );
    }
    let allocated = matches!(
        case,
        Case::Point | Case::Inverted | Case::Packed | Case::Inline
    );
    match case {
        Case::Dark => ensure!(word == 0, "culled light wrote {word}"),
        Case::Clear | Case::Secondary => ensure!(word == 255, "unshadowed light wrote {word}"),
        Case::Capacity => ensure!(word < 256, "out-of-space tile still allocated"),
        _ => ensure!(
            word == 256,
            "{case:?} missed detailed shadow samples: {word}"
        ),
    }
    let width = if case.packed() { 4 } else { 8 };
    let mut distinct = [false; 256];
    for (i, value) in first.chunks_exact(4).enumerate() {
        if allocated && i % SIDE < width && i / SIDE < 8 {
            ensure!(
                value[0] < 256 && value == [value[0]; 4],
                "{case:?} mask {i}: {value:x?}"
            );
            distinct[value[0] as usize] = true;
        } else {
            ensure!(value == POISON, "{case:?} guard mask texel {i}: {value:x?}");
        }
    }
    let levels = distinct.into_iter().filter(|b| *b).count();
    ensure!(!allocated || levels > 1, "{case:?} flat shadow mask");

    // A single live group makes the complete atomic/append result known.
    let mut expected = vec![POISON[0]; 3 * BLOCK];
    expected[..BLOCK].fill(0);
    expected[0] = u32::from(allocated || case == Case::Capacity);
    if allocated {
        expected[4] = 1;
        expected[BLOCK + 2..][..3].copy_from_slice(&[(1 << 25) | (2 << 14) | 3, 0x10001, 0]);
    }
    if case == Case::Secondary {
        expected[5] = 1;
        expected[2 * BLOCK + 3..][..2].copy_from_slice(&[255, 0x801]);
    }
    compare(
        case,
        "expected counters and append lists",
        &expected,
        buffers,
    )?;
    println!(
        "{case:?} tile {word} mask levels {levels} counters {:?}",
        &buffers[..6]
    );
    Ok(())
}

fn compare(case: Case, name: &str, expected: &[u32], actual: &[u32]) -> Result<()> {
    ensure!(actual.len() == expected.len());
    if let Some(i) = actual.iter().zip(expected).position(|(a, b)| a != b) {
        let (slot, index) = if i < 3 * BLOCK {
            (i / BLOCK, i % BLOCK)
        } else {
            let offset = i - 3 * BLOCK;
            (3 + offset / (4 * PIXELS), offset % (4 * PIXELS))
        };
        anyhow::bail!(
            "{case:?} {name} UAV B{} dword {index}: got {:#010x}, expected {:#010x}",
            OUTPUTS[slot] - B,
            actual[i],
            expected[i]
        );
    }
    Ok(())
}

#[test]
fn checker_layout_and_live_tile() -> Result<()> {
    let words = layout();
    let mut description = String::from("index\tslot\tdword\tneeds_bias\tuser\n");
    for w in &words {
        description += &format!(
            "{}\t{}\t{}\t{}\t{}\n",
            w.index,
            w.slot,
            w.dword,
            u8::from(w.needs_bias),
            w.slot + 4
        );
    }
    ensure!(
        blake3::hash(description.as_bytes()).to_hex().as_str()
            == "3b6ef40d4d930aafbd57f71ce785d8658b9731e8c5f3557c0fea1d8e8fcd269c"
    );
    let data = Case::Point.inputs()?;
    for (index, slot) in [(26, 174), (27, 178), (45, B + 16), (46, B + 17)] {
        assert_eq!(data[PACKET + index], descriptor(slot) as u32);
    }
    let mut live = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            let read = |slot, z| Case::Point.texel(slot, x, y, z)[0];
            let range = read(B + 6, 0);
            if x * 8 >= VIEW
                || y * 8 >= VIEW
                || Case::Point.texel(B + 5, x / 2, y / 2, 0)[0] & 64 != 0
                || range == u32::MAX
                || range & 65535 > range >> 16
            {
                continue;
            }
            for i in 0..2 {
                if read(B + 6, 1) & (1 << i) != 0 && data[row(27) + 128 * i + 21] & 511 != 511 {
                    live.push((x, y, i));
                }
            }
        }
    }
    assert_eq!(live, [(1, 1, 0)]);
    Ok(())
}

fn pinned(path: PathBuf, hash: &str) -> Result<Vec<u8>> {
    vint_core::ensure_outside_repo(&path)?;
    let bytes = fs::read(&path)?;
    ensure!(
        blake3::hash(&bytes).to_hex().as_str() == hash,
        "unexpected checker reference {}",
        path.display()
    );
    Ok(bytes)
}

const ID: &str = "5cf00dc39042edaf";
const ORIGINAL: &str = "203f22b47cbcccefec91aea84ba43245bc17667b7da43923c58ee1bee7e90e95";
const ARMS: [(&str, &str, &str); 7] = [
    (
        "VINT_NATIVE_CHECKER_PROFILES_DIR",
        "dc72b2dbeb42d98e69bff8580ede61826ce96035ebc4743b4cc7c64b65fe2423",
        "900ae1f0803d8a0f07fb3ef801f247105013d54086fbd0c43ff728622a3c5eed",
    ),
    (
        "VINT_NATIVE_CHECKER_ZERO_TESTS_DIR",
        "e99e513459093b1fc168ce6352617a4f9cfe24fa25a03929878e33d00b6f4094",
        "c318e87f65c37d25c9b6b0418a15e07546415e25d24b44326c4e4959784f0617",
    ),
    (
        "VINT_NATIVE_CHECKER_LANE_DEMAND_DIR",
        "3a82544211405deb43165a77110883623aa8ebb91b558949fa3d9eb835795b9c",
        "c16257e02078ac12554d6a9029f67ab786107e3ac8d701abd8228cbfd732b9fd",
    ),
    (
        "VINT_NATIVE_RESOLVED_CANDIDATE_DIR",
        ORIGINAL,
        "9c8d6fb249196c5fd8d0fb66972dd514ff37d0ee964ee676fb6edc4f86271b90",
    ),
    (
        "VINT_NATIVE_CHECKER_FACES_DIR",
        "9f42201937311037260e1426f39595708e4108113617cf909ac9dd861edee8ac",
        "9224c8d36c47a724bc646bddf551b29124e359074935319bfca7492c647b747e",
    ),
    (
        "VINT_NATIVE_CHECKER_PRODUCTS_DIR",
        "271bfddf5ee895986dcab06cb71e8f73ca944d26e35e8c30577cee9a3a9ad548",
        "30ce87055a23e6763f0966ef347ccd23791b2dc683f00804ccb0261560957f61",
    ),
    (
        "VINT_NATIVE_CHECKER_BOTH_DIR",
        "35e2587757484ffa1d2d1e22cf2904a1edc00594deb3b71662483049cf09e54d",
        "f97f8eb491bfa8445d1df50d6d2f9ca2f4cd7f0513150625355060bd9043de3a",
    ),
];

#[test]
#[ignore = "requires D3D12 wave32, VINT_NATIVE_REPLAY_DIR and VINT_NATIVE_RESOLVED_CANDIDATE_DIR"]
fn checker_reference() -> Result<()> {
    checker_layout_and_live_tile()?;
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_REPLAY_DIR").context("private compute analysis directory")?,
    );
    let stem = dir.join(format!("{ID}-4621e465d44a899573757d318e745250"));
    let serialized = pinned(
        stem.with_extension("rootsig"),
        "4e4c7f8d9d1133001af43876bbf47dcba1fcb905a99da1b6494491377f0b8761",
    )?;
    let original = pinned(stem.with_extension("dxil"), ORIGINAL)?;
    let h = host().context("D3D12 hardware")?;
    let root = crate::pipeline::host::packet_replay_root(&h.device, &serialized, true, true)?;
    let make = |bytes: &[u8]| {
        super::companion(&h.device, &root, bytes, "checkerboard").context("checker PSO")
    };
    let control = make(&original)?;
    let rows = [
        (
            "VINT_NATIVE_CHECKER_ROWS_DIR",
            "1763efb7790b0665df7e99d75b9a06db12d26d78c343c4119895f311ad85285f",
        ),
        (
            "VINT_NATIVE_CHECKER_PROFILES_DIR",
            "37e22ef21e8198ca9dfa4b7e4bb256106ad8a7d9806a208a7309c8e2bbf3e058",
        ),
    ]
    .into_iter()
    .filter_map(|(key, digest)| std::env::var_os(key).map(|path| (key, digest, path)))
    .map(|(key, digest, path)| -> Result<_> {
        let bytes = pinned(
            PathBuf::from(path).join(format!("{ID}.checker.cs.dxil")),
            digest,
        )?;
        Ok((key, make(&bytes)?))
    })
    .collect::<Result<Vec<_>>>()?;
    let mut trials = Vec::new();
    for (key, code_hash, payload_hash) in ARMS {
        let Some(path) = std::env::var_os(key) else {
            ensure!(
                code_hash != ORIGINAL,
                "set {key} to private resolved exports"
            );
            continue;
        };
        let dir = PathBuf::from(path);
        vint_core::ensure_outside_repo(&dir)?;
        let code = pinned(dir.join(format!("{ID}.control.cs.dxil")), code_hash)?;
        if code_hash != ORIGINAL {
            trials.push((key, "ordinary", make(&code)?, vec![]));
        }
        let (payload, views) =
            resolved::checked_payload(dir.join(format!("{ID}.payload.cs")), payload_hash)?;
        ensure!(views.len() == 4);
        trials.push((key, "payload", make(&payload)?, views));
    }
    let mut point = None;
    let mut packed = None;
    for case in [
        Case::Dark,
        Case::Clear,
        Case::Secondary,
        Case::Point,
        Case::Inverted,
        Case::Packed,
        Case::Inline,
        Case::Capacity,
    ] {
        let expected = dispatch(h, &root, &control, &[], case, None)?;
        check(case, &expected)?;
        match case {
            Case::Point => point = Some(expected.clone()),
            Case::Inverted => ensure!(
                point.as_ref() != Some(&expected),
                "shadow texture had no effect"
            ),
            Case::Packed => packed = Some(expected.clone()),
            Case::Inline => ensure!(
                packed.as_ref() == Some(&expected),
                "inline constants changed packed output"
            ),
            _ => {}
        }
        compare(
            case,
            "repeat control",
            &expected,
            &dispatch(h, &root, &control, &[], case, None)?,
        )?;
        for (_, candidate) in &rows {
            for shift in 0..4 {
                for short in [false, true] {
                    let view = RowView {
                        shift,
                        short,
                        packet: false,
                    };
                    let reference = dispatch(h, &root, &control, &[], case, Some(view))?;
                    if !short {
                        compare(case, "shifted checker input", &expected, &reference)?;
                    }
                    let actual = dispatch(
                        h,
                        &root,
                        candidate,
                        &[],
                        case,
                        Some(RowView {
                            packet: true,
                            ..view
                        }),
                    )?;
                    compare(case, "bounded checker records", &reference, &actual)?;
                }
            }
        }
        for (key, kind, pso, views) in &trials {
            let actual = dispatch(h, &root, pso, views, case, None)?;
            compare(case, &format!("{key} {kind}"), &expected, &actual)?;
        }
    }
    for (key, _) in rows {
        println!("{ID} {key} checker rows matched 64 views on all six UAVs");
    }
    for (key, kind, _, _) in trials {
        println!("{ID} {key} {kind} matched all six UAVs bitwise");
    }
    Ok(())
}
