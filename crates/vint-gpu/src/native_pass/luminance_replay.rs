//! Generated camera tiles for the bilateral luminance grid. The private
//! test uses the captured root and control, never any captured input pixels.
use super::{direct::LUMINANCE, probes::synthetic_root, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const NATIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/luminance.dxil"));
const TILE: usize = 64;
const BINS: usize = 32;
const INPUT: usize = 128;
// Leave guards in all three axes, including around the 60 by 34 dispatch.
const W: usize = 64;
const H: usize = 36;
const D: usize = BINS + 1;
const CELLS: usize = W * H * D;
const GUARD: u32 = 0xc040_0000;
const TABLE0: usize = 8;
const TABLE1: usize = 32;
const BIASES: usize = 128;
const BLOCK: usize = 256;
const GAIN: usize = 2 * BLOCK + 4;
const SHARED: usize = 606_783;
const EXPOSURE: usize = 3;
const SCENE: usize = 4;
const OVERLAY: usize = 5;
const GRID: usize = 6;
// The green term rounds to exactly 2 before the log2, between bins 15/16.
const SPLIT_GREEN: f32 = 2.795_638_8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Case {
    Black,
    White4k,
    Split,
    InfiniteGain,
    CoincidentLimits,
    Checker,
    Overlay,
    Curves,
    Inline,
}

const CASES: [Case; 9] = [
    Case::Black,
    Case::White4k,
    Case::Split,
    Case::InfiniteGain,
    Case::CoincidentLimits,
    Case::Checker,
    Case::Overlay,
    Case::Curves,
    Case::Inline,
];

impl Case {
    fn extent(self) -> [usize; 2] {
        match self {
            Self::White4k => [3840, 2160],
            Self::Black => [1, 1],
            Self::Checker => [65, 127],
            _ => [103, 77],
        }
    }

    fn groups(self) -> [usize; 2] {
        match self {
            Self::White4k => [60, 34],
            _ => [3, 3], // Including fully clipped groups.
        }
    }

    fn curves(self) -> bool {
        matches!(self, Self::Curves | Self::Inline)
    }

    fn words(self) -> Vec<u32> {
        let inline = self == Self::Inline;
        // The control reads the final bias word even for an inline address.
        let mut words = vec![
            0;
            if inline {
                BIASES + (1 << 21)
            } else {
                3 * BLOCK
            }
        ];
        let entry = |direct, at: usize| {
            if inline {
                0x8000_0000 | (at / 4) as u32
            } else {
                direct
            }
        };
        words[TABLE0 + 4] = entry(2, GAIN);
        words[BIASES + 2] = ((GAIN - 2 * BLOCK) * 4) as u32;
        words[GAIN] = match self {
            Self::InfiniteGain => f32::INFINITY,
            Self::Curves | Self::Inline => 0.875,
            _ => 1.0,
        }
        .to_bits();
        words[TABLE1..TABLE1 + 5].copy_from_slice(&[
            EXPOSURE as u32,
            SCENE as u32,
            OVERLAY as u32,
            GRID as u32,
            entry(1, BLOCK),
        ]);
        let mut rows = [[0.0f32; 4]; 15];
        if self.curves() {
            rows = [
                [0.125, 0.625, 0., 0.],
                [0.42, 0.33, 1.9, 2.4],
                [0., 0., 0., 0.81],
                [0.91, -0.22, 0.37, 0.96],
                [0.05, 0., 0., 1.65],
                [0.96, 0.72, 0.47, 0.09],
                [0.88, 1.06, 0.93, 0.19],
                [1.34, 0.99, 1.03, 0.08],
                [2.53, 2.18, 0.32, 0.71],
                [0.51, 0.27, 0.74, 0.68],
                [0.09, 0.75, 0.86, 0.93],
                [0.16, 1.27, 0.99, 1.37],
                [0.13, 1.56, 2.18, 0.32],
                [0.16, 0.31, 0.12, 0.37],
                [0.43, 0., 0., 0.],
            ];
        } else {
            // A unit floor makes both colour curves identically one.
            rows[14][0] = 1.;
            if self == Self::Overlay {
                rows[0][0] = 1.;
            }
        }
        for (dst, row) in words[BLOCK..].chunks_exact_mut(4).zip(rows) {
            dst.copy_from_slice(&row.map(f32::to_bits));
        }
        let [w, h] = self.extent();
        let step = if self == Self::White4k {
            [1. / w as f32, 1. / h as f32]
        } else {
            [1. / INPUT as f32; 2]
        };
        words[BLOCK + 60..BLOCK + 64].copy_from_slice(&[
            step[0].to_bits(),
            step[1].to_bits(),
            w as u32,
            h as u32,
        ]);
        words
    }

    fn texel(self, slot: usize, x: usize, y: usize) -> [f32; 4] {
        if slot == EXPOSURE {
            return match (x, y) {
                (2, 0) => [0.24, 0.58, 0.45, 0.],
                (3, 0) => [0.31, 0.69, 0.23, 0.],
                (4, 0) if self.curves() => [0., 0.125, 8., 0.],
                (4, 0) if self == Self::CoincidentLimits => [0., 1., 1., 0.],
                (4, 0) if self == Self::Split => [0., 1., 4., 0.],
                (4, 0) => [0., 1., 2., 0.],
                _ => [0.; 4],
            };
        }
        match self {
            Self::Black => [0.; 4],
            Self::White4k | Self::CoincidentLimits => [8.; 4],
            Self::Split => [0., SPLIT_GREEN, 0., 0.],
            // The red and blue terms must stay zero under infinite gain.
            // A plain IEEE product would pollute the luminance with NaN.
            Self::InfiniteGain => [0., 1., 0., 0.],
            Self::Checker => [if (x + y).is_multiple_of(2) { 8. } else { 0. }; 4],
            Self::Overlay => [if slot == OVERLAY { 8. } else { 0. }; 4],
            Self::Curves | Self::Inline => {
                let t = ((x * 137 + y * 73 + slot * 17) & 255) as f32 / 256.;
                [0.25 + 2. * t, 16. * t * t, 0.11 + 3. * t, 1.]
            }
        }
    }

    fn check(self, values: &[[u32; 4]]) -> Result<()> {
        ensure!(values.len() == CELLS);
        let [w, h] = self.extent();
        let [gx, gy] = self.groups();
        for y in 0..H {
            for x in 0..W {
                let width = w.saturating_sub(TILE * x).min(TILE);
                let height = h.saturating_sub(TILE * y).min(TILE);
                let area = width * height;
                let mut mass = 0.;
                let mut populated = 0;
                for z in 0..D {
                    let bits = values[(z * H + y) * W + x];
                    if x >= gx || y >= gy || z >= BINS {
                        ensure!(bits == [GUARD; 4], "{self:?} guard at {x},{y},{z}");
                        continue;
                    }
                    let [sum, count, b, a] = bits.map(f32::from_bits);
                    ensure!(
                        sum.is_finite() && sum == b && sum == a && count >= 0.,
                        "{self:?} invalid value at {x},{y},{z}: {bits:x?}"
                    );
                    mass += count;
                    populated += usize::from(count > 0.);
                    let n = area as f32;
                    let expected = match (self, z) {
                        (Self::Black | Self::CoincidentLimits, 0) => [0., n],
                        (Self::Overlay | Self::White4k | Self::InfiniteGain, 31) => [n, n],
                        (Self::Split, 15 | 16) => [n * 0.5; 2],
                        (Self::Checker, 0) => [0., (area / 2) as f32],
                        (Self::Checker, 31) => [area.div_ceil(2) as f32; 2],
                        (Self::Curves | Self::Inline, _) if area != 0 => continue,
                        _ => [0.; 2],
                    };
                    ensure!(
                        [sum, count] == expected,
                        "{self:?} grid {x},{y},{z} got {sum},{count} expected {expected:?}"
                    );
                }
                // Each pair of fractional weights contributes 511 or 512
                // integer units after independent truncation.
                if x < gx && y < gy {
                    let n = area as f32;
                    ensure!(
                        (n * (511. / 512.)..=n).contains(&mass),
                        "{self:?} mass {mass} for {n}"
                    );
                    if self.curves() && area == TILE * TILE {
                        ensure!(populated >= 16, "curves only reached {populated} slices");
                    }
                }
            }
        }
        Ok(())
    }
}

#[test]
fn histogram_ownership_and_order() {
    assert_eq!(0.7154f32 * SPLIT_GREEN, 2.);
    let mut owner = [None; TILE * BINS];
    for lane in 0..64 {
        for bin in 0..32 {
            let address = (bin * 65) ^ lane;
            assert_eq!(address / 64, bin);
            assert!(owner[address].replace((lane, bin)).is_none());
        }
    }
    for y in 0..8 {
        for x in 0..8 {
            let old_row = 8 * x + y;
            let lane = (old_row % 8) * 8 + old_row / 8;
            assert_eq!(lane, 8 * y + x);
            for bin in 0..32 {
                assert_eq!(owner[(bin * 65) ^ lane], Some((lane, bin)));
            }
        }
    }
}

#[test]
#[ignore = "requires D3D12 wave64, no title files"]
fn synthetic_luminance() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxAnisotropy: 1,
        MaxLOD: 12.,
        ..Default::default()
    };
    let root = synthetic_root(&h.device, &[sampler])?;
    replay(h, &root, None)
}

