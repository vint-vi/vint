//! Synthetic material masks. Execute native and private reference PSOs on
//! freshly initialized data. Identity and role of every typed view matter:
//! four masks are read as uint, but GI flags and the quad mask are bitcasts
//! stored through float views. Check their bits rather than a float epsilon.
use super::{direct::MASKS, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/masks.dxil"));

// Dispatch 32 by 16 pixels around an odd camera viewport. The last
// nine columns and three rows have no depth. Preserve a separate border around
// the dispatch, including all unaddressed half-rate texels.
const W: usize = 23;
const H: usize = 13;
const WIDTH: usize = 48;
const HEIGHT: usize = 24;
const PIXELS: usize = WIDTH * HEIGHT;
const DISPATCH: [usize; 2] = [W.div_ceil(8).next_multiple_of(4), H.div_ceil(8)];
const SKIP: [u32; 4] = [0xc040_0000; 4];
const OUTPUTS: usize = 7;
const TABLE0: usize = 8;
const TABLE1: usize = 256;
const BIASES: usize = 384;
const BLOCK: usize = 1024;
const SHARED: usize = 606_783;
const NULL: usize = 999_999;
const LAST_BIAS: usize = 2_097_151;
// Slots 1..5 are CBVs, 6..12 raw SRVs, and 13 a typed bitset. Texture
// SRVs follow in this order of table 0 entries, then seven texture UAVs.
const TEXTURES: [usize; 15] = [
    110, 52, 73, 109, 61, 124, 146, 94, 54, 125, 158, 164, 83, 46, 127,
];
const FIRST_TEXTURE: usize = 14;
const FIRST_UAV: usize = FIRST_TEXTURE + TEXTURES.len();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Sky,
    Tiles,
    Mixed,
    Water,
    Inline,
    Polished,
    Frame(u32),
}

impl Case {
    fn depth(self, x: usize, y: usize) -> f32 {
        if self == Self::Sky || x >= W || y >= H || (x + 3 * y).is_multiple_of(5) {
            0.
        } else {
            0.5
        }
    }

    fn active(self, x: usize, y: usize) -> bool {
        self.depth(x, y) != 0. && !(self == Self::Tiles && x >= 16)
    }

    fn material(self, x: usize, y: usize) -> u32 {
        match self {
            Self::Sky | Self::Tiles => 0,
            _ => ((x + 7 * y) & 31) as u32,
        }
    }

    fn meta(self, x: usize, y: usize) -> u32 {
        if self.material(x, y) == 29 {
            1 // dependent car data reads
        } else {
            ((x + 3 * y) & 15) as u32
        }
    }

    fn wet(self, x: usize, y: usize) -> bool {
        matches!(self, Self::Water | Self::Inline) && (x + y).is_multiple_of(3)
    }

    fn water(self, x: usize) -> u32 {
        if matches!(self, Self::Water | Self::Inline) {
            if x.is_multiple_of(2) { 0x5555 } else { 0xaaaa }
        } else {
            0
        }
    }

    fn texel(self, tex: usize, x: usize, y: usize) -> [u32; 4] {
        let id = self.material(x, y);
        let rgba: [f32; 4] = match tex {
            110 => [self.depth(x, y); 4],
            52 => return [u32::from(x == 1), 0, 0, 0],
            73 => [0.25, 0.5, 0.75, (id as f32 + 0.125) / 255.],
            109 => [0.25, 0.75, 0.5, if self.wet(x, y) { 0.875 } else { 1. }],
            61 => return [self.water(x), 0, 0, 0],
            124 => [-0.75; 4],
            146 => [
                if self == Self::Polished { 1. } else { 0.625 },
                0.5,
                0.75,
                0.25,
            ],
            94 => [0.75, 0.625, 0.375, 0.375],
            54 => return [0, self.meta(x, y), 0, 0],
            125 => [0.375, 0.25, 0., 0.],
            158 if matches!(id, 21 | 22) => [0., 0., 0.25, 0.5],
            158 => [0.25, 0.625, 0.375, 0.75],
            164 => [0.375; 4],
            83 => [if x.is_multiple_of(3) { 0.875 } else { 0. }; 4],
            46 => [0.375, 0.75, 0., 0.],
            127 => return [0x3333, 0, 0, 0],
            _ => unreachable!(),
        };
        rgba.map(f32::to_bits)
    }

