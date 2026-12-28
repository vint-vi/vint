//! Both scene rejection UAVs on synthetic inputs, including the bit pattern
//! of the material-history plane. The control uses the captured DXIL and root.
use super::{direct::DISOCCLUSION, probes::synthetic_root, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/disocclusion.dxil"));
const W: usize = 32;
const H: usize = 16;
const STRIDE: usize = W + 16;
const COUNT: usize = STRIDE * (H + 8);
const B: usize = 32;
const BIASES: usize = 256;
const BLOCK: usize = 512;
const SHARED: usize = 606_783;
const LAST_SHIFT: usize = 2_097_151;
const POISON: u32 = (-27.0f32).to_bits();
type Texel = [u32; 4];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    Stable,
    Cut,
    Depth,
    Saturate,
    Tie,
    Below,
    Above,
    Outside,
    Clip,
    Tap(usize),
    Inline,
    Capped,
    Short,
    Stress(u32),
}

const CASES: [Case; 16] = [
    Case::Stable,
    Case::Cut,
    Case::Depth,
    Case::Saturate,
    Case::Tie,
    Case::Below,
    Case::Above,
    Case::Outside,
    Case::Clip,
    Case::Tap(0),
    Case::Tap(1),
    Case::Tap(2),
    Case::Tap(3),
    Case::Inline,
    Case::Capped,
    Case::Short,
];

impl Case {
    fn inline(self) -> bool {
        matches!(self, Self::Inline | Self::Capped)
    }

    fn words(self) -> Vec<u32> {
        let mut data = vec![0; 3 * BLOCK];
        for k in 1..=7 {
            data[B + k] = (k + 2) as u32;
        }
        let shift = if let Self::Stress(seed) = self {
            (seed % 4) as usize
        } else {
            3
        };
        data[BIASES + 1] = (shift * 4) as u32;
        data[BIASES + 2] = 12; // ignored for ordinary, non-raw B[8]
        let (projection, settings) = if self.inline() {
            let raw = BLOCK + 8;
            let params = 2 * BLOCK + 16;
            data[B] = if self == Self::Capped {
                0x8fff_ffff
            } else {
                0x8000_0000 | (raw / 4) as u32
            };
            data[B + 8] = 0x8000_0000 | (params / 4) as u32;
            // The control reads the shift even when the view is inline.
            data.resize(BIASES + LAST_SHIFT + 1, 0);
            data[BIASES + LAST_SHIFT] = 28;
            (raw, params)
        } else {
            data[B] = 1;
            data[B + 8] = 2;
            (BLOCK + shift, 2 * BLOCK)
        };
        let (scale, plane, threshold): (f32, f32, f32) = match self {
            Self::Saturate => (8., 0.5, 1.),
            Self::Short => (1., 3., 0.25),
            Self::Stress(seed) => (
                0.125 + (seed % 13) as f32 / 8.,
                0.03125 + (seed % 9) as f32 / 16.,
                (seed % 23) as f32 / 32.,
            ),
            _ => (1., 0.5, 0.25),
        };
        data[projection + 2] = scale.to_bits();
        data[projection + 3] = plane.to_bits();
        let [w, h] = match self {
            Self::Clip => [29., 13.],
            Self::Stress(seed) if seed % 3 != 0 => [31. - (seed % 5) as f32, 13.],
            _ => [W as f32, H as f32],
        };
        data[settings..settings + 4]
            .copy_from_slice(&[w, h, w.recip(), h.recip()].map(f32::to_bits));
        data[settings + 5] = threshold.to_bits();
        data
    }

    fn material(self, x: usize, y: usize) -> u32 {
        match self {
            Self::Cut => 2,
            Self::Stress(seed) => ((x as u32) ^ (y as u32 * 7) ^ seed) & 255,
            _ => 5,
        }
    }

    fn mask(self, x: usize, y: usize) -> u32 {
        let mut mask = if x == 0 || y == 0 || x + 1 == W || y + 1 == H {
            8
        } else {
            0
        };
        for j in y.saturating_sub(1)..=(y + 1).min(H - 1) {
            for i in x.saturating_sub(1)..=(x + 1).min(W - 1) {
                mask |= match self.material(i, j) % 8 {
                    1 | 5 => 1,
                    2 => 4,
                    _ => 8,
                };
            }
        }
        mask
    }

