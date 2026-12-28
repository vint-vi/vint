//! Both interleaved normals and both independent reduction buckets must
//! survive the wave64 path. All inputs are generated, including noise.
use super::{direct::BENT_AO, probes::synthetic_root, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const NATIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bent_ao.dxil"));
type Texel = [u32; 4];
const POISON: Texel = [0xc0a0_0000; 4];
const W: usize = 64;
const H: usize = 32;
const REDUCTION: usize = 16 * 8;
const STRIDE: usize = W + 16;
const COUNT: usize = REDUCTION + STRIDE * (H + 8);
const B: usize = 128;
const BIASES: usize = 256;
const BLOCK: usize = 1024;
const SHARED: usize = 606_783;
const RAW: [usize; 4] = [123, B + 1, B + 8, B + 9];
const TEXTURES: [usize; 7] = [56, 65, 94, B + 2, B + 3, B + 4, B + 5];
const NOISE: usize = 1 + RAW.len();
const SIZE: usize = 8 * 128 * 128;
const SRV: usize = NOISE + 1;
const UAV: usize = SRV + TEXTURES.len();
const SEEDS: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Cut,
    Flat,
    Empty,
    Masked,
    Split,
    Leaders,
    Shifted,
    Rejected,
    Moving,
    Inline,
    Folded,
    Tilted,
    Stress(u32),
}

const CASES: [Case; 12] = [
    Case::Cut,
    Case::Flat,
    Case::Empty,
    Case::Masked,
    Case::Split,
    Case::Leaders,
    Case::Shifted,
    Case::Rejected,
    Case::Moving,
    Case::Inline,
    Case::Folded,
    Case::Tilted,
];

fn fill(data: &mut [u32], at: usize, values: &[f32]) {
    for (out, &v) in data[at..at + values.len()].iter_mut().zip(values) {
        *out = v.to_bits();
    }
}

impl Case {
    fn seed(self) -> u32 {
        match self {
            Self::Stress(seed) => seed,
            _ => 0,
        }
    }

    fn random(self, index: usize, channel: u32) -> u32 {
        let mut n = (index as u32)
            .wrapping_mul(0x9e37_79b9)
            .wrapping_add(self.seed().wrapping_mul(0x85eb_ca6b))
            .wrapping_add(channel.wrapping_mul(0xc2b2_ae35));
        n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
        n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
        n ^ (n >> 16)
    }

    fn fraction(self, index: usize, channel: u32) -> f32 {
        (self.random(index, channel) >> 8) as f32 / 16777216.0
    }

    fn varied(self) -> bool {
        matches!(
            self,
            Self::Moving | Self::Inline | Self::Folded | Self::Tilted | Self::Stress(_)
        )
    }

    fn base(self, slot: usize) -> usize {
        slot * BLOCK
            + if self == Self::Inline {
                4
            } else if slot == 2 {
                3
            } else {
                0
            }
    }

