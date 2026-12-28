//! Replay the two classified march kernels against their unmodified translation.
//! Private inputs are *programs* only. Synthetic descriptors and an indirect
//! tile list exercise the A100 constant rows and the aligned 3x3 B5 reduction.
use super::replay::Surface;
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

type Texel = [u32; 4];
const POISON: Texel = [0xc0a0_0000; 4];

const W: usize = 32;
const H: usize = 16;
const VW: usize = 16;
const VH: usize = 8;
const VD: usize = 68;
const VOLUME: usize = VW * VH * VD;
const OUTPUTS: usize = 10;
const B: usize = 128;
const BIASES: usize = 256;
const ARGS: usize = 512;
const PACKET: usize = 768;
const BLOCK: usize = 2048; // words per raw or typed buffer
const SHARED: usize = 606_783;
const RAW: [usize; 11] = [6, 8, 9, 11, 99, 100, 101, B, B + 2, B + 19, B + 20];
const LIGHTS: usize = RAW.len() + 1;
const LIST: usize = LIGHTS + 1;
const SRV: usize = LIST + 1;
// Inactive inputs share a filled plane of the exact shader view type.
const PLANES: &[&[usize]] = &[
    &[B + 5],
    &[B + 6],
    &[B + 4, B + 8],
    &[71],
    &[20],
    &[54, 34, 25, 64, 50, 42, 67, 66, 19],
    &[75, 31, 36],
    &[58],
    &[87, 40, 80, 92, 83, 26, 24, 79, 97, 35, 53],
    &[43],
    &[89],
];
const UAV: usize = SRV + PLANES.len();
const TILES: [usize; 9] = [8, 0, 4, 3, 6, 2, 5, 1, 7];
const BASE: usize = 2;
const BIG: usize = 33;

fn row(slot: usize) -> usize {
    (1 + RAW.iter().position(|&s| s == slot).unwrap()) * BLOCK
}

