//! Private translated gather PSOs, synthetic inputs only. Exercise the
//! original root layout and the two different tile-list starting indices.
use super::replay::Surface;
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const ROOT: &str = "4ab235d87a27eb6e7ebacad56fec6b013d5fb6069478452946b6c896bc01827f";
const PREFETCH: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/prefetch_gather0.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/prefetch_gather1.dxil")),
];
const PROGRAMS: [(&str, &str, &[u8]); 2] = [
    (
        "2dc364df5d3278b8-161ae5cd46219363f3d4d00944400f9e",
        "50cc28bf69d18fb8648abb12d88505d41ce89c893ca7318e1e5434f0666d7fc3",
        include_bytes!(concat!(env!("OUT_DIR"), "/gather0.dxil")),
    ),
    (
        "940c2635dc1312f4-5151b0e7e721142fad98111546482e7d",
        "6ddb6de32b49efa536d465c16e8fbf482ac53bcf44b00febc90b774a7e72b77c",
        include_bytes!(concat!(env!("OUT_DIR"), "/gather1.dxil")),
    ),
];

// Each of two 16x16 tiles includes pixels outside an odd 29x13 viewport.
// The half-size output uses the same backing extent to catch stray writes.
const WIDTH: usize = 32;
const HEIGHT: usize = 16;
const W: usize = 29;
const H: usize = 13;
const TARGETS: usize = 6;
const PIXELS: usize = WIDTH * HEIGHT;
const SENTINEL: [u32; 4] = [0xc040_0000; 4];
const TABLE1: usize = 128;
const BIASES: usize = 256;
const BLOCK: usize = 1024; // words per raw view, including padding
const UAV: usize = 15;
const SHARED_VIEW: usize = 606_783;
const NULL_VIEW: usize = 999_999;
const LAST_BIAS: usize = 2_097_151;

#[derive(Clone, Copy, Debug)]
struct Case {
    list: usize,
    checker: bool,
    packed: bool,
    active: bool,
    inline: bool,
    gradient: bool,
    layered: bool,
}

impl Case {
    fn depth(self, x: usize, y: usize) -> f32 {
        if self.active && !(x + 3 * y).is_multiple_of(5) {
            0.5
        } else {
            0.
        }
    }

    fn specular(self, x: usize) -> u32 {
        // Exercise both lobes together and separately, including untouched
        // UAV 2 pixels next to writes. Leave every fourth pixel disabled.
        if self.active {
            ((x as u32) & 3) << 2
        } else {
            0
        }
    }

    fn groups(self) -> u32 {
        if self.checker { 8 } else { 16 }
    }

    // Leave the first group of the first tile out. This exposes a
    // wrong list base even if both lists cover the same viewport.
    fn covered(self, x: usize, y: usize) -> bool {
        let first = x / 16 == self.list && x % 16 < 8 && y < if self.checker { 8 } else { 4 };
        !first && x < W && y < H && (!self.checker || x % 2 == y % 2)
    }

    fn check(self, actual: &[[u32; 4]]) -> Result<()> {
        let mut lit = 0;
        let mut probe_states = [false; 2];
        let mut first = None;
        let mut varied = false;
        for (i, &value) in actual.iter().enumerate() {
            let output = i / PIXELS;
            let scale = if output == 5 { 2 } else { 1 };
            let x = (i % WIDTH) * scale;
            let y = (i % PIXELS / WIDTH) * scale;
            let diffuse = output == 3 + usize::from(self.packed);
            let foreground = self.depth(x, y) != 0.;
            let written = self.covered(x, y)
                && (diffuse
                    || (foreground
                        && (matches!(output, 0 | 1 | 5)
                            || (output == 2 && self.specular(x) & 8 != 0))));
            ensure!(
                written == (value != SENTINEL),
                "{self:?} UAV {output} ({x},{y}) expected write={written}, got {value:x?}"
            );
            if written && output == 0 {
                // Metadata bit 7 distinguishes zero-weight fallback.
                probe_states[((value[0] >> 7) & 1) as usize] = true;
            }
            if written && output == 2 && self.gradient {
                varied |= *first.get_or_insert(value) != value;
                ensure!(
                    value[2] == 1f32.to_bits() && value[3] == 0,
                    "{self:?} invalid atlas sample ({x},{y}): {value:x?}"
                );
            } else if written && output == 2 {
                ensure!(
                    value == [0.25f32.to_bits(), 0.5f32.to_bits(), 1f32.to_bits(), 0],
                    "{self:?} second specular ({x},{y}): {value:x?}"
                );
            }
            if written && diffuse {
                if foreground {
                    lit += usize::from(value[0] != 0);
                } else {
                    ensure!(value == [0; 4], "{self:?} missed clear ({x},{y})");
                }
            }
        }
        ensure!(!self.active || lit > 0, "{self:?} produced no radiance");
        ensure!(
            !self.layered || probe_states == [true, true],
            "{self:?} missing weighted or fallback probes"
        );
        ensure!(
            !self.gradient || varied,
            "{self:?} constant specular output"
        );
        Ok(())
    }