    fn inputs(self) -> Vec<u32> {
        let length = if self == Self::Inline {
            BIASES + 2097152
        } else {
            NOISE * BLOCK + SIZE
        };
        let mut data = vec![0; length];
        for (i, entry) in RAW.into_iter().enumerate() {
            let slot = i + 1;
            let offset = self.base(slot);
            if self == Self::Inline {
                data[entry] = 0x8000_0000 | (offset / 4) as u32;
            } else {
                data[entry] = slot as u32;
                data[BIASES + slot] = ((offset - slot * BLOCK) * 4) as u32;
            }
        }
        data[48] = NOISE as u32;
        for (i, entry) in TEXTURES.into_iter().enumerate() {
            data[entry] = (SRV + i) as u32;
        }
        data[B + 6] = UAV as u32;
        data[B + 7] = (UAV + 1) as u32;

        let mask = self.base(1) + 157 * 4;
        if self == Self::Masked || self.seed() & 2 != 0 {
            data[mask + 2] = 4;
            data[mask + 3] = 2;
        }
        let camera = self.base(2);
        fill(&mut data, camera + 2, &[-0.5, -1.5]);
        data[camera + 14] = if self.seed() & 4 != 0 { 0.54f32 } else { 0.875 }.to_bits();
        fill(
            &mut data,
            camera + 17,
            &[W as f32, H as f32, 1.0 / W as f32, 1.0 / H as f32],
        );

        let t = self.base(3);
        let angle = if self.varied() {
            0.25 + 0.5 * self.fraction(0, 3)
        } else {
            0.0
        };
        let (s, c) = angle.sin_cos();
        let transform = if self == Self::Tilted {
            // Rotation from the normalized quaternion (1, 2, 3, 4).
            // Its inverse is its transpose. Every axis mixes x, y and z.
            [[2.0, -10.0, 11.0], [14.0, 5.0, 2.0], [-5.0, 10.0, 10.0]]
                .map(|row| row.map(|v| v / 15.0))
        } else {
            [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
        };
        for (i, row) in transform.into_iter().enumerate() {
            let inverse = if self == Self::Tilted {
                transform.map(|axis| axis[i])
            } else {
                row
            };
            fill(&mut data, t + i * 4, &inverse);
            fill(&mut data, t + (8 + i) * 4, &row);
        }
        data[t + 16] = 1.125f32.to_bits();
        data[t + 21] = 1.625f32.to_bits();
        let params = self.base(4);
        fill(
            &mut data,
            params + 4,
            &[W as f32, H as f32, 1.0 / W as f32, 1.0 / H as f32],
        );
        data[params + 8] = u32::from(self != Self::Cut && self.seed() & 32 == 0);
        let layer = (self.seed() as usize + 7) & 7;
        data[params + 10] = layer as u32;
        let threshold = match self {
            Self::Split | Self::Leaders | Self::Shifted => [3.0, 2.0],
            Self::Stress(s) if s & 16 != 0 => [0.0, 0.0],
            _ => [0.4, 0.025],
        };
        fill(&mut data, params + 46, &threshold);
        let radius = if self.varied() {
            2.0 + self.fraction(1, 21) * 32.0
        } else {
            5.0
        };
        fill(&mut data, params + 49, &[radius, 0.52, 1.14, 11.0]);
        data[params + 63] = 1.59f32.to_bits();
        data[params + 67] = if self == Self::Shifted { 0.21f32 } else { 0.0 }.to_bits();
        for y in 0..H {
            for x in 0..W {
                let word = self.random(y * W + x, 7) & 65535;
                data[NOISE * BLOCK + (layer * 128 + y) * 128 + x] = word;
            }
        }
        data
    }

    fn masked(self, x: usize, y: usize) -> bool {
        (self == Self::Masked || self.seed() & 2 != 0) && (x + y) % 3 == 0
    }

    fn depth(self, x: usize, y: usize) -> f32 {
        let i = y * W + x;
        match self {
            Self::Empty => 0.0,
            Self::Leaders if x % 16 == 0 && y % 8 == 0 => 0.0,
            Self::Stress(_) if self.random(i, 8) % 13 == 0 => 0.0,
            _ if self.varied() => 0.25 + self.fraction(i, 9) * 0.53,
            _ => 0.5,
        }
    }

    fn texel(self, binding: usize, x: usize, y: usize) -> Texel {
        let i = y * W + x;
        let f = |j| self.fraction(i, j);
        if binding == 56 {
            return [u32::from(self.masked(x, y)), 1, 2, 3];
        }
        if binding == B + 4 {
            return [(self.random(i, 12) & 0xff) | 0x1200, 0x10, 0x20, 0x30];
        }
        let z = self.depth(x, y);
        let rgba = match binding {
            65 if self == Self::Split && y % 8 < [0, 2, 4, 8][x / 8 % 4] => [128.0, 0.0, 0.0, 0.0],
            65 if self.varied() => [f(4) * 9.0 - 4.5, f(5) * 7.0 - 3.5, 0.0, 0.0],
            65 => [0.0; 4],
            94 => [if self.seed() & 1 != 0 { -z } else { z }; 4],
            k if k == B + 2 => {
                let history = match self {
                    Self::Shifted | Self::Rejected => 0.29,
                    _ if self.varied() => 0.42 + f(6) * 0.15,
                    _ => 0.5,
                };
                [history; 4]
            }
            k if k == B + 3 => {
                let [u, v] = if matches!(self, Self::Folded | Self::Tilted) {
                    // Force all corners and points on both sides of the fold
                    // into live checkerboard lanes, then cover the full range.
                    match i {
                        0 => [0, 0],
                        2 => [4095, 0],
                        4 => [0, 4095],
                        6 => [4095, 4095],
                        8 => [1024, 1024],
                        10 => [1023, 1024],
                        _ => [0, 1].map(|j| self.random(i, j) & 4095),
                    }
                } else if self.varied() {
                    [0, 1].map(|j| 1148 + self.random(i, j) % 1801)
                } else {
                    [2048; 2]
                };
                let packed = u | (v << 12);
                let flag = self.random(i, 2) & 255;
                [packed & 255, (packed >> 8) & 255, packed >> 16, flag].map(|n| n as f32 / 255.0)
            }
            k if k == B + 5 => {
                [if self.varied() {
                    0.25 + f(14) * 0.43
                } else {
                    z
                }; 4]
            }
            _ => unreachable!(),
        };
        rgba.map(f32::to_bits)
    }

    fn check(self, values: &[Texel]) -> Result<()> {
        ensure!(values.len() == COUNT);
        for (i, &v) in values[..REDUCTION].iter().enumerate() {
            let (x, y) = (i % 16, i / 16);
            if x >= W / 8 || y >= H / 8 {
                ensure!(v == POISON, "reduction overrun at ({x},{y})");
                continue;
            }
            let [amount, depth, z, w] = v.map(f32::from_bits);
            ensure!(
                (0.0..=1.0).contains(&amount)
                    && depth.is_finite()
                    && depth > 0.0
                    && z == 0.0
                    && w == 0.0,
                "bad reduction at ({x},{y}): {v:x?}"
            );
            let expected = match self {
                Self::Empty | Self::Cut | Self::Rejected => 1.0,
                Self::Leaders => {
                    if x % 2 == 0 {
                        1.0
                    } else {
                        0.0
                    }
                }
                Self::Split => [0.0, 0.25, 0.5, 1.0][x % 4],
                Self::Shifted => 0.0,
                _ => continue,
            };
            ensure!(
                amount == expected,
                "bucket ({x},{y}) {amount} vs {expected}"
            );
            let z = self.depth(8 * x, 8 * y);
            ensure!(depth == 0.5 / (0.5 + z), "leader depth at ({x},{y})");
        }
        let neutral = [0.5, 0.5, 0.5, 0.0].map(f32::to_bits);
        let mut shaded = 0;
        for (i, &v) in values[REDUCTION..].iter().enumerate() {
            let (x, y) = (i % STRIDE, i / STRIDE);
            if x >= W || y >= H {
                ensure!(v == POISON, "bent-normal overrun at ({x},{y})");
                continue;
            }
            let lane = (x & !1) | (y & 1);
            if self.depth(lane, y) == 0.0 || self.masked(lane / 16, y / 16) {
                ensure!(v == neutral, "bad masked pair at ({x},{y}): {v:x?}");
            } else {
                ensure!(
                    v[3] == 0 && v.map(f32::from_bits).into_iter().all(f32::is_finite),
                    "bad normal at ({x},{y}): {v:x?}"
                );
                shaded += usize::from(v != neutral);
            }
        }
        ensure!((shaded == 0) == (self == Self::Empty));
        Ok(())
    }
}

#[test]
fn bent_ao_fold_and_transform_coverage() {
    let case = Case::Tilted;
    let data = case.inputs();
    let t = case.base(3);
    for i in 0..3 {
        for j in 0..3 {
            let coefficient = data[t + (8 + i) * 4 + j];
            assert_ne!(f32::from_bits(coefficient), 0.0);
            assert_eq!(coefficient, data[t + j * 4 + i]);
        }
    }
    let oct = |x| {
        let [r, g, b, _] = case
            .texel(B + 3, x, 0)
            .map(|v| (f32::from_bits(v) * 255.0) as u32);
        let packed = r | (g << 8) | (b << 16);
        [packed & 4095, packed >> 12]
    };
    assert_eq!(oct(0), [0, 0]);
    assert_eq!(oct(6), [4095, 4095]);
    assert_eq!(oct(8), [1024, 1024]);
    assert_eq!(oct(10), [1023, 1024]);
}

#[test]
fn bent_ao_fixture_coverage() {
    // A 64-lane group contains 32 lanes per bucket. No encoded sum
    // can carry into the neighbouring 16-bit field.
    for contributors in 0u32..=32 {
        let total = contributors * 0x00ff_00ff;
        assert_eq!(total >> 16, 255 * contributors);
        assert_eq!(total & 65535, 255 * contributors);
    }
    for x in 0..8 {
        let mut count = 0;
        for y in 0..8 {
            for p in 0..4 {
                let texel = Case::Split.texel(65, x * 8 + 2 * p + (y & 1), y);
                count += usize::from(texel[0] != 0);
            }
        }
        assert_eq!(count, [0, 8, 16, 32][x % 4]);
    }
    for case in CASES {
        let data = case.inputs();
        assert!(data.len() >= NOISE * BLOCK + SIZE);
        assert_eq!(data[B + 7], (UAV + 1) as u32);
    }
}

#[test]
#[ignore = "requires D3D12 wave64 and shader model 6.6"]
fn synthetic_bent_ao() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let samplers = [0, 1].map(|slot| D3D12_STATIC_SAMPLER_DESC {
        Filter: if slot == 0 {
            D3D12_FILTER_MIN_MAG_MIP_POINT
        } else {
            D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT
        },
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        ShaderRegister: slot,
        MaxAnisotropy: 1,
        MaxLOD: 12.0,
        ..Default::default()
    });
    let root = synthetic_root(&h.device, &samplers)?;
    replay(h, &root, None)
}