fn volume(index: usize) -> bool {
    matches!(index, 2 | 3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    // Rotate each 3x3 cell's winner across all nine offsets, including
    // winners outside a dispatched wave on both sides of a tile edge.
    Depth(usize),
    Sparse,
    NoLights,
    Lights,
    Moved,
    Inline,
    NearEnd,
    RawShift,
    Short,
    Padded,
    Projected,
    Shifted,
}

fn fill(data: &mut [u32], at: usize, values: &[f32]) {
    for (v, &x) in data[at..at + values.len()].iter_mut().zip(values) {
        *v = x.to_bits();
    }
}

impl Case {
    fn shared(self) -> bool {
        matches!(self, Self::Inline | Self::NearEnd)
    }

    fn groups(self) -> usize {
        if self == Self::Sparse { 3 } else { TILES.len() }
    }

    fn quiet(self) -> bool {
        matches!(self, Self::Depth(_) | Self::Sparse)
    }

    fn depth(self, x: usize, y: usize) -> f32 {
        let k = x % 3 + 3 * (y % 3);
        let cell = x / 3 + 8 * (y / 3);
        let rotate = if let Self::Depth(n) = self { n } else { 0 };
        let rank = (k + rotate + cell) % 9;
        if self == Self::Sparse {
            // The shader's initial maximum is positive zero. Cover
            // no-winner and a single signed-zero winner without any ties.
            match cell % 5 {
                0 => return -1.0,
                1 if rank == 8 => return -0.0,
                1 => return -0.5,
                _ => {}
            }
        }
        (8 + rank + cell % 11) as f32 / 32.0
    }

    fn inputs(self, class: usize) -> Vec<u32> {
        let mut data = vec![0u32; SRV * BLOCK];
        data[ARGS..ARGS + 3].copy_from_slice(&[self.groups() as u32, 1, 1]);
        for (i, slot) in RAW.into_iter().enumerate() {
            data[slot] = (i + 1) as u32;
        }
        if self == Self::Inline {
            for slot in [99, 100, 101, B + 19, B + 20] {
                data[slot] = 0x8000_0000 | (row(slot) / 4) as u32;
            }
        } else if self == Self::NearEnd {
            // B19 is zero-filled normally. Place it at the last provable
            // inline origin, well beyond this fixture's small raw view.
            data[B + 19] = 0x87ff_f000;
            data[101] = 0x8000_0000 | (row(101) / 4) as u32;
        }
        data[5] = LIGHTS as u32;
        data[B + 1] = LIST as u32;
        for (i, slots) in PLANES.iter().enumerate() {
            for &slot in *slots {
                data[slot] = (SRV + i) as u32;
            }
        }
        for i in 0..OUTPUTS {
            data[B + 9 + i] = (UAV + i) as u32;
        }
        for (i, tile) in TILES.into_iter().enumerate() {
            data[LIST * BLOCK + 4 * (BASE + class * TILES.len() + i)] =
                (tile % 3 | ((tile / 3) << 8)) as u32;
        }
        let a = row(101);
        fill(
            &mut data,
            a + 108,
            &[1.0 / (2 * W) as f32, 1.0 / (2 * H) as f32],
        );
        data[a + 249] = 4.0f32.to_bits();
        data[a + 262] = if self.quiet() { 1.0f32 } else { 0.0f32 }.to_bits();
        data[a + 514] = if self.quiet() { 1.0f32 } else { 0.0625f32 }.to_bits();
        data[a + 604..a + 606].copy_from_slice(&[3, 3]);
        data[row(6) + 1] = 1.0f32.to_bits();
        data[row(8) + 144] = 1.0f32.to_bits();
        fill(&mut data, row(8) + 148, &[1.0, 1.0]);
        data[row(9) + 225..row(9) + 227].copy_from_slice(&[4, 2]);
        data[row(99) + 8] = 1.0f32.to_bits();
        data[row(99) + 45] = 1.0f32.to_bits();
        fill(&mut data, row(99) + 48, &[1000.0, 1000.0]);
        let b = row(B + 2);
        data[b + 4] = 0.125f32.to_bits();
        data[b + 8] = 0.125f32.to_bits();
        fill(&mut data, b + 12, &[1.0, 1.0, 10.0]);
        fill(&mut data, b + 17, &[(2 * W) as f32, (2 * H) as f32]);
        let p = row(100);
        fill(&mut data, p + 2, &[1.0, 1.0, 0.0, 1.0]);
        // Two words of A58 light bits, including the boundary between
        // consecutive 32-light sets. Each A100 record is nine uint4s.
        for id in [0, 5, 31, BIG] {
            let q = p + id * 36;
            let d = id as f32 / 128.0;
            fill(
                &mut data,
                LIGHTS * BLOCK + id * 8,
                &[0.5 + d, 0.75, 0.25, 0.0, 0.75, 0.5 + d, 1.0, 0.0],
            );
            let offset = if self == Self::Moved { 0.75 } else { 0.0625 };
            fill(&mut data, q + 8, &[offset + d, 0.25, 0.125]);
            data[q + 11] = 0x3c00_3c00; // falloff exponents in binary16
            data[q + 12] = 0x0000_3800;
            if matches!(self, Self::Projected | Self::Shifted) {
                // Nonzero low half in word 13 enables A43 projection.
                // Only the x offset differs between these cases.
                data[q + 13] = 0x3400_3a00;
                data[q + 16] = if self == Self::Shifted {
                    0x3000_3a00
                } else {
                    0x3000_3400
                };
                data[q + 17] = 0x3800_3800;
                data[q + 19] = 0x3400_3400;
            }
            data[q + 14] = 0x3800_40c0;
            data[q + 15] = 0x3c00_0000;
            data[q + 27] = 255 - id as u32;
            fill(
                &mut data,
                q + 28,
                &[
                    0.75, 0.0, 0.0, 1.0, 0.0, 0.625, 0.0, 1.0, 0.0, 0.0, 0.5, 1.0, 0.125, 0.0625,
                    0.03125, 0.25,
                ],
            );
            if self == Self::Padded && id == BIG {
                data[q + 43] = 0;
            }
        }
        if self == Self::RawShift {
            for (slot, shift) in [(8, 1), (9, 2), (B + 2, 3)] {
                let at = row(slot);
                data.copy_within(at..at + BLOCK - shift, at + shift);
                data[at..at + shift].fill(POISON[0]);
                data[BIASES + at / BLOCK] = 4 * shift as u32;
            }
        }
        data
    }

    fn texel(self, slot: usize, x: usize, y: usize, z: usize) -> Texel {
        match slot {
            71 => [0; 4],
            43 => [((x as f32 + 0.5) / 16.0).to_bits(); 4],
            58 => {
                // z = 6 * slice + word, where word 5 is the summary.
                let bits = if self == Self::NoLights {
                    0
                } else {
                    match z % 6 {
                        0 => 1 | (1 << 5) | (1 << 31),
                        1 => 1 << (BIG - 32),
                        5 => 3,
                        _ => 0,
                    }
                };
                [bits, 0, 0, 0]
            }
            k if k == B + 5 => {
                [((x + y * 3) % 4) as f32, self.depth(x, y), 0.0, 0.0].map(f32::to_bits)
            }
            k if k == B + 6 => [1.0f32.to_bits(); 4],
            _ => [0.5f32.to_bits(); 4],
        }
    }

    fn active(self, x: usize, y: usize) -> bool {
        x < 24 && y < 12 && TILES[..self.groups()].contains(&(x / 8 + (y / 4) * 3))
    }

    fn winner(self, x: usize, y: usize) -> Option<f32> {
        if x >= 8 || y >= 4 {
            return None;
        }
        let mut max = 0.0f32;
        let mut wrote = false;
        for yy in y * 3..y * 3 + 3 {
            for xx in x * 3..x * 3 + 3 {
                let depth = self.depth(xx, yy);
                if depth >= max {
                    max = depth;
                    wrote = self.active(xx, yy);
                }
            }
        }
        wrote.then_some(max)
    }

    fn check(self, output: &[Texel]) -> Result<()> {
        let mut start = 0;
        for i in 0..OUTPUTS {
            let (w, h, d) = if volume(i) { (VW, VH, VD) } else { (W, H, 1) };
            for y in 0..h {
                for x in 0..w {
                    let winner = self.winner(x, y);
                    let expected = if volume(i) {
                        winner.is_some()
                    } else {
                        self.active(x, y)
                    };
                    // In the no-march cases, the terminal transmittance
                    // fill records the winning depth as a slice cutoff.
                    // Chosen levels are at least .09 away from an integer.
                    let cutoff = winner.map(|v| (68.0 * (1.0 + v).log2()) as usize);
                    for z in 0..d {
                        let texel = output[start + x + w * (y + h * z)];
                        ensure!(
                            (texel != POISON) == expected,
                            "{self:?} B{} at ({x},{y},{z}) expected write {expected} got {texel:x?}",
                            i + 9
                        );
                        if expected && matches!(i, 4 | 9) {
                            ensure!(
                                texel[1..] == POISON[1..],
                                "{self:?} B{} overwrote yzw",
                                i + 9
                            );
                        }
                        if i == 2 && expected {
                            ensure!(
                                texel.map(f32::from_bits).into_iter().all(f32::is_finite),
                                "{self:?} nonfinite transmittance ({x},{y},{z}) {texel:x?}"
                            );
                            if self.quiet() {
                                let alpha = if z <= cutoff.unwrap() { 1.0f32 } else { 0.0f32 };
                                ensure!(
                                    texel == [1.0, 1.0, 1.0, alpha].map(f32::to_bits),
                                    "{self:?} bad depth winner ({x},{y},{z}) cutoff {cutoff:?} {texel:x?}"
                                );
                            }
                        }
                    }
                }
            }
            start += w * h * d;
        }
        Ok(())
    }
}

// Surface handles the common 2D cases. The list and irradiance volumes
// are real 3D textures, with one copy footprint covering all z slices.
fn texture(device: &ID3D12Device, slot: usize, output: bool) -> Result<Surface> {
    if output && !volume(slot) {
        return Surface::new(device, W as u32, H as u32, true);
    }
    let (dimension, width, height, layers) = match slot {
        _ if output => (
            D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            VW as u32,
            VH as u32,
            VD as u16,
        ),
        71 => return Surface::flags(device, 64, 16),
        20 => return Surface::new(device, 64, 16, false),
        89 => (D3D12_RESOURCE_DIMENSION_TEXTURE1D, 32, 1, 1),
        58 => (D3D12_RESOURCE_DIMENSION_TEXTURE3D, 16, 2, 33 * 6),
        43 | 87 => (D3D12_RESOURCE_DIMENSION_TEXTURE3D, 16, 2, 2),
        75 => (D3D12_RESOURCE_DIMENSION_TEXTURE2D, 64, 32, 2),
        _ => {
            return Surface::with_format(
                device,
                64,
                32,
                DXGI_FORMAT_R32G32B32A32_FLOAT,
                16,
                D3D12_RESOURCE_FLAG_NONE,
            );
        }
    };
    let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    let mut texture = None;
    // SAFETY: Single format, one mip, uncompressed aligned rows.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: dimension,
                Width: width as u64,
                Height: height,
                DepthOrArraySize: layers,
                MipLevels: 1,
                Format: format,
                Flags: if output {
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                } else {
                    D3D12_RESOURCE_FLAG_NONE
                },
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut texture,
        )?;
    }

    Ok(Surface {
        texture: texture.context("march texture")?,
        footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: format,
            Width: width,
            Height: height,
            Depth: if dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
                layers.into()
            } else {
                1
            },
            RowPitch: width * 16,
        },
    })
}