#[test]
#[ignore = "requires D3D12 wave64 and private VINT_NATIVE_LUMINANCE_DIR"]
fn luminance_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_LUMINANCE_DIR")
            .context("private compute analysis directory")?,
    );
    let (bytes, original) = LUMINANCE.read_control(&dir)?;
    let h = host().context("D3D12 adapter")?;
    // SAFETY: The pinned signature bytes outlive creation.
    let root = unsafe { h.device.CreateRootSignature(0, &bytes)? };
    let control = super::companion(&h.device, &root, &original, "luminance control")
        .context("control PSO")?;
    replay(h, &root, Some(&control))
}

fn replay(
    h: &Host,
    root: &ID3D12RootSignature,
    control: Option<&ID3D12PipelineState>,
) -> Result<()> {
    let pso =
        super::companion(&h.device, root, NATIVE, "native luminance").context("native PSO")?;
    let mut curves = None;
    for case in CASES {
        let actual = dispatch(h, root, &pso, case)?;
        case.check(&actual)?;
        if let Some(control) = control {
            let expected = dispatch(h, root, control, case)?;
            case.check(&expected)?;
            for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
                ensure!(
                    a == b,
                    "{case:?} ({},{},{}) {a:x?} expected {b:x?}",
                    i % W,
                    i / W % H,
                    i / (W * H)
                );
            }
        }
        if case == Case::Curves {
            curves = Some(actual);
        } else if case == Case::Inline {
            ensure!(
                curves.as_ref() == Some(&actual),
                "inline constants or gain differ"
            );
        }
        println!(
            "{case:?} passed all slices and guards, control compared={}",
            control.is_some()
        );
    }
    Ok(())
}