    fn inputs(self) -> Vec<u32> {
        let mut data = vec![0u32; 11 * BLOCK];
        // Descriptor heap slots 1..9 are raw SRVs. Table 0 names the
        // shared scene, table 1 the per-dispatch inputs and six UAVs.
        for (entry, slot) in [
            (123, 2),
            (28, 5),
            (31, 7),
            (23, 6),
            (35, 9),
            (33, 8),
            (51, 7),
            (46, 11),
            (48, 11),
            (86, 12),
            (56, 14),
            (58, 14),
        ] {
            data[entry] = slot;
        }
        for entry in [94, 52, 107, 100, 92, 79, 70, 78, 113, 95] {
            data[entry] = 13;
        }
        for (entry, slot) in [
            (0, 11),
            (1, 10),
            (3, 4),
            (4, 11),
            (5, 13),
            (8, 14),
            (10, 13),
            (17, 3),
            (18, 1),
        ] {
            data[TABLE1 + entry] = slot;
        }
        for i in 0..TARGETS {
            data[TABLE1 + 11 + i] = (UAV + i) as u32;
        }
        data[TABLE1 + 8] = (UAV + TARGETS) as u32;
        data[79] = (UAV + TARGETS + 1) as u32;
        let screen = [W as f32, H as f32, 1. / W as f32, 1. / H as f32].map(f32::to_bits);
        data[BLOCK + 4..][..4].copy_from_slice(&screen);
        data[BLOCK + 11] = self.packed as u32;
        data[BLOCK + 500 / 4] = 1; // probe layers
        data[BLOCK + 504 / 4] = self.checker as u32;
        data[2 * BLOCK + 2764 / 4] = 1f32.to_bits();
        // Ordinary cameras use a byte shift. Inline records encode a
        // 16-byte offset into a shared raw view, including the dimensions
        // used by gather 1 to find the second tile list.
        let camera = 4 * BLOCK + if self.inline { 4 } else { 1 };
        if self.inline {
            let shared = |word: usize| 0x8000_0000 | (word / 4) as u32;
            data[TABLE1 + 18] = shared(BLOCK);
            data[TABLE1 + 3] = shared(camera);
            // The original dispatch reads the clamped bias before
            // selecting the inline offset. Keep the root SRV in bounds
            // and make an accidental use of this bias observable.
            data.resize(BIASES + LAST_BIAS + 1, 0);
            data[BIASES + LAST_BIAS] = 12;
        } else {
            data[BIASES + 4] = 4;
        }
        data[camera + 2] = 1f32.to_bits();
        data[camera + 12] = 1f32.to_bits();
        if self.gradient {
            // Vary the ray across both axes and sample a genuine 8x8 tile.
            data[camera + 4] = 0.25f32.to_bits();
            data[camera + 8] = 0.25f32.to_bits();
            data[5 * BLOCK + 1812 / 4..][..2]
                .copy_from_slice(&[1. / WIDTH as f32, 1. / HEIGHT as f32].map(f32::to_bits));
        }
        data[camera + 17..][..4].copy_from_slice(&screen);
        data[5 * BLOCK + 1796 / 4..][..3].copy_from_slice(&[1, 1, 32]);
        data[5 * BLOCK + 1952 / 4] = 1f32.to_bits();
        data[6 * BLOCK..][..2].fill(1f32.to_bits());
        // One front-facing probe at the synthetic surface's linear depth.
        // With zero normal map samples the decoded normal points down -Z.
        // The negative Z first-order SH coefficient yields nonzero irradiance.
        data[8 * BLOCK + 4..][..2].copy_from_slice(&[0xb400_b800, 0x0000_b000]);
        data[9 * BLOCK..][..3].copy_from_slice(&[14 | (6 << 13), 2f32.to_bits(), 0x008080]);
        if self.layered {
            // Distinguish the four cell addresses, continuation and end
            // records. Back-facing probes can only contribute as fallback.
            data[BLOCK + 500 / 4] = 3;
            data[5 * BLOCK + 1796 / 4..][..3].copy_from_slice(&[4, 2, 8]);
            for i in 0..24 {
                let cell = i % 8;
                let xy = (cell % 4 * 8 + 3) | ((cell / 4 * 8 + 3) << 13);
                let link = if i % 3 != 0 { 1 << 31 } else { 0 };
                let z = if matches!(i, 2 | 9) { -1f32 } else { 2f32 };
                let normal = if cell % 4 < 2 { 0xff8080 } else { 0x008080 };
                data[9 * BLOCK + i * 3..][..3].copy_from_slice(&[
                    xy as u32 | link,
                    z.to_bits(),
                    normal,
                ]);
                data[8 * BLOCK + i * 14 + 4..][..2]
                    .copy_from_slice(&[0xb400_b800 + 16 * i as u32, 0x0000_b000]);
            }
        }
        for (i, tile) in [0, 16, 16, 0].into_iter().enumerate() {
            data[10 * BLOCK + i * 4] = tile;
        }
        data
    }
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn synthetic_gathers() -> Result<()> {
    synthetic(false)
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn native_compact_gathers() -> Result<()> {
    synthetic(true)
}

fn synthetic(compact: bool) -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    // Use both flat and varying atlases with typed null auxiliary views.
    let samplers = [0, 1].map(|reg| D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        MaxAnisotropy: 1,
        MaxLOD: f32::MAX,
        ShaderRegister: reg,
        ..Default::default()
    });
    let root = super::probes::synthetic_root(&h.device, &samplers)?;
    for (list, (stem, _, code)) in PROGRAMS.into_iter().enumerate() {
        let candidate =
            super::companion(&h.device, &root, code, "synthetic gather").context("gather PSO")?;
        let prefetch = super::companion(&h.device, &root, PREFETCH[list], "prefetch gather")
            .context("prefetch gather PSO")?;
        let shared: [&[u8]; 2] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/shared_gather0.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/shared_gather1.dxil")),
        ];
        let shared = super::companion(&h.device, &root, shared[list], "V7 gather")
            .context("V7 gather PSO")?;
        let passes = [false, true].map(|prefetch| {
            compact
                .then(|| {
                    super::compact::Pass::fixture_variant(
                        &h.device,
                        &stem[..16],
                        &samplers,
                        prefetch,
                    )
                })
                .transpose()
        });
        let [standard, shifted] = passes;
        let passes = [standard?, shifted?];
        for (checker, layered) in [(false, false), (true, false), (false, true), (true, true)] {
            let case = Case {
                list,
                checker,
                packed: checker,
                active: true,
                inline: false,
                gradient: checker && !layered,
                layered,
            };
            let whole = dispatch(h, &root, &candidate, case, false)?;
            case.check(&whole)?;
            let split = dispatch(h, &root, &candidate, case, true)?;
            ensure!(whole == split, "split changed gather output: {case:?}");
            for split in [false, true] {
                let actual = dispatch(h, &root, &shared, case, split)?;
                ensure!(whole == actual, "V7 mismatch, split={split}: {case:?}");
                let actual = dispatch(h, &root, &prefetch, case, split)?;
                ensure!(
                    whole == actual,
                    "prefetch mismatch, split={split}: {case:?}"
                );
            }
            for pass in passes.iter().flatten() {
                for inline in [false, true] {
                    let case = Case { inline, ..case };
                    let actual = dispatch_with(h, &root, &candidate, case, true, Some(pass))?;
                    ensure!(whole == actual, "compact split gather mismatch: {case:?}");
                }
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires D3D12 SM 6.6 and private VINT_NATIVE_GATHER_DIR"]
fn gather_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_GATHER_DIR").context("private gather analysis directory")?,
    );
    let h = host().context("D3D12 adapter")?;
    for (list, (stem, digest, native)) in PROGRAMS.into_iter().enumerate() {
        let (stem, digest) = if dir.join(stem).with_extension("dxil").exists() {
            (stem, digest)
        } else if list == 0 {
            (
                "2dc364df5d3278b8-e7eec5bba82214d888348489cb18ec02",
                "644049e15ecd9e818c3650e0be42f285fde42e87ac4fbbfacb3336001f988536",
            )
        } else {
            (
                "940c2635dc1312f4-3f73ad7642ae2b0083123c312fd390fc",
                "eb992936ef0e4c062a1fb341ae2c52ca53899f9d9e81029df4acb0a94923927d",
            )
        };
        let read = |ext: &str, hash: &str| -> Result<Vec<u8>> {
            let path = dir.join(stem).with_extension(ext);
            vint_core::ensure_outside_repo(&path)?;
            let data = std::fs::read(path)?;
            ensure!(
                blake3::hash(&data).to_hex().as_str() == hash,
                "unexpected {stem} {ext}"
            );
            Ok(data)
        };
        let signature = read("rootsig", ROOT)?;
        let code = read("dxil", digest)?;
        ensure!(code != native, "native gather equals control");
        // SAFETY: The pinned bytes live through root creation.
        let root = unsafe { h.device.CreateRootSignature(0, &signature)? };
        let create = |shader| {
            super::companion(&h.device, &root, shader, "gather replay").context("gather PSO")
        };
        let control = create(&code)?;
        let candidate = create(native)?;
        let prefetch = create(PREFETCH[list])?;
        for (checker, packed, active, inline, gradient, layered) in [
            (false, false, false, false, false, false),
            (true, true, false, false, false, false),
            (false, false, true, false, false, false),
            (true, true, true, false, false, false),
            (false, true, true, true, false, false),
            (false, false, true, false, true, false),
            (true, true, true, true, true, false),
            (false, false, true, false, false, true),
            (true, true, true, true, false, true),
        ] {
            let case = Case {
                list,
                checker,
                packed,
                active,
                inline,
                gradient,
                layered,
            };
            let expected = dispatch(h, &root, &control, case, false)?;
            case.check(&expected)?;
            let actual = dispatch(h, &root, &candidate, case, true)?;
            case.check(&actual)?;
            let ahead = dispatch(h, &root, &prefetch, case, true)?;
            ensure!(ahead == actual, "prefetch changed gather output: {case:?}");
            for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
                ensure!(
                    a == b,
                    "{case:?} UAV {} ({},{}): {a:x?} expected {b:x?}",
                    i / PIXELS,
                    i % WIDTH,
                    i % PIXELS / WIDTH
                );
            }
            println!("{case:?} all six outputs and guards matched bitwise");
        }
    }
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    split: bool,
) -> Result<Vec<[u32; 4]>> {
    dispatch_with(h, root, pso, case, split, None)
}