    // Depth, material, prior mask, motion and prior depth in B[1..=5].
    fn sample(self, x: usize, y: usize, history: Option<&[Texel]>) -> [[u32; 2]; 5] {
        let mut depth = 0.75f32;
        let mut old = 0.75f32;
        let mut previous = 1;
        let mut motion = [0f32; 2];
        match self {
            Self::Stable => {}
            Self::Cut => previous = 0,
            Self::Depth | Self::Saturate | Self::Inline | Self::Capped | Self::Short => old = 0.25,
            Self::Tie => {
                // Left-bottom wins before centre-top when their depths tie.
                depth = if matches!((x, y), (6, 8) | (7, 6)) {
                    0.75
                } else {
                    0.5
                };
                motion[0] = if (x, y) == (6, 8) { 0.25 } else { 0.75 };
                previous = x as u32 & 1;
            }
            Self::Below | Self::Above => {
                motion[0] = f32::from_bits(0.01f32.to_bits() + u32::from(self == Self::Above));
                previous = x as u32 & 1;
            }
            Self::Outside => motion = [-128.25, 93.5],
            Self::Clip => {
                if x >= 29 || y >= 13 {
                    depth = 0.9375;
                    motion = [80., 80.];
                }
            }
            Self::Tap(i) => {
                motion = [0.25, 0.375];
                if (x, y) == (7 + (i & 1), 7 + (i >> 1)) {
                    old = 0.25;
                }
            }
            Self::Stress(seed) => {
                let mut state =
                    (seed + 1).wrapping_mul(0x9e37_79b9) ^ ((x as u32) << 16) ^ y as u32;
                let mut next = || {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    (state >> 8) as f32 / 16_777_216.
                };
                depth = next();
                old = next();
                motion = [next() * 8. - 4., next() * 8. - 4.];
                previous = (next() * 16.) as u32;
            }
        }
        let mask = history.map_or(previous, |last| last[y * STRIDE + x][0]);
        [
            [depth.to_bits(), 0],
            [0xdead_beef, self.material(x, y)],
            [mask, 0],
            motion.map(f32::to_bits),
            [old.to_bits(), 0],
        ]
    }

    fn check(self, result: &[Texel]) -> Result<()> {
        ensure!(result.len() == 2 * COUNT);
        let mut partial = 0usize;
        for i in 0..COUNT {
            let (x, y) = (i % STRIDE, i / STRIDE);
            let mask = result[i];
            let weight = result[i + COUNT];
            if x >= W || y >= H {
                ensure!(
                    mask == [POISON; 4] && weight == [POISON; 4],
                    "guard at ({x},{y})"
                );
                continue;
            }
            ensure!(mask == [self.mask(x, y); 4], "mask {mask:x?} at ({x},{y})");
            let w = f32::from_bits(weight[0]);
            ensure!(
                weight == [weight[0]; 4] && (0.0..=1.000_000_3).contains(&w),
                "weight {weight:x?} at ({x},{y})"
            );
            if w > 0.0 && w < 1.0 {
                partial += 1;
            }
            let expected = match self {
                Self::Stable | Self::Capped | Self::Saturate => Some(0.0),
                Self::Cut | Self::Depth | Self::Inline | Self::Outside | Self::Short => Some(1.0),
                Self::Clip if (x, y) == (28, 12) => Some(0.0),
                Self::Below if (x, y) == (7, 7) => Some(0.0),
                Self::Above if (x, y) == (7, 7) => {
                    ensure!((0.009..0.011).contains(&w), "missed motion cutoff {w}");
                    None
                }
                Self::Tie if (x, y) == (7, 7) => Some(0.25),
                Self::Tap(t) if (x, y) == (7, 7) => Some([0.46875, 0.15625, 0.28125, 0.09375][t]),
                _ => None,
            };
            if let Some(v) = expected {
                ensure!(w == v, "expected {v}, got {w} at ({x},{y})");
            }
        }
        if matches!(self, Self::Stress(_)) {
            ensure!(partial > 0, "no fractional history");
        }
        Ok(())
    }
}

#[test]
fn disocclusion_inputs_cover_material_edges_and_shifted_cameras() {
    assert_eq!(Case::Stable.mask(7, 7), 1);
    assert_eq!(Case::Stable.mask(0, 3), 9);
    assert_eq!(Case::Cut.mask(W - 1, H - 1), 12);
    for seed in 0..4 {
        let c = Case::Stress(seed);
        let words = c.words();
        assert_eq!(words[BIASES + 1], 4 * seed);
        assert_eq!(words[BIASES + 2], 12);
        assert_eq!(
            words[BLOCK + seed as usize + 2],
            (0.125 + seed as f32 / 8.).to_bits()
        );
        assert_eq!(c.mask(6, 9), 13);
    }
    for tap in 0..4 {
        let c = Case::Tap(tap);
        for i in 0..4 {
            let sample = c.sample(7 + i % 2, 7 + i / 2, None);
            assert_eq!(sample[4][0] == 0.25f32.to_bits(), i == tap);
        }
    }
}

#[test]
#[ignore = "requires D3D12"]
fn synthetic_disocclusion() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let root = synthetic_root(&h.device, &[])?;
    replay(h, &root, None)
}

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_DISOCCLUSION_DIR"]
fn disocclusion_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_DISOCCLUSION_DIR").context("private analysis directory")?,
    );
    let (signature, original) = DISOCCLUSION.read_control(&dir)?;
    let h = host().context("D3D12 adapter")?;
    // SAFETY: The pinned blob remains live until creation returns.
    let root = unsafe { h.device.CreateRootSignature(0, &signature)? };
    let control = super::companion(&h.device, &root, &original, "translated disocclusion")
        .context("control PSO")?;
    replay(h, &root, Some(&control))
}