#[test]
#[ignore = "requires private VINT_NATIVE_BENT_AO_DIR and D3D12 wave64"]
fn bent_ao_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_BENT_AO_DIR").context("private analysis directory")?,
    );
    let (signature, original) = BENT_AO.read_control(&dir)?;
    let h = host().context("D3D12 adapter")?;
    // SAFETY: The pinned blob remains live until creation returns.
    let root = unsafe { h.device.CreateRootSignature(0, &signature)? };
    let control = super::companion(&h.device, &root, &original, "translated bent AO")
        .context("control PSO")?;
    replay(h, &root, Some(&control))
}

fn replay(
    h: &Host,
    root: &ID3D12RootSignature,
    control: Option<&ID3D12PipelineState>,
) -> Result<()> {
    let native =
        super::companion(&h.device, root, NATIVE, "native bent AO").context("native PSO")?;
    let seeds = if control.is_some() { SEEDS } else { 8 };
    let mut failures = 0;
    for case in CASES.into_iter().chain((0..seeds).map(Case::Stress)) {
        let actual = dispatch(h, root, &native, case)?;
        if let Some(control) = control {
            let expected = dispatch(h, root, control, case)?;
            for (slot, base, end, stride) in [(6, 0, REDUCTION, 16), (7, REDUCTION, COUNT, STRIDE)]
            {
                let mut delta = (base..end).filter(|&i| actual[i] != expected[i]);
                if let Some(i) = delta.next() {
                    if failures < 16 {
                        println!(
                            "{case:?} UAV {slot} changed {} at ({},{}) control {:x?} native {:x?}",
                            1 + delta.count(),
                            (i - base) % stride,
                            (i - base) / stride,
                            expected[i],
                            actual[i]
                        );
                    }
                    failures += 1;
                }
            }
            if let Err(err) = case.check(&expected) {
                if failures < 16 {
                    println!("{case:?} control: {err}");
                }
                failures += 1;
            }
        }
        if let Err(err) = case.check(&actual) {
            if failures < 16 {
                println!("{case:?} native: {err}");
            }
            failures += 1;
        }
    }
    ensure!(failures == 0, "{failures} bent AO comparison failures");
    if control.is_some() {
        println!(
            "Both bent AO outputs matched bitwise across {} fixtures and {seeds} seeds",
            CASES.len()
        );
    }
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
) -> Result<Vec<Texel>> {
    let device = &h.device;
    let mut data = case.inputs();
    let mut sources = Vec::new();
    for binding in TEXTURES {
        let (w, height) = if binding == 56 { (16, 2) } else { (W, H) };
        let src = if binding == 56 || binding == B + 4 {
            Surface::flags(device, w as u32, height as u32)?
        } else {
            Surface::with_format(
                device,
                w as u32,
                height as u32,
                DXGI_FORMAT_R32G32B32A32_FLOAT,
                16,
                D3D12_RESOURCE_FLAG_NONE,
            )?
        };
        ensure!(src.bytes() == w * height * 16);
        sources.push((src, data.len() * 4));
        for y in 0..height {
            for x in 0..w {
                data.extend(case.texel(binding, x, y));
            }
        }
    }
    let targets = [
        Surface::new(device, 16, 8, true)?,
        Surface::new(device, STRIDE as u32, (H + 8) as u32, true)?,
    ];
    ensure!(targets[0].bytes() == REDUCTION * 16 && targets[1].bytes() == (COUNT - REDUCTION) * 16);
    let poison = data.len() * 4;
    ensure!(poison.is_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize));
    data.resize(data.len() + COUNT * 4, POISON[0]);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("bent AO upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (COUNT * 16) as u64)
        .context("bent AO readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: Descriptor heap, resources and signature stay live through
    // execution. Uploaded planes are pitch and placement aligned.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if case == Case::Inline {
                    SHARED + 1
                } else {
                    UAV + 2
                } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        for i in (0..SRV).chain((case == Case::Inline).then_some(SHARED)) {
            let typed = i == NOISE;
            let (first, length) = if i == SHARED {
                (0, NOISE * BLOCK)
            } else if typed {
                (i * BLOCK, SIZE)
            } else {
                (i * BLOCK, BLOCK)
            };
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: if typed {
                    DXGI_FORMAT_R32_FLOAT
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
        for (i, (src, offset)) in sources.iter().enumerate() {
            device.CreateShaderResourceView(&src.texture, None, at(SRV + i));
            l.CopyTextureRegion(
                &src.location(),
                0,
                0,
                0,
                &src.buffer(&upload, *offset),
                None,
            );
            l.ResourceBarrier(&[transition(
                &src.texture,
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
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let words = [0u32, 0, 0, 0, 0, B as u32 * 32, 0, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.Dispatch(W as u32 / 16, H as u32 / 8, 1);
        for (i, dst) in targets.iter().enumerate() {
            l.ResourceBarrier(&[transition(
                &dst.texture,
                write,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            l.CopyTextureRegion(
                &dst.buffer(&back, i * REDUCTION * 16),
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
        let result = std::slice::from_raw_parts(ptr.cast::<Texel>(), COUNT).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