    fn buffers(self) -> Vec<u32> {
        let mut data = vec![0u32; BLOCK * FIRST_TEXTURE];
        for (idx, slot) in [
            (177, 1),
            (178, 2),
            (172, 3),
            (174, 4),
            (22, 7),
            (24, 8),
            (31, 9),
            (42, 10),
            (2, 11),
            (15, 12),
            (13, 13),
        ] {
            data[TABLE0 + idx] = slot;
        }
        data[TABLE1 + 8] = 5;
        data[TABLE1] = 6;
        for (i, entry) in TEXTURES.into_iter().enumerate() {
            data[TABLE0 + entry] = (FIRST_TEXTURE + i) as u32;
        }
        for i in 0..OUTPUTS {
            data[TABLE1 + 1 + i] = (FIRST_UAV + i) as u32;
        }
        // Give raw buffers different byte shifts. Switch just one constant
        // and one raw view to inline offsets without changing their contents.
        let inline = self == Self::Inline;
        for i in 6..=12 {
            data[BIASES + i] = 4 * (1 + i as u32 % 3);
        }
        let at = |i: usize| i * BLOCK + 1 + i % 3;
        let camera = if inline { 6 * BLOCK + 4 } else { at(6) };
        if inline {
            let shared = |word: usize| 0x8000_0000 | (word / 4) as u32;
            data[TABLE0 + 172] = shared(3 * BLOCK);
            data[TABLE1] = shared(camera);
            // The translated control may read the last bounded shift even
            // on the inline route. Keep that read in range and distinguish it.
            data.resize(BIASES + LAST_BIAS + 1, 0);
            data[BIASES + LAST_BIAS] = 12;
        }
        data[BLOCK + 157 * 4 + 2] = u32::from(self == Self::Tiles);
        data[BLOCK + 147 * 4] = (-1f32).to_bits();
        data[BLOCK + 116 * 4 + 3] = 0.75f32.to_bits();
        data[2 * BLOCK + 15] = 2;
        data[3 * BLOCK + 24 * 4] = if let Self::Frame(frame) = self {
            frame
        } else {
            5
        };
        data[3 * BLOCK + 24 * 4 + 2] = u32::from(matches!(self, Self::Water | Self::Inline));
        data[3 * BLOCK + 31 * 4 + 3] = u32::from(self != Self::Tiles);
        data[3 * BLOCK + 43 * 4 + 2] = u32::from(matches!(self, Self::Water | Self::Inline));
        data[at(8) + 1520 / 4] = 9;
        data[at(8) + 900 / 4..][..2].copy_from_slice(&[W as u32, 1]);
        data[at(7) + 448 / 4] = 0x3c00_0000; // smooth wet threshold 0..1
        data[at(7) + 504 / 4] = 0x3400_0000; // 0.25
        data[at(10) + 28 / 4] = 1 << 16;
        data[at(11) + (416 + 356) / 4] = 2;
        // Material 29 lands on bits 13 and 29 of the car bitset. Keep
        // 13 set for the wet car at (16, 11) and leave 29 clear.
        for i in (13 * BLOCK..14 * BLOCK).step_by(4) {
            data[i] = 0x0000_ffff;
        }
        let mut floats = |at: usize, values: &[f32]| {
            for (word, value) in data[at..].iter_mut().zip(values) {
                *word = value.to_bits();
            }
        };
        // Alternating specular acceptance, plus an all-rejected case for
        // the material-specific low bits and the polished surface path.
        if self != Self::Polished {
            floats(3 * BLOCK + 16 * 4, &[0., 0.375, 0., 0.625]);
        }
        floats(4 * BLOCK + 7, &[0.5, 1.]);
        floats(
            4 * BLOCK + 12,
            &[0., 0.5, 0.125, 1., 0.25, 0.375, 0.625, 0., 0.75, 0.25, 1.],
        );
        floats(5 * BLOCK + 12 * 4 + 2, &[0.25]);
        floats(
            camera + 4,
            &[0.25, 0., 0., 0., 0.25, 0., 0., 0., 1., 0.125, 32.],
        );
        floats(
            camera + 17,
            &[W as f32, H as f32, 1. / W as f32, 1. / H as f32],
        );
        floats(at(7) + 312 / 4, &[0.125, 0.5, 0.25]);
        floats(at(8) + 880 / 4, &[1.]);
        floats(
            at(8) + 1608 / 4,
            &[if self == Self::Mixed { 0.75 } else { 1. }],
        );
        floats(at(9), &[1., 0., 0., 0., 0., -1.]);
        floats(at(12) + (2 * 60 + 52) / 4, &[0.625]);
        data
    }