fn replay(
    h: &Host,
    root: &ID3D12RootSignature,
    control: Option<&ID3D12PipelineState>,
) -> Result<()> {
    let native =
        super::companion(&h.device, root, CODE, "native disocclusion").context("native PSO")?;
    let seeds = if control.is_some() { 128 } else { 8 };
    let mut failures = 0;
    let mut last = None;
    // The final six frames consume the preceding frame's mask bits via
    // a uint view. Each frame's unmodified control is compared first.
    for (frame, case) in CASES
        .into_iter()
        .chain((0..seeds + 6).map(Case::Stress))
        .enumerate()
    {
        let linked = frame >= CASES.len() + seeds as usize;
        let inputs = if linked { last.as_deref() } else { None };
        let actual = dispatch(h, root, &native, case, inputs)?;
        if let Some(control) = control {
            let expected = dispatch(h, root, control, case, inputs)?;
            for plane in 0..2 {
                let base = plane * COUNT;
                let mut delta = (0..COUNT).filter(|&i| actual[base + i] != expected[base + i]);
                if let Some(i) = delta.next() {
                    if failures < 12 {
                        println!(
                            "{case:?} B[{}] changed {} at ({},{}) control {:x?} native {:x?}",
                            6 + plane,
                            1 + delta.count(),
                            i % STRIDE,
                            i / STRIDE,
                            expected[base + i],
                            actual[base + i]
                        );
                    }
                    failures += 1;
                }
            }
            case.check(&expected)
                .with_context(|| format!("control {case:?}"))?;
        }
        case.check(&actual)
            .with_context(|| format!("native {case:?}"))?;
        last = Some(actual);
    }
    ensure!(failures == 0, "{failures} disocclusion comparisons failed");
    println!(
        "Both rejection planes checked on {} fixtures, {seeds} seeds and six linked masks",
        CASES.len()
    );
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    history: Option<&[Texel]>,
) -> Result<Vec<Texel>> {
    let device = &h.device;
    let mut data = case.words();
    let mut sources = Vec::new();
    let formats = [
        (DXGI_FORMAT_R32_FLOAT, 1),
        (DXGI_FORMAT_R32G32_UINT, 2),
        (DXGI_FORMAT_R32_UINT, 1),
        (DXGI_FORMAT_R32G32_FLOAT, 2),
        (DXGI_FORMAT_R32_FLOAT, 1),
    ];
    for (plane, (format, components)) in formats.into_iter().enumerate() {
        let src = Surface::with_format(
            device,
            W as u32,
            H as u32,
            format,
            (4 * components) as u32,
            D3D12_RESOURCE_FLAG_NONE,
        )?;
        let pitch = src.footprint.RowPitch as usize / 4;
        let offset = data.len();
        ensure!(pitch >= W * components && (offset * 4).is_multiple_of(512));
        for y in 0..H {
            for x in 0..W {
                let texel = case.sample(x, y, history)[plane];
                data.extend_from_slice(&texel[..components]);
            }
            data.resize(offset + (y + 1) * pitch, POISON);
        }
        sources.push((src, offset * 4));
    }
    let mut targets = Vec::new();
    for _ in 0..2 {
        let dst = Surface::new(device, STRIDE as u32, (H + 8) as u32, true)?;
        ensure!(dst.bytes() == COUNT * 16);
        targets.push(dst);
    }
    let poison = data.len() * 4;
    ensure!(poison.is_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize));
    data.resize(data.len() + COUNT * 4, POISON);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("disocclusion upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (COUNT * 32) as u64)
        .context("disocclusion readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: The upload covers every footprint including row padding.
    // Resources and descriptor heap stay live until synchronous completion.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if case.inline() { SHARED + 1 } else { 10 } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        for i in (0..3).chain(case.inline().then_some(SHARED)) {
            let (base, length) = match i {
                SHARED => (0, 3 * BLOCK),
                // Only the +8 field fits after a twelve-byte shift. The
                // poisoned coefficient immediately beyond must read zero.
                1 if case == Case::Short => (BLOCK, 6),
                _ => (i * BLOCK, BLOCK),
            };
            let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: base as u64,
                        NumElements: length as u32,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(&upload, Some(&raw), at(i));
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        for (i, (src, offset)) in sources.iter().enumerate() {
            device.CreateShaderResourceView(&src.texture, None, at(3 + i));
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
        for (i, target) in targets.iter().enumerate() {
            device.CreateUnorderedAccessView(&target.texture, None, None, at(8 + i));
            l.CopyTextureRegion(
                &target.location(),
                0,
                0,
                0,
                &target.buffer(&upload, poison),
                None,
            );
            l.ResourceBarrier(&[transition(&target.texture, copy, write)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let words = [0u32, 0, 0, 0, 0, (B * 32) as u32, 0, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.Dispatch(W as u32 / 8, H as u32 / 8, 1);
        for (i, target) in targets.iter().enumerate() {
            l.ResourceBarrier(&[transition(
                &target.texture,
                write,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            l.CopyTextureRegion(
                &target.buffer(&back, i * COUNT * 16),
                0,
                0,
                0,
                &target.location(),
                None,
            );
        }
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<Texel>(), COUNT * 2).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