fn dispatch_with(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    split: bool,
    compact: Option<&super::compact::Pass>,
) -> Result<Vec<[u32; 4]>> {
    let device = &h.device;
    let surface = |write| Surface::new(device, WIDTH as u32, HEIGHT as u32, write);
    let depth = surface(false)?;
    let flags = Surface::flags(device, WIDTH as u32, HEIGHT as u32)?;
    let atlas = surface(true)?;
    let outputs = (0..TARGETS)
        .map(|_| surface(true))
        .collect::<Result<Vec<_>>>()?;
    let mut data = case.inputs();
    let depth_at = data.len() * 4;
    let pitch = depth.bytes() / HEIGHT / 4;
    for y in 0..HEIGHT {
        let start = data.len();
        data.resize(start + pitch, 0);
        for x in 0..WIDTH {
            data[start + x] = case.depth(x, y).to_bits();
        }
    }
    let flags_at = data.len() * 4;
    for i in 0..PIXELS {
        data.extend([0, case.specular(i % WIDTH), 0, 0]);
    }
    let atlas_at = data.len() * 4;
    for i in 0..PIXELS {
        let (r, g) = if case.gradient {
            (
                (i % WIDTH) as f32 / WIDTH as f32,
                (i / WIDTH) as f32 / HEIGHT as f32,
            )
        } else {
            (0.25, 0.5)
        };
        data.extend([r.to_bits(), g.to_bits(), 1f32.to_bits(), 0]);
    }
    let poison_at = data.len() * 4;
    let bytes = outputs[0].bytes();
    assert_eq!(bytes, PIXELS * 16);
    data.resize(data.len() + PIXELS * 4, SENTINEL[0]);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("gather upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (TARGETS * bytes) as u64)
        .context("gather readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: All views fit the upload. The 32-wide RGBA32 targets have
    // no row padding. All offsets are 512-byte aligned. The heap, resources
    // and pipeline remain live through synchronous execution.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if case.inline {
                    NULL_VIEW + 1
                } else {
                    UAV + TARGETS + 2
                } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        let extra = case.inline.then_some([SHARED_VIEW, NULL_VIEW]);
        for i in (0..=11).chain(extra.into_iter().flatten()) {
            let raw = !matches!(i, 10 | 11);
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: if raw {
                    DXGI_FORMAT_R32_TYPELESS
                } else {
                    DXGI_FORMAT_R32G32B32A32_FLOAT
                },
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: match i {
                            10 => (10 * BLOCK / 4) as u64,
                            11 | SHARED_VIEW | NULL_VIEW => 0,
                            _ => (i * BLOCK) as u64,
                        },
                        NumElements: if i == SHARED_VIEW {
                            (11 * BLOCK) as u32
                        } else if raw {
                            BLOCK as u32
                        } else if i == 10 {
                            4
                        } else {
                            131072
                        },
                        Flags: if raw {
                            D3D12_BUFFER_SRV_FLAG_RAW
                        } else {
                            D3D12_BUFFER_SRV_FLAG_NONE
                        },
                        ..Default::default()
                    },
                },
            };
            // Blue noise, probe age, optional materials and probe colour
            // read zeros through one null typed buffer.
            device.CreateShaderResourceView(
                (!matches!(i, 11 | NULL_VIEW)).then_some(&upload),
                Some(&desc),
                at(i),
            );
        }
        device.CreateShaderResourceView(&depth.texture, None, at(12));
        for (slot, format) in [
            (13, DXGI_FORMAT_R32G32B32A32_FLOAT),
            (14, DXGI_FORMAT_R32G32B32A32_UINT),
        ] {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(None, Some(&desc), at(slot));
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        l.CopyTextureRegion(
            &depth.location(),
            0,
            0,
            0,
            &depth.buffer(&upload, depth_at),
            None,
        );
        l.ResourceBarrier(&[transition(
            &depth.texture,
            copy,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )]);
        for (i, (src, offset)) in [(&flags, flags_at), (&atlas, atlas_at)]
            .into_iter()
            .enumerate()
        {
            device.CreateShaderResourceView(&src.texture, None, at(UAV + TARGETS + i));
            l.CopyTextureRegion(&src.location(), 0, 0, 0, &src.buffer(&upload, offset), None);
            l.ResourceBarrier(&[transition(
                &src.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        for (i, dst) in outputs.iter().enumerate() {
            device.CreateUnorderedAccessView(&dst.texture, None, None, at(UAV + i));
            l.CopyTextureRegion(
                &dst.location(),
                0,
                0,
                0,
                &dst.buffer(&upload, poison_at),
                None,
            );
            l.ResourceBarrier(&[transition(&dst.texture, copy, write)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let words = [0u32, 0, 0, 0, 0, TABLE1 as u32 * 32, 1, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        if let Some(pass) = compact {
            pass.bind_fixture(&list, &words, &data, BIASES)?;
        }
        // Disjoint output coordinates, including half-resolution writes.
        if split {
            l.Dispatch(2, 1, 1);
            l.SetComputeRoot32BitConstant(0, 3, 6);
            l.Dispatch(case.groups() - 3, 1, 1);
        } else {
            l.Dispatch(case.groups() - 1, 1, 1);
        }
        for (i, dst) in outputs.iter().enumerate() {
            l.ResourceBarrier(&[transition(
                &dst.texture,
                write,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            l.CopyTextureRegion(
                &dst.buffer(&back, i * bytes),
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
        let actual = std::slice::from_raw_parts(ptr.cast::<[u32; 4]>(), TARGETS * PIXELS).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(actual)
    }
}