    fn expected_class(self, x: usize, y: usize) -> u32 {
        let id = self.material(x, y);
        let offset = if self.water(x) & (1 << y) != 0 {
            60
        } else if self.wet(x, y) || matches!(id, 21 | 22) {
            30
        } else if self == Self::Mixed {
            90
        } else {
            0
        };
        ((offset + id) as f32 * (1. / 65535.)).to_bits()
    }

    fn quad(self, x: usize, y: usize) -> [u32; 4] {
        let mut bits = 0;
        let mut enabled = false;
        for j in 0..4 {
            let x = 2 * x + j % 2;
            let y = 2 * y + j / 2;
            if self.active(x, y) {
                enabled |= self.meta(x, y) & 3 == 1;
                let class = match self.material(x, y) {
                    6 => 3,       // foliage
                    21 | 22 => 0, // eye
                    _ => 1,
                };
                bits |= class << (2 * j);
            }
        }
        if enabled { [bits; 4] } else { SKIP }
    }

    fn check(self, actual: &[[u32; 4]]) -> Result<()> {
        ensure!(actual.len() == OUTPUTS * PIXELS);
        let mut clears = vec![false; PIXELS];
        let mut seen = 0u32;
        let mut rt = 0;
        let mut rejected = 0;
        for y in 0..DISPATCH[1] * 8 {
            for x in 0..DISPATCH[0] * 8 {
                if !self.active(x, y) {
                    clears[y.min(H - 1) * WIDTH + x.min(W - 1)] = true;
                }
            }
        }
        for i in 0..PIXELS {
            let (x, y) = (i % WIDTH, i / WIDTH);
            let covered = x < DISPATCH[0] * 8 && y < DISPATCH[1] * 8;
            let active = self.active(x, y);
            let read = |u: usize| actual[u * PIXELS + i];
            let class = if active {
                [self.expected_class(x, y); 4]
            } else if covered {
                [1f32.to_bits(); 4]
            } else {
                SKIP
            };
            let clear = if clears[i] { [0; 4] } else { SKIP };
            for (u, expected) in [(0, self.quad(x, y)), (1, class), (3, clear), (6, clear)] {
                ensure!(
                    read(u) == expected,
                    "{self:?} UAV {u} ({x},{y}) {:?} expected {expected:?}",
                    read(u)
                );
            }
            for u in [2, 4] {
                ensure!(
                    (read(u) != SKIP) == active,
                    "{self:?} wrong normal coverage {u} ({x},{y})"
                );
                if active {
                    ensure!(
                        read(u)
                            .iter()
                            .all(|&v| (0.0..=1.0).contains(&f32::from_bits(v))),
                        "{self:?} invalid normal {u} ({x},{y}) {:x?}",
                        read(u)
                    );
                }
            }
            let gi = read(5);
            if active {
                seen |= 1 << self.material(x, y);
                ensure!(
                    gi == [gi[0]; 4] && (1..=255).contains(&gi[0]),
                    "{self:?} bad GI flags ({x},{y}) {gi:?}"
                );
                if gi[0] & 4 != 0 {
                    rt += 1;
                } else {
                    rejected += 1;
                }
            } else {
                ensure!(
                    gi == if covered { [0; 4] } else { SKIP },
                    "{self:?} wrong GI clear ({x},{y})"
                );
            }
        }
        match self {
            Self::Sky => ensure!(rt + rejected == 0),
            Self::Tiles => ensure!(seen == 1 && rejected == 0),
            _ => ensure!(
                seen == u32::MAX && rt != 0 && rejected != 0,
                "{self:?} materials {seen:x} accepted {rt} rejected {rejected}"
            ),
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn synthetic_masks() -> Result<()> {
    synthetic(None)
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn native_compact_masks() -> Result<()> {
    synthetic(Some(false))
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn native_tile_order_masks() -> Result<()> {
    synthetic(Some(true))
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn native_gi_constants_masks() -> Result<()> {
    for tile in [false, true] {
        replay_compact(Some(tile), true)?;
    }
    Ok(())
}

fn synthetic(compact: Option<bool>) -> Result<()> {
    replay_compact(compact, false)
}

fn mask_sampler() -> D3D12_STATIC_SAMPLER_DESC {
    D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        MaxAnisotropy: 1,
        MaxLOD: 12.,
        ..Default::default()
    }
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn synthetic_hustler_masks() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let samplers = [mask_sampler()];
    let root = super::probes::synthetic_root(&h.device, &samplers)?;
    let (shader, passes) =
        super::direct::hustler::fixtures(&h.device, "f0c91b4d2578f5bf", &samplers)?;
    let create = |bytes| super::companion(&h.device, &root, bytes, "mask stability").context("PSO");
    let control = create(CODE)?;
    let stable = create(shader)?;
    let first = dispatch(h, &root, &control, Case::Frame(5))?;
    for frame in [5, 13, 261] {
        let case = Case::Frame(frame);
        let old = dispatch(h, &root, &control, case)?;
        let new = dispatch(h, &root, &stable, case)?;
        case.check(&old)?;
        case.check(&new)?;
        ensure!(first == old, "control lost its eight-frame period");
        let flags = 5 * PIXELS..6 * PIXELS;
        if frame == 13 {
            ensure!(
                first[flags.clone()] != new[flags],
                "reflection flags still locked to jitter"
            );
        } else {
            ensure!(first == new, "unexpected noise at {frame}");
        }
        for (i, pass) in passes.iter().enumerate() {
            let actual = dispatch_with(h, &root, &stable, case, Some(pass))?;
            ensure!(actual == new, "{case:?} compact variant {i}");
        }
    }
    Ok(())
}

fn replay_compact(compact: Option<bool>, constants: bool) -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let sampler = mask_sampler();
    let root = super::probes::synthetic_root(&h.device, &[sampler])?;
    let pso = super::companion(&h.device, &root, CODE, "material masks").context("native PSO")?;
    let compact = compact
        .map(|tiled| {
            let create = if tiled {
                super::compact::Pass::tile_fixture
            } else {
                super::compact::Pass::fixture
            };
            let mut pass = create(&h.device, "f0c91b4d2578f5bf", &[sampler])?;
            if constants {
                pass.enable_fixture_windows(&h.device, &[sampler])?;
            }
            Ok::<_, anyhow::Error>(pass)
        })
        .transpose()?;
    for case in [
        Case::Sky,
        Case::Tiles,
        Case::Mixed,
        Case::Water,
        Case::Polished,
    ]
    .into_iter()
    .chain(compact.is_some().then_some(Case::Inline))
    {
        let expected = dispatch(h, &root, &pso, case)?;
        case.check(&expected)?;
        if let Some(pass) = &compact {
            let actual = dispatch_with(h, &root, &pso, case, Some(pass))?;
            ensure!(actual == expected, "{case:?} compact mask mismatch");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires private translated VINT_NATIVE_MASKS_DIR and wave64 control"]
fn masks_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_MASKS_DIR").context("private analysis directory")?,
    );
    let (root, original) = MASKS.read_control(&dir)?;
    let h = host().context("D3D12 adapter")?;
    // SAFETY: pinned bytes remain valid until signature creation returns.
    let root: ID3D12RootSignature = unsafe { h.device.CreateRootSignature(0, &root)? };
    let control =
        super::companion(&h.device, &root, &original, "material control").context("control PSO")?;
    let pso = super::companion(&h.device, &root, CODE, "material masks").context("native PSO")?;
    let mut water = None;
    for case in [
        Case::Sky,
        Case::Tiles,
        Case::Mixed,
        Case::Water,
        Case::Inline,
        Case::Polished,
    ] {
        let expected = dispatch(h, &root, &control, case)?;
        case.check(&expected)?;
        let actual = dispatch(h, &root, &pso, case)?;
        case.check(&actual)?;
        for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
            ensure!(
                a == b,
                "{case:?} UAV {} ({},{}) {a:x?} expected {b:x?}",
                i / PIXELS,
                i % WIDTH,
                i % PIXELS / WIDTH
            );
        }
        if case == Case::Water {
            water = Some(actual);
        } else if case == Case::Inline {
            ensure!(
                water.as_ref() == Some(&actual),
                "inline entry changed masks"
            );
        }
        println!("{case:?} all seven outputs and guards matched bitwise");
    }
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
) -> Result<Vec<[u32; 4]>> {
    dispatch_with(h, root, pso, case, None)
}

fn dispatch_with(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    compact: Option<&super::compact::Pass>,
) -> Result<Vec<[u32; 4]>> {
    let device = &h.device;
    let mut data = case.buffers();
    let mut textures = Vec::new();
    for entry in TEXTURES {
        let format = if matches!(entry, 52 | 61 | 54 | 127) {
            DXGI_FORMAT_R32G32B32A32_UINT
        } else {
            DXGI_FORMAT_R32G32B32A32_FLOAT
        };
        let surface = Surface::with_format(
            device,
            WIDTH as u32,
            HEIGHT as u32,
            format,
            16,
            D3D12_RESOURCE_FLAG_NONE,
        )?;
        let start = data.len() * 4;
        ensure!(start % 512 == 0 && surface.bytes() == PIXELS * 16);
        for i in 0..PIXELS {
            data.extend(case.texel(entry, i % WIDTH, i / WIDTH));
        }
        textures.push((surface, start));
    }
    let outputs = (0..OUTPUTS)
        .map(|_| Surface::new(device, WIDTH as u32, HEIGHT as u32, true))
        .collect::<Result<Vec<_>>>()?;
    let sentinel = data.len() * 4;
    data.resize(data.len() + 4 * PIXELS, SKIP[0]);
    let bytes = outputs[0].bytes();
    ensure!(bytes == PIXELS * 16);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("mask upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (OUTPUTS * bytes) as u64)
        .context("mask readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: heap handles and raw descriptor ranges are bounded. Texture
    // footprints use 512-byte rows at aligned offsets. Resources, heap,
    // root, PSO and readback stay alive through synchronous execution.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let inline = case == Case::Inline;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if inline {
                    NULL + 1
                } else {
                    FIRST_UAV + OUTPUTS
                } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let base = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: base + i * step,
        };
        for i in (0..FIRST_TEXTURE).chain(inline.then_some([SHARED, NULL]).into_iter().flatten()) {
            let typed = i == 13;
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
                        FirstElement: (match i {
                            SHARED | NULL => 0,
                            13 => i * BLOCK / 4,
                            _ => i * BLOCK,
                        }) as u64,
                        NumElements: (match i {
                            SHARED => FIRST_TEXTURE * BLOCK,
                            13 => BLOCK / 4,
                            _ => BLOCK,
                        }) as u32,
                        Flags: if typed {
                            D3D12_BUFFER_SRV_FLAG_NONE
                        } else {
                            D3D12_BUFFER_SRV_FLAG_RAW
                        },
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView((i != NULL).then_some(&upload), Some(&desc), at(i));
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        for (i, (t, off)) in textures.iter().enumerate() {
            device.CreateShaderResourceView(&t.texture, None, at(FIRST_TEXTURE + i));
            l.CopyTextureRegion(&t.location(), 0, 0, 0, &t.buffer(&upload, *off), None);
            l.ResourceBarrier(&[transition(
                &t.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        for (i, t) in outputs.iter().enumerate() {
            device.CreateUnorderedAccessView(&t.texture, None, None, at(FIRST_UAV + i));
            l.CopyTextureRegion(&t.location(), 0, 0, 0, &t.buffer(&upload, sentinel), None);
            l.ResourceBarrier(&[transition(&t.texture, copy, write)]);
        }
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
            u32::from(case == Case::Polished),
            0,
        ];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        if let Some(pass) = compact {
            let base = upload.GetGPUVirtualAddress();
            pass.bind_windows(&list, &words, &data, BIASES, case == Case::Sky, |slot| {
                if slot == SHARED as u32 && inline {
                    Some((base, (FIRST_TEXTURE * BLOCK * 4) as u64))
                } else if (1..=5).contains(&slot) {
                    Some((base + u64::from(slot) * 4 * BLOCK as u64, 4 * BLOCK as u64))
                } else {
                    None
                }
            })?;
        }
        l.Dispatch(DISPATCH[0] as u32, DISPATCH[1] as u32, 1);
        for (i, t) in outputs.iter().enumerate() {
            l.ResourceBarrier(&[transition(
                &t.texture,
                write,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            l.CopyTextureRegion(&t.buffer(&back, i * bytes), 0, 0, 0, &t.location(), None);
        }
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let actual = std::slice::from_raw_parts(ptr.cast::<[u32; 4]>(), OUTPUTS * PIXELS).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(actual)
    }
}