struct Source {
    texture: Surface,
    at: usize,
    subresources: u32,
}

fn source(device: &ID3D12Device, case: Case, slot: usize, data: &mut Vec<u32>) -> Result<Source> {
    let texture = texture(device, slot, false)?;
    let at = data.len() * 4;
    let subresources = if slot == 75 { 2 } else { 1 };
    let f = texture.footprint;
    for z in 0..subresources * f.Depth {
        for y in 0..f.Height {
            for x in 0..f.Width {
                let pixel = case.texel(slot, x as usize, y as usize, z as usize);
                if slot == 20 {
                    data.push(pixel[0]);
                } else {
                    data.extend(pixel);
                }
            }
        }
    }
    ensure!(at.is_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize));
    ensure!(data.len() * 4 - at == texture.bytes() * (subresources * f.Depth) as usize);
    Ok(Source {
        texture,
        at,
        subresources,
    })
}

struct Layout {
    words: Vec<vint_shader::emit::ResolvedWord>,
    origins: Vec<vint_shader::emit::ResolvedOrigin>,
}

impl Layout {
    // Check both packet headers and every projected slot independently.
    // The digests bind these two files to the specific companion tested.
    fn parse(words: &[u8], origins: &[u8]) -> Result<Self> {
        let mut rows = std::str::from_utf8(words)?.lines();
        ensure!(rows.next() == Some("index\tslot\tdword\tneeds_bias\tuser"));
        let mut layout = Vec::new();
        let mut index = 0;
        let mut last = None;
        for row in rows {
            let fields = row
                .split('\t')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()?;
            let &[i, s, d, b, u] = fields.as_slice() else {
                anyhow::bail!("malformed table map")
            };
            ensure!(
                s < 2
                    && d < 8 * B as u32
                    && d.is_multiple_of(8)
                    && b < 2
                    && u == s + 4
                    && i == index
            );
            ensure!(last.is_none_or(|prev| prev < (s, d)));
            last = Some((s, d));
            layout.push(vint_shader::emit::ResolvedWord {
                index: i,
                slot: s as u8,
                dword: d,
                needs_bias: b == 1,
            });
            index += 1 + b;
        }
        let mut rows = std::str::from_utf8(origins)?.lines();
        ensure!(rows.next() == Some("index\tinline_slot\tlimit"));
        let mut pairs = Vec::new();
        let mut slots = Vec::new();
        for row in rows {
            let fields = row
                .split('\t')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()?;
            let &[index, inline_slot, limit] = fields.as_slice() else {
                anyhow::bail!("malformed origins")
            };
            ensure!(inline_slot == SHARED as u32 && limit == 999_999);
            let w = layout
                .iter()
                .find(|w| w.index == index && !w.needs_bias)
                .context("unknown constant")?;
            let slot = w.slot as usize * B + w.dword as usize / 8;
            ensure!(RAW.contains(&slot) && !slots.contains(&slot));
            slots.push(slot);
            pairs.push(vint_shader::emit::ResolvedOrigin {
                index,
                inline_slot,
                limit,
            });
        }
        ensure!(
            [99, 100, 101, B + 19, B + 20]
                .iter()
                .all(|s| slots.contains(s)),
            "missing static constant {slots:?}"
        );
        Ok(Self {
            words: layout,
            origins: pairs,
        })
    }