fn volume(device: &ID3D12Device) -> Result<Surface> {
    let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    let mut texture = None;
    // SAFETY: A single mip contains all slices, including the guard.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                Width: W as u64,
                Height: H as u32,
                DepthOrArraySize: D as u16,
                MipLevels: 1,
                Format: format,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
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
        texture: texture.context("luminance grid")?,
        footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: format,
            Width: W as u32,
            Height: H as u32,
            Depth: D as u32,
            RowPitch: (16 * W) as u32,
        },
    })
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
) -> Result<Vec<[u32; 4]>> {
    let device = &h.device;
    let mut data = case.words();
    let mut inputs = Vec::new();
    for slot in [EXPOSURE, SCENE, OVERLAY] {
        let (w, h) = if slot == EXPOSURE {
            (16, 2)
        } else {
            (INPUT, INPUT)
        };
        let texture = Surface::with_format(
            device,
            w as u32,
            h as u32,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
            16,
            D3D12_RESOURCE_FLAG_NONE,
        )?;
        let offset = data.len() * 4;
        ensure!(offset % 512 == 0 && texture.bytes() == w * h * 16);
        for y in 0..h {
            for x in 0..w {
                data.extend(case.texel(slot, x, y).map(f32::to_bits));
            }
        }
        inputs.push((slot, texture, offset));
    }
    let grid = volume(device)?;
    let offset = data.len() * 4;
    ensure!(offset % 512 == 0 && grid.bytes() * D == CELLS * 16);
    data.resize(data.len() + 4 * CELLS, GUARD);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("luminance upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (16 * CELLS) as u64)
        .context("luminance readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: All buffer ranges and heap slots fit their allocations.
    // Aligned footprints include every 3D slice. All resources and the
    // descriptor heap remain live through synchronous execution.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let inline = case == Case::Inline;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if inline { SHARED + 1 } else { GRID + 1 } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let first = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |index: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: first + index * step,
        };
        for i in (0..EXPOSURE).chain(inline.then_some(SHARED)) {
            let (base, size) = if i == SHARED {
                (0, 3 * BLOCK)
            } else {
                (i * BLOCK, BLOCK)
            };
            let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: base as u64,
                        NumElements: size as u32,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(&upload, Some(&raw), at(i));
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        for (slot, t, src) in &inputs {
            device.CreateShaderResourceView(&t.texture, None, at(*slot));
            l.CopyTextureRegion(&t.location(), 0, 0, 0, &t.buffer(&upload, *src), None);
            l.ResourceBarrier(&[transition(
                &t.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        device.CreateUnorderedAccessView(&grid.texture, None, None, at(GRID));
        l.CopyTextureRegion(
            &grid.location(),
            0,
            0,
            0,
            &grid.buffer(&upload, offset),
            None,
        );
        l.ResourceBarrier(&[transition(&grid.texture, copy, write)]);
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let words = [
            0u32,
            0,
            0,
            0,
            (TABLE0 * 32) as u32,
            (TABLE1 * 32) as u32,
            0,
            0,
        ];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        let [x, y] = case.groups();
        l.Dispatch(x as u32, y as u32, 1);
        l.ResourceBarrier(&[transition(
            &grid.texture,
            write,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        l.CopyTextureRegion(&grid.buffer(&back, 0), 0, 0, 0, &grid.location(), None);
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<[u32; 4]>(), CELLS).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