    fn pack(&self, data: &[u32]) -> Result<Vec<u32>> {
        let mut expected = Vec::new();
        for w in &self.words {
            let value = data[w.slot as usize * B + w.dword as usize / 8];
            expected.push(value);
            if w.needs_bias {
                expected.push(if value >> 31 != 0 {
                    value << 4
                } else {
                    data[BIASES + value as usize]
                });
            }
        }
        for o in &self.origins {
            let word = expected[o.index as usize];
            expected.extend(if word >> 31 != 0 {
                [SHARED as u32, word << 4]
            } else {
                [word, 0]
            });
        }
        let actual = super::resolved::replay_origins(
            &self.words,
            &self.origins,
            [0, (B * 32) as u32],
            |slot, dword| data.get(slot as usize * B + dword as usize / 8).copied(),
            |word| {
                if word >> 31 != 0 {
                    Some(word << 4)
                } else {
                    data.get(BIASES + word as usize).copied()
                }
            },
        )
        .context("unsupported march packet")?;
        ensure!(actual == expected, "march origin upload mismatch");
        Ok(actual)
    }
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    signature: &ID3D12CommandSignature,
    case: Case,
    class: usize,
    layout: Option<&Layout>,
    bank: bool,
    payload: &[vint_shader::emit::ConstantView],
    control: &ID3D12PipelineState,
) -> Result<Vec<Texel>> {
    let device = &h.device;
    let mut data = case.inputs(class);
    let bias_root = if let Some(layout) = layout {
        let words = layout.pack(&data)?;
        data[PACKET..PACKET + words.len()].copy_from_slice(&words);
        PACKET
    } else {
        BIASES
    };
    let sources = PLANES
        .iter()
        .map(|slots| source(device, case, slots[0], &mut data))
        .collect::<Result<Vec<_>>>()?;
    let targets = (0..OUTPUTS)
        .map(|i| texture(device, i, true))
        .collect::<Result<Vec<_>>>()?;
    let poison = data.len() * 4;
    ensure!(poison.is_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize));
    data.resize(data.len() + VOLUME * 4, POISON[0]);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("march upload")?;
    let mut bytes = 0;
    let offsets: Vec<_> = targets
        .iter()
        .map(|t| {
            let offset = bytes;
            bytes += t.bytes() * t.footprint.Depth as usize;
            offset
        })
        .collect();
    let back = h
        .read_back_buffer(Pool::ReadBack, bytes as u64)
        .context("march readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: Descriptor heap, resources and signature stay live through
    // execution. The typed tile list, root tables and one dispatch record
    // occupy disjoint ranges of the same read-only upload buffer.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if case.shared() {
                    SHARED + 1
                } else {
                    UAV + OUTPUTS
                } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        for i in (0..SRV).chain(case.shared().then_some(SHARED)) {
            let typed = i == LIST || i == LIGHTS;
            let (first, length) = if i == SHARED {
                (0, LIGHTS * BLOCK)
            } else if typed {
                (i * BLOCK / 4, BLOCK / 4)
            } else if case == Case::Short && i * BLOCK == row(100) {
                // Last live row ends part-way through the raw view.
                (i * BLOCK, BIG * 36 + 43)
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
        for (i, src) in sources.iter().enumerate() {
            let tex = &src.texture;
            device.CreateShaderResourceView(&tex.texture, None, at(SRV + i));
            for n in 0..src.subresources {
                let mut dst = tex.location();
                dst.Anonymous.SubresourceIndex = n;
                let placed = tex.buffer(&upload, src.at + n as usize * tex.bytes());
                l.CopyTextureRegion(&dst, 0, 0, 0, &placed, None);
            }
            l.ResourceBarrier(&[transition(
                &tex.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        for (i, dst) in targets.iter().enumerate() {
            device.CreateUnorderedAccessView(&dst.texture, None, None, at(UAV + i));
            l.CopyTextureRegion(&dst.location(), 0, 0, 0, &dst.buffer(&upload, poison), None);
            l.ResourceBarrier(&[transition(&dst.texture, copy, write)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        let shift_root = if bank { BIASES } else { bias_root };
        l.SetComputeRootShaderResourceView(
            2,
            upload.GetGPUVirtualAddress() + 4 * shift_root as u64,
        );
        if bank && bias_root == PACKET {
            let gpu = upload.GetGPUVirtualAddress() + 4 * PACKET as u64;
            ensure!(gpu.is_multiple_of(256));
            l.SetComputeRootConstantBufferView(3, gpu);
            if !payload.is_empty() {
                let base = upload.GetGPUVirtualAddress();
                let addresses =
                    super::resolved::constant_addresses(payload, &data[PACKET..], |slot| {
                        let i = slot as usize;
                        if i == SHARED && case.shared() {
                            Some((base, (4 * LIGHTS * BLOCK) as u64))
                        } else if i < LIGHTS {
                            let words = if case == Case::Short && i * BLOCK == row(100) {
                                BIG * 36 + 43
                            } else {
                                BLOCK
                            };
                            Some((base + (4 * i * BLOCK) as u64, (4 * words) as u64))
                        } else {
                            None
                        }
                    });
                if let Some(roots) = addresses {
                    ensure!(case != Case::NearEnd, "unbounded origin accepted");
                    for (i, &address) in roots[..payload.len()].iter().enumerate() {
                        l.SetComputeRootShaderResourceView(4 + i as u32, address);
                    }
                } else {
                    ensure!(
                        matches!(case, Case::NearEnd | Case::Short),
                        "unexpected range miss in {case:?}"
                    );
                    l.SetPipelineState(control);
                }
            }
        }
        let words = [0u32, 0, 0, 0, 0, B as u32 * 32, 0, BASE as u32];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.ExecuteIndirect(signature, 1, &upload, (ARGS * 4) as u64, None, 0);
        for (i, dst) in targets.iter().enumerate() {
            l.ResourceBarrier(&[transition(
                &dst.texture,
                write,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            l.CopyTextureRegion(
                &dst.buffer(&back, offsets[i]),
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
        let result = std::slice::from_raw_parts(ptr.cast::<Texel>(), bytes / 16).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}

fn pinned(path: PathBuf, digest: &str) -> Result<Vec<u8>> {
    let bytes = std::fs::read(&path).with_context(|| path.display().to_string())?;
    ensure!(
        blake3::hash(&bytes).to_hex().as_str() == digest,
        "unexpected program {}",
        path.display()
    );
    Ok(bytes)
}

fn compare(
    class: usize,
    case: Case,
    mode: usize,
    expected: &[Texel],
    actual: &[Texel],
) -> Result<()> {
    let mut start = 0;
    let mut failed = 0;
    for i in 0..OUTPUTS {
        let (w, h, d) = if volume(i) { (VW, VH, VD) } else { (W, H, 1) };
        let size = w * h * d;
        let mut changed = (0..size).filter(|&j| expected[start + j] != actual[start + j]);
        if let Some(j) = changed.next() {
            if failed < 2 {
                println!(
                    "class {class} {case:?} mode {mode} B{} changed {} texels, first ({},{},{}) control {:x?} trial {:x?}",
                    i + 9,
                    1 + changed.count(),
                    j % w,
                    j / w % h,
                    j / w / h,
                    expected[start + j],
                    actual[start + j]
                );
            }
            failed += 1;
        }
        start += size;
    }
    ensure!(
        failed == 0,
        "class {class} {case:?} mode {mode} changed {failed} UAVs"
    );
    Ok(())
}

#[test]
#[ignore = "requires VINT_NATIVE_MARCH_DIR exports, VINT_NATIVE_MARCH_ROOTS captures and D3D12 wave32"]
fn march_reference() -> Result<()> {
    reference(false, false)
}

#[test]
#[ignore = "requires resolved exports, VINT_NATIVE_MARCH_ROOTS captures and D3D12 wave32"]
fn resolved_march_origins() -> Result<()> {
    reference(true, false)
}

#[test]
#[ignore = "requires D3D12, private march roots and constant packet exports"]
fn bank_march_reference() -> Result<()> {
    reference(true, true)
}

fn reference(origins: bool, bank: bool) -> Result<()> {
    replay(origins, bank, false, false)
}

#[test]
#[ignore = "requires D3D12, private march roots, mode 0 and 6 DXIL exports"]
fn slice_march_reference() -> Result<()> {
    replay(false, false, true, false)
}

#[test]
#[ignore = "requires D3D12 and private classified constant view exports"]
fn payload_march_reference() -> Result<()> {
    replay(true, true, false, true)
}

#[test]
#[ignore = "requires D3D12, canonical mode 0 and VINT_NATIVE_MARCH_PAYLOAD_DIR companion exports"]
fn payload_slice_march_reference() -> Result<()> {
    replay(true, true, true, true)
}

fn replay(origins: bool, bank: bool, slices: bool, payload: bool) -> Result<()> {
    let key = if origins {
        "VINT_NATIVE_RESOLVED_CANDIDATE_DIR"
    } else {
        "VINT_NATIVE_MARCH_DIR"
    };
    let dir = PathBuf::from(std::env::var_os(key).context("private march exports")?);
    vint_core::ensure_outside_repo(&dir)?;
    // A combined audit exports mode 6 as its local control. Compare to the
    // canonical mode 0 instead, and exercise mode 6 only as its real fallback.
    let trial_dir = if slices && payload {
        let path = PathBuf::from(
            std::env::var_os("VINT_NATIVE_MARCH_PAYLOAD_DIR").context("combined march exports")?,
        );
        vint_core::ensure_outside_repo(&path)?;
        path
    } else {
        dir.clone()
    };
    let roots = PathBuf::from(
        std::env::var_os("VINT_NATIVE_MARCH_ROOTS").context("private root signatures")?,
    );
    let h = host().context("D3D12 adapter")?;
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
        ..Default::default()
    };
    let mut signature = None;
    // SAFETY: No root arguments. The signature reads one dispatch triplet.
    unsafe {
        h.device.CreateCommandSignature(
            &D3D12_COMMAND_SIGNATURE_DESC {
                ByteStride: 12,
                NumArgumentDescs: 1,
                pArgumentDescs: &argument,
                NodeMask: 0,
            },
            None::<&ID3D12RootSignature>,
            &mut signature,
        )?;
    }
    let signature = signature.context("dispatch signature")?;

    let mut failures = 0;
    for (class, id, root_id, hashes) in [
        (
            19,
            "87df99711607dd60",
            "2307a7d58b340eaa2cbd35e5de9add03",
            [
                "2c7666a8b270f5572fa01c58863f23babc89a536d0325ad8debb73ed3a33ef06",
                "837e5073db9e1a455a01b3bf5108d23d13b820148c6c1bdfd131b032ea046d77",
                "523f50c3bcea4e205f0298ef58826e416c75462cc86096e71750c19187469a86",
            ],
        ),
        (
            3,
            "915ed81ea580a276",
            "a835c98d109f4a8c936315483c0d1e30",
            [
                "0072fe6001eb59f55c5a2b1c2cd00d461ca7f23d665e82a675d5580647204c5a",
                "a6158a07187e29291e6fb0bdb368ae18a73a44725a0c1d1fcfa52641ac8620b3",
                "e96019a1636e34471730d4dea65872ddf6a159d8bf833619d078193352a29609",
            ],
        ),
    ] {
        let serialized = pinned(
            roots.join(format!("{id}-{root_id}.rootsig")),
            "002f12e8477cee9e1623cc3b12d2426f947ef320d7d288f7d79c5c50219587b1",
        )?;
        // SAFETY: The verified signature remains alive through creation.
        let root = if bank {
            crate::pipeline::host::packet_replay_root(&h.device, &serialized, true, payload)?
        } else {
            unsafe { h.device.CreateRootSignature(0, &serialized)? }
        };
        let make = |name: &str, hash: &str| {
            let blob = pinned(dir.join(format!("{id}.{name}.dxil")), hash)?;
            super::companion(&h.device, &root, &blob, "classified march").context("march PSO")
        };
        let slice_id = if class == 19 {
            "07c299767505b9b9406c44e6323a8918b686333443fd8434825d957a14b965c3"
        } else {
            "cbe39ec505f6eb51d222333f99a11609e12123567506440e3a5d1d2e5659c52c"
        };
        let fallback = if slices && payload {
            let blob = pinned(trial_dir.join(format!("{id}.control.cs.dxil")), slice_id)?;
            Some(
                super::companion(&h.device, &root, &blob, "slice fallback")
                    .context("fallback PSO")?,
            )
        } else {
            None
        };
        let mut views = Vec::new();
        let (psos, layout) = if origins {
            let code = if class == 19 {
                "7e23e9e148c8d58138c4d2261a7f69ca3b203836f3384474fffb14d4a83773f6"
            } else {
                "9e7d4d8323b6f4d06084d6d7e49235fc157f88a83385ed41e0d48478b032f830"
            };
            let map = pinned(
                trial_dir.join(format!("{id}.cs.tsv")),
                "150746208d6907893a9f754908eb7c38dff5bd013d9d0a6b0534712825045bbc",
            )?;
            let pairs = pinned(
                trial_dir.join(format!("{id}.origin.cs.tsv")),
                "0209cd551953f281a3596cb73858e3f28b7bddf32da505d9a8e7d28f275236c6",
            )?;
            let mut layout = Layout::parse(&map, &pairs)?;
            let trial = if payload {
                layout.origins.clear();
                let key = if slices && class == 19 {
                    "7228d7b3b9ea4f152806eae6ac8fd4ca7f15fc27eb03c08e0e9d0f68e2cddbc3"
                } else if slices {
                    "8eee335903896b88adbd436a55c31a9b7c3ace29f9fcf785f2026eb2356a3e00"
                } else if class == 19 {
                    "29bca5d109d6ec32ca8fadc40ab0ab73db0da62f95ca827204aae170c9d37cb7"
                } else {
                    "15b6c12286a6698455c0a322f89d93434eef1096ed120c25258b8bd6769b40b3"
                };
                let (bytes, proof) = super::resolved::checked_payload(
                    trial_dir.join(format!("{id}.payload.cs")),
                    key,
                )?;
                views = proof;
                (
                    7,
                    super::companion(&h.device, &root, &bytes, "constant view march")
                        .context("payload PSO")?,
                )
            } else if bank {
                layout.origins.clear();
                let digest = if class == 19 {
                    "7b74af3a849191d40e47681187e91d9a2ec98b67f89d643ed17ee71ad2419d99"
                } else {
                    "cc877fee7ea95c1193f4b98c4bc0ef921bdbce8b0f16c3963d05d123be15acdd"
                };
                (5, make("bank.cs", digest)?)
            } else {
                (3, make("origin.cs", code)?)
            };
            (
                vec![(0, make("control.cs", hashes[0])?), trial],
                Some(layout),
            )
        } else if slices {
            (
                vec![(0, make("0", hashes[0])?), (6, make("6", slice_id)?)],
                None,
            )
        } else {
            (
                vec![
                    (0, make("0", hashes[0])?),
                    (4, make("4", hashes[1])?),
                    (5, make("5", hashes[2])?),
                ],
                None,
            )
        };
        let mut unlit = None;
        let mut lit = None;
        let mut padded = None;
        let mut projected = None;
        for case in (0..9).map(Case::Depth).chain([
            Case::Sparse,
            Case::NoLights,
            Case::Lights,
            Case::Moved,
            Case::Inline,
            Case::NearEnd,
            Case::RawShift,
            Case::Padded,
            Case::Short,
            Case::Projected,
            Case::Shifted,
        ]) {
            let run = |idx: usize| {
                dispatch(
                    h,
                    &root,
                    &psos[idx].1,
                    &signature,
                    case,
                    class,
                    if idx == 0 { None } else { layout.as_ref() },
                    bank,
                    &views,
                    fallback.as_ref().unwrap_or(&psos[0].1),
                )
            };
            let expected = run(0)?;
            if let Err(e) = case.check(&expected) {
                println!("class {class} control {e:#}");
                failures += 1;
            }
            for (idx, &(mode, _)) in psos.iter().enumerate().skip(1) {
                let actual = run(idx)?;
                if let Err(e) = compare(class, case, mode, &expected, &actual) {
                    println!("{e:#}");
                    failures += 1;
                }
            }
            // A58 mask alone and dynamic record contents alone must each
            // affect the resulting transmittance. A silent early-out cannot
            // qualify as a successful comparison.
            let rgb = || {
                expected[2 * W * H..2 * W * H + VOLUME]
                    .iter()
                    .map(|p| [p[0], p[1], p[2]])
                    .collect::<Vec<_>>()
            };
            match case {
                Case::NoLights => unlit = Some(rgb()),
                Case::Lights => lit = Some(rgb()),
                Case::Projected => projected = Some(rgb()),
                Case::Shifted => ensure!(
                    projected.as_ref() != Some(&rgb()),
                    "class {class} A100 packed offset never affected B11"
                ),
                Case::Padded => padded = Some(expected.clone()),
                Case::Moved | Case::Short | Case::Inline | Case::NearEnd | Case::RawShift => {
                    if case == Case::Short {
                        ensure!(
                            padded.as_ref() == Some(&expected),
                            "class {class} partial view differed from explicit zero padding"
                        );
                    }
                    let original = lit.as_ref().unwrap();
                    let changed = |other: &Vec<[u32; 3]>| {
                        original.iter().zip(other).filter(|(a, b)| a != b).count()
                    };
                    let delta = changed(&rgb());
                    if case == Case::Moved {
                        let mask = changed(unlit.as_ref().unwrap());
                        println!(
                            "class {class} B11 RGB deltas: {mask} light mask, {delta} A100 position"
                        );
                        if mask == 0 {
                            failures += 1;
                        }
                    }
                    if (delta == 0) == matches!(case, Case::Moved | Case::Short) {
                        println!("class {class} unexpected B11 delta for {case:?}: {delta}");
                        failures += 1;
                    }
                }
                _ => {}
            }
        }
    }
    ensure!(failures == 0, "{failures} classified march replay failures");
    let mode = if payload && slices {
        "march mode 6 with literal view roots and checked fallback"
    } else if payload {
        "literal view roots with checked fallback"
    } else if bank {
        "constant packet"
    } else if origins {
        "resolved origins"
    } else if slices {
        "march mode 6"
    } else {
        "march modes 4 and 5"
    };
    println!("All ten march UAVs matched bitwise across both classes, {mode}, 20 fixtures each");
    Ok(())
}
