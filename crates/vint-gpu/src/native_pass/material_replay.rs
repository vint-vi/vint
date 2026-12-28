//! Actual material pixel programs and companion translations, synthetic
//! resources. The control and companion share the pinned graphics root.
//! Preserve the class-depth test, compare both render targets bitwise and
//! flip a decoded axis to prove the cache really participates in shading.
use super::{light_records, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::PathBuf};
use windows::Win32::{
    Foundation::RECT,
    Graphics::{Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Direct3D12::*, Dxgi::Common::*},
};

const VERTEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/material_vs.dxil"));
const ROOT: &str = "2cc56325d3d54e9cc5ddbe732699482f92faea018b706e78db69b958fb9e8dea";
const STATE: &str = "12ca8d2010a0876ad430978a6168983602953f2974262dc87f0cf1da97b09c43";
// Original analysis stem, original PS, companion PS. The distinct .state
// pin covers the render target formats, blend, depth and stencil settings.
const SHADERS: [(&str, &str, &str); 3] = [
    (
        "48e74d16cbfa45e3-95e23c32984a1a09f6b830fadd70d7bd",
        "bfc082ab2788163b06bb65adabd64654256d6dc99e5a467df69f86950e16df30",
        "186b6170d65e19bcc89044ffee071f088360c4298355b4455fc389a20d9992a6",
    ),
    (
        "21e71a8255a23fba-a6de53c439f687b9187e5f64dec913cc",
        "9edf1cfda5a2584fca35e47c249b8c5caa83044f19f8c8a0ddd197d982585417",
        "103ce8a76698503ea81bc3f1726f74f140711741ef69b7dd686c39a9da117e06",
    ),
    (
        "e3bcc5316b65b7b0-98277e991efba7fdc4adbe4a6fff0fb5",
        "777edffdf8555551785ffd3afa389af24e8c1ad918fc75eb87771e7e4f5981e8",
        "bfb9421747c0baee5dc40ad630a78d0613e04d2490577428887b453445a94af4",
    ),
];
const W: usize = 64;
const H: usize = 32;
const PIXELS: usize = W * H;
const TILES_X: usize = W / 8;
const TILES_Y: usize = H / 8;
const PLANES: usize = 34; // header and masks for light words 0 through 32
const COUNT: usize = 1024;
const LIGHT_WORDS: usize = 512 / 4;
const RECORDS: usize = (PLANES - 1) * 32;
const BIAS: usize = 12;
const SHIFT_BASE: usize = 256;
const A: usize = 8;
const ALTERNATE_A: usize = 512;
const B: usize = 208;
const RAW: usize = 1024;
const SHARED: usize = 606_783;
const LIGHTS: usize = 8;
const CACHE: usize = 10;
const BLACK: usize = 12;
const UINT: usize = 13;
const GRID: usize = 17;
const FIRST_IMAGE: usize = GRID + 1;
const VOLUME: usize = FIRST_IMAGE + IMAGES.len();
const HAIR: &str = "a944b2f732760372";
const IMAGES: [(usize, [f32; 4]); 7] = [
    (146, [0.5, 0., 8. / 255., 128. / 255.]), // nearly +Z oct normal
    (125, [0.8, 0.6, 0.5, 0.25]),
    (94, [0.5; 4]),
    (73, [0.5; 4]),
    (124, [0.75, 0.5, 0.5, 0.5]),
    (93, [0.7; 4]),
    (100, [0.85; 4]),
];

// Coverage holes inside quads, a fully masked quad, and a masked border.
fn covered(x: usize, y: usize) -> bool {
    x != 0
        && y + 1 != H
        && !(x == 7 && y == 9)
        && !(x / 2 == 5 && y / 2 == 6)
        && !(x + 3 * y).is_multiple_of(7)
}

fn light_source(id: usize, flipped: bool) -> [u32; LIGHT_WORDS] {
    let mut w = [0; LIGHT_WORDS];
    w[2] = 1.5f32.to_bits();
    w[3] = 0x3c00_2e66;
    w[4] = 0x7800_0000;
    w[6] = 0x4000_3c00; // type 1, B = (0, 0, 1)
    w[7] = 0x3c00_3800;
    w[8] = 0x0000_3c00; // A = (1, 0, 0)
    w[10] = 0x3c00_3c00;
    w[11] = 0x3800_3800;
    w[13] = 0x3c00_3c00;
    w[14] = 0.1f32.to_bits();
    w[15] = 0x2e66;
    w[16] = 0x00ff_ffff;
    w[17] = 0x3c00_3c00;
    w[18] = 0x3c00_01e0;
    w[20] = 0x3c00_3c00;
    w[21] = 511; // no shadow atlas allocation
    w[22] = 0.1f32.to_bits();
    w[23] = 0x3c00_3c00;
    w[25] = 1f32.to_bits();
    w[28..31].fill(0x3c00_3c00);
    if id % 32 == 30 {
        // A class-rejected light makes each raw mask a normal float too.
        w[6] |= (1 << 17) | (1 << 26);
    }
    match id {
        1 => {
            w[5] = 0xb000_3100;
            w[8] = 0x3400_3c00;
        }
        2 => {
            w[5] = 0x8000_0000;
            w[6] &= !65535;
            w[8] = 0;
        }
        3 => {
            w[5] = 0x3000_0000;
            w[11] = 0x3400_3900;
        }
        _ => {}
    }
    if flipped {
        w[6] ^= 0x8000;
    }
    // +48 and +76 supply dynamic descriptors to the projected-light path.
    // They remain zero for every record, including the cold tail.
    w
}

const SOURCE_WORDS: usize = (RECORDS + 1) * LIGHT_WORDS;

fn inputs(id: &str, bias: usize) -> Vec<u32> {
    let mut data = vec![0; LIGHTS * RAW + 2 * SOURCE_WORDS];
    // Raw descriptor 0 is t252. Slot 1 is a zero buffer. Unused textures
    // have typed null views, including the 1D, array and buffer bindings.
    data[A..A + 181].fill(1);
    data[B..B + 13].fill(1);
    for offset in [
        50, 54, 55, 57, 67, 75, 83, 84, 95, 101, 110, 116, 117, 126, 132, 134, 155, 156, 158, 160,
        164,
    ] {
        data[A + offset] = BLACK as u32;
    }
    for offset in [61, 121, 145] {
        data[A + offset] = UINT as u32;
    }
    if matches!(
        id,
        "21e71a8255a23fba" | "1702071f810bed34" | "1cd9bc634417a981"
    ) {
        data[A + 54] = UINT as u32;
    }
    for (offset, slot) in [
        (59, VOLUME),
        (78, VOLUME),
        (107, VOLUME),
        (4, 16),
        (72, 15),
        (153, 14),
        (137, 15),
        (13, 16),
        (21, 2),
        (30, 3),
        (24, 5),
        (44, 6),
        (178, 7),
        (27, LIGHTS),
    ] {
        data[A + offset] = slot as u32;
    }
    for (i, &(offset, _)) in IMAGES.iter().enumerate() {
        data[A + offset] = (FIRST_IMAGE + i) as u32;
    }
    if id == HAIR {
        // Give the separate hair lobe a nonzero packed response.
        data[A + 126] = data[A + 94];
    }
    data.copy_within(A..A + 181, ALTERNATE_A);
    data[ALTERNATE_A + 27] = (LIGHTS + 1) as u32;
    data[B + 4] = 4;
    data[B + 9] = BLACK as u32;
    data[B + 10] = GRID as u32;
    data[SHIFT_BASE + LIGHTS..SHIFT_BASE + LIGHTS + 2].fill(bias as u32);
    data[2 * RAW..2 * RAW + 2].fill(1f32.to_bits()); // exposure
    data[3 * RAW..3 * RAW + 4].copy_from_slice(&[0.9f32, 0.7, 0.5, 64.].map(f32::to_bits));
    for (bytes, v) in [
        (16, 1.),
        (32, 1.),
        (48, 1.),
        (52, 0.5),
        (56, 20.),
        (68, W as f32),
        (72, H as f32),
        (76, 1. / W as f32),
        (80, 1. / H as f32),
    ] {
        data[4 * RAW + bytes / 4] = v.to_bits();
    }
    data[5 * RAW + 900 / 4] = W as u32;
    data[5 * RAW + 904 / 4] = H as u32;
    for bytes in [144, 152, 168] {
        data[6 * RAW + bytes / 4] = 1f32.to_bits();
    }
    data[7 * RAW + 64 / 4] = 1f32.to_bits();
    data[7 * RAW + 528 / 4] = W as u32;
    data[7 * RAW + 532 / 4] = H as u32;
    for i in 0..2 {
        let start = LIGHTS * RAW + i * SOURCE_WORDS + bias / 4;
        for id in 0..RECORDS {
            let pos = start + id * LIGHT_WORDS;
            data[pos..pos + LIGHT_WORDS].copy_from_slice(&light_source(id, i != 0));
        }
    }
    data
}

// The first slice holds inclusive word bounds. Following slices are masks
// (one extra class-rejected bit in every nonempty word). Columns 3/4 and
// 2/5 bracket the synthetic and runtime cache boundaries respectively.
fn grid(x: usize, y: usize, plane: usize, count: usize) -> u32 {
    let boundary = count / 32;
    let (first, last, bit) = match x {
        0 => return if plane == 0 { u32::MAX } else { 0 },
        1 => (0, 0, 0),
        2 => (boundary - 1, boundary - 1, 31),
        3 => (0, 0, 31),
        4 => (1, 1, 0),
        5 => (boundary, boundary, 0),
        6 => (0, 1, if plane == 1 { 31 } else { 0 }),
        _ => (0, 0, y + 1),
    };
    if plane == 0 {
        (first | (last << 16)) as u32
    } else if (first..=last).contains(&(plane - 1)) {
        (1 << 30) | (1 << bit)
    } else {
        0
    }
}

#[test]
fn material_replay_source_and_cluster_bounds() {
    let data = inputs(&SHADERS[0].0[..16], BIAS);
    let start = LIGHTS * RAW + BIAS / 4;
    let mut seen = [false; RECORDS];
    for y in 0..TILES_Y {
        for x in 0..TILES_X {
            let header = grid(x, y, 0, COUNT);
            if header == u32::MAX {
                continue;
            }
            for word in (header & 65535)..=(header >> 16) {
                let mut mask = grid(x, y, word as usize + 1, COUNT);
                while mask != 0 {
                    let id = (word * 32 + mask.trailing_zeros()) as usize;
                    seen[id] = true;
                    let at = start + id * LIGHT_WORDS;
                    for offset in [48 / 4, 76 / 4] {
                        assert_eq!(data[at + offset], 0);
                    }
                    assert_eq!(data[at + 6] ^ data[at + SOURCE_WORDS + 6], 0x8000);
                    mask &= mask - 1;
                }
            }
        }
    }
    for id in [0, 1, 2, 31, 32, COUNT - 1, COUNT] {
        assert!(seen[id]);
    }
}

const TARGETS: [DXGI_FORMAT; 2] = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_UINT];
const DEPTH: DXGI_FORMAT = DXGI_FORMAT_D24_UNORM_S8_UINT;
const GUARD: [u32; 3] = [0xc000_c400, 0xc800_bc00, 0xdeca_fbad];

fn graphics(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    ps: &[u8],
) -> Result<ID3D12PipelineState> {
    let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: bytes.as_ptr().cast(),
        BytecodeLength: bytes.len(),
    };
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    formats[..2].copy_from_slice(&TARGETS);
    let blend = D3D12_RENDER_TARGET_BLEND_DESC {
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_ZERO,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_ZERO,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: 15,
        ..Default::default()
    };
    let face = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
    };
    // SAFETY: The root and both bytecode slices are borrowed through creation.
    unsafe {
        Ok(
            device.CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(root),
                VS: code(VERTEX),
                PS: code(ps),
                BlendState: D3D12_BLEND_DESC {
                    RenderTarget: [blend; 8],
                    ..Default::default()
                },
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    FrontCounterClockwise: true.into(),
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
                    DepthEnable: true.into(),
                    DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
                    DepthFunc: D3D12_COMPARISON_FUNC_EQUAL,
                    StencilReadMask: 255,
                    FrontFace: face,
                    BackFace: face,
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 2,
                RTVFormats: formats,
                DSVFormat: DEPTH,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            })?,
        )
    }
}

fn clusters(device: &ID3D12Device) -> Result<Surface> {
    let mut texture = None;
    // SAFETY: One mip, 32-bit texels. Each padded row is exactly 256 bytes.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                Width: TILES_X as u64,
                Height: TILES_Y as u32,
                DepthOrArraySize: PLANES as u16,
                MipLevels: 1,
                Format: DXGI_FORMAT_R32_UINT,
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
        texture: texture.context("cluster volume")?,
        footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT_R32_UINT,
            Width: TILES_X as u32,
            Height: TILES_Y as u32,
            Depth: PLANES as u32,
            RowPitch: 256,
        },
    })
}

fn views(
    device: &ID3D12Device,
    upload: &ID3D12Resource,
    cache: Option<(&[ID3D12Resource; 2], usize)>,
    images: &[(Surface, usize)],
    source_words: usize,
    inline: bool,
) -> Result<ID3D12DescriptorHeap> {
    // SAFETY: All raw view ranges are inside the named buffers. Every null
    // view is typed and covers the dimension used by the original shader.
    unsafe {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if inline { SHARED + 1 } else { VOLUME + 1 } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + stride * i,
        };
        let raw = |i, buffer: &ID3D12Resource, first: usize, size: usize| {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first as u64,
                        NumElements: size as u32,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(buffer, Some(&desc), at(i));
        };
        for i in 0..LIGHTS {
            raw(i, upload, i * RAW, RAW);
        }
        if inline {
            raw(SHARED, upload, 0, LIGHTS * RAW);
        }
        for i in 0..2 {
            raw(
                LIGHTS + i,
                upload,
                LIGHTS * RAW + i * SOURCE_WORDS,
                source_words,
            );
            if let Some((cache, count)) = cache {
                raw(CACHE + i, &cache[i], 0, count * 12);
            } else {
                raw(CACHE + i, upload, RAW, RAW);
            }
        }
        let null = |i, format, dim, data| {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: dim,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: data,
            };
            device.CreateShaderResourceView(None, Some(&desc), at(i));
        };
        let float = DXGI_FORMAT_R32G32B32A32_FLOAT;
        for (i, format) in [(BLACK, float), (UINT, DXGI_FORMAT_R32G32B32A32_UINT)] {
            null(
                i,
                format,
                D3D12_SRV_DIMENSION_TEXTURE2D,
                D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            );
        }
        null(
            14,
            float,
            D3D12_SRV_DIMENSION_TEXTURE1D,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture1D: D3D12_TEX1D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        );
        null(
            15,
            float,
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                    MipLevels: 1,
                    ArraySize: 2,
                    ..Default::default()
                },
            },
        );
        null(
            16,
            float,
            D3D12_SRV_DIMENSION_BUFFER,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    NumElements: 1,
                    ..Default::default()
                },
            },
        );
        null(
            VOLUME,
            float,
            D3D12_SRV_DIMENSION_TEXTURE3D,
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture3D: D3D12_TEX3D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        );
        for (i, (s, _)) in images.iter().enumerate() {
            device.CreateShaderResourceView(&s.texture, None, at(GRID + i));
        }
        Ok(heap)
    }
}

// Stencil has its own D3D12 copy subresource. Reserve enough space for
// both the single-plane and the doubled planar pitch alignment.
const PLANE_WORDS: usize = 2 * PIXELS;
const COLOR_START: usize = 4 * PLANE_WORDS;
type Plane = (D3D12_SUBRESOURCE_FOOTPRINT, usize);

fn depth_layout(device: &ID3D12Device, depth: &Surface) -> Result<[Plane; 2]> {
    let mut planes = [(D3D12_SUBRESOURCE_FOOTPRINT::default(), 0); 2];
    for (i, slot) in planes.iter_mut().enumerate() {
        let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut row = 0;
        let mut total = 0;
        // SAFETY: D24S8 with one mip and one slice has two subresources.
        unsafe {
            device.GetCopyableFootprints(
                &depth.texture.GetDesc(),
                i as u32,
                1,
                0,
                Some(&mut fp),
                None,
                Some(&mut row),
                Some(&mut total),
            );
        }
        ensure!(
            total <= (PLANE_WORDS * 4) as u64
                && (row == (W * 4) as u64 || (i == 1 && row == W as u64)),
            "unexpected D24S8 plane {i} footprint {fp:?}, row {row}"
        );
        *slot = (fp.Footprint, row as usize / W);
    }
    Ok(planes)
}

fn copy_depth(
    l: &ID3D12GraphicsCommandList,
    depth: &Surface,
    back: &ID3D12Resource,
    planes: &[Plane; 2],
    after: bool,
) {
    for (i, &(fp, _)) in planes.iter().enumerate() {
        let at = (usize::from(after) * 2 + i) * PLANE_WORDS * 4;
        let mut from = depth.location();
        from.Anonymous.SubresourceIndex = i as u32;
        let mut to = depth.buffer(back, at);
        to.Anonymous.PlacedFootprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: at as u64,
            Footprint: fp,
        };
        // SAFETY: Each plane is copied in full, at the device's actual
        // pitch. The host keeps both resources alive through completion.
        unsafe {
            l.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
    }
}

fn verify_depth(data: &[u32], layout: &[Plane; 2]) -> Result<()> {
    for (i, &(fp, bytes)) in layout.iter().enumerate() {
        for (x, y) in positions() {
            let byte = y * fp.RowPitch as usize + x * bytes;
            let at = i * PLANE_WORDS + byte / 4;
            let unpack = |value: u32| {
                if i == 0 {
                    value & 0xff_ffff
                } else if bytes == 1 {
                    (value >> (8 * (byte % 4))) & 255
                } else {
                    value >> 24
                }
            };
            let actual = unpack(data[at]);
            let final_value = unpack(data[at + 2 * PLANE_WORDS]);
            ensure!(
                actual == final_value,
                "draw changed plane {i} at {x},{y}: {actual:x} -> {final_value:x}"
            );
            let expected = match (i, covered(x, y)) {
                (0, true) => 0x55_5555,
                (0, false) => 0xbf_ffff,
                (_, true) => 0x5a,
                (_, false) => 0xa5,
            };
            ensure!(
                actual.abs_diff(expected) <= u32::from(i == 0),
                "initial plane {i} at {x},{y}: got {actual:x}, expected {expected:x}"
            );
        }
    }
    Ok(())
}

fn positions() -> impl Iterator<Item = (usize, usize)> {
    (0..H).flat_map(|y| (0..W).map(move |x| (x, y)))
}

// The first draw runs the captured control PS. Then prove parity with
// the cache disabled, partly populated, and filled to the runtime cap.
// Finally deliberately flip axis B, with caps bracketing several tile IDs.
const DRAWS: [(usize, usize); 9] = [
    (0, 0),
    (CACHE + 1, 0),
    (CACHE, 32),
    (CACHE, COUNT),
    (CACHE + 1, 31),
    (CACHE + 1, 32),
    (CACHE + 1, 33),
    (CACHE + 1, COUNT - 1),
    (CACHE + 1, COUNT),
];

// A resolved companion reads its table words and raw biases from a compact
// t253 image. Keep the original t252 list and shift array for the control.
struct Trial {
    root: usize,
    slot: usize,
    count: usize,
    // The intentionally flipped records occupy IDs 0..flipped.
    flipped: usize,
}

fn packed(data: &[u32], map: &str, origins: Option<&str>) -> Result<(Vec<u32>, usize)> {
    let mut rows = map.lines();
    ensure!(
        rows.next() == Some("index\tslot\tdword\tneeds_bias\tuser"),
        "unexpected layout"
    );
    let mut words = Vec::new();
    let mut layout = Vec::new();
    let mut previous = None;
    let mut light_index = None;
    for line in rows {
        let mut fields = line.split('\t');
        let mut next = || -> Result<usize> { Ok(fields.next().context("missing field")?.parse()?) };
        let (index, slot, dword, bias, user) = (next()?, next()?, next()?, next()?, next()?);
        ensure!(
            fields.next().is_none()
                && slot < 2
                && user == 8 + slot
                && dword.is_multiple_of(8)
                && dword / 8 <= [180, 12][slot]
                && bias <= 1
                && words.len() == index
                && previous.is_none_or(|key| key < (slot, dword)),
            "invalid resolved row {line}"
        );
        previous = Some((slot, dword));
        layout.push(vint_shader::emit::ResolvedWord {
            index: index as u32,
            slot: slot as u8,
            dword: dword as u32,
            needs_bias: bias != 0,
        });
        let word = data[[A, B][slot] + dword / 8];
        words.push(word);
        if bias != 0 {
            // Origin constants can be inline. The separate shifted raw
            // views (including both A[27] sources) are always ordinary.
            ensure!(word < (GRID + 1 + IMAGES.len()) as u32, "invalid raw view");
            words.push(data[SHIFT_BASE + word as usize]);
            if slot == 0 && dword / 8 == 27 {
                ensure!(word == LIGHTS as u32 && matches!(words[index + 1], 0 | 4 | 8 | 12));
                light_index = Some(index);
            }
        }
    }
    // Origin pairs live after the old table. Their slots and byte origins
    // come from the staged table entry, independently of raw-view biases.
    let mut pairs = Vec::new();
    if let Some(pins) = origins {
        let mut lines = pins.lines();
        ensure!(lines.next() == Some("index\tinline_slot\tlimit"));
        let mut primary = false;
        let mut used = std::collections::BTreeSet::new();
        for line in lines {
            let fields = line
                .split('\t')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()?;
            let &[index, inline_slot, limit] = fields.as_slice() else {
                anyhow::bail!("malformed origin")
            };
            let word = layout
                .iter()
                .find(|w| w.index == index && !w.needs_bias)
                .context("unknown constant")?;
            let key = (word.slot, word.dword / 8);
            ensure!(matches!(key, (0, 174 | 177 | 178 | 180) | (1, 11 | 12)) && used.insert(key));
            ensure!(inline_slot == SHARED as u32 && limit == 999_999);
            primary |= key == (0, 178);
            let value = words[index as usize];
            if value >> 31 != 0 {
                ensure!(matches!(value << 4, 0x7fff_0000) || (value << 4) as usize == 7 * RAW * 4);
                words.extend([SHARED as u32, value << 4]);
            } else {
                ensure!(matches!(value, 1 | 7));
                words.extend([value, 0]);
            }
            pairs.push(vint_shader::emit::ResolvedOrigin {
                index,
                inline_slot,
                limit,
            });
        }
        ensure!(primary, "missing A[178] material constant");
    }
    // Compare the independent table walk with the actual upload packer.
    let packet = super::resolved::replay_origins(
        &layout,
        &pairs,
        [(A * 32) as u32, (B * 32) as u32],
        |slot, dword| {
            data.get([A, B][slot as usize] + dword as usize / 8)
                .copied()
        },
        |word| data.get(SHIFT_BASE + word as usize).copied(),
    )
    .context("unsupported material upload")?;
    ensure!(packet == words, "host and reference uploads differ");
    Ok((words, light_index.context("missing resolved light source")?))
}

fn packed_roots(data: &mut Vec<u32>, map: &str, origins: Option<&str>) -> Result<[usize; 2]> {
    let (mut packed, light) = packed(data, map, origins)?;
    let regular = data.len();
    data.extend_from_slice(&packed);
    data.resize(data.len().next_multiple_of(128), 0);
    // Redirect only the packed A[27]. Keep the original t252 untouched.
    packed[light] = data[ALTERNATE_A + 27];
    packed[light + 1] = data[SHIFT_BASE + packed[light] as usize];
    let flipped = data.len();
    data.extend(packed);
    data.resize(data.len().next_multiple_of(128), 0);
    Ok([regular, flipped])
}

fn trials(data: &mut Vec<u32>, resolved: Option<(&str, bool)>) -> Result<Vec<Trial>> {
    let mut trials: Vec<_> = DRAWS
        .into_iter()
        .map(|(slot, count)| Trial {
            root: SHIFT_BASE,
            slot,
            count,
            flipped: if slot == CACHE + 1 { count } else { 0 },
        })
        .collect();
    if let Some((map, combined)) = resolved {
        if !combined {
            trials.truncate(2);
        }
        let [regular, flipped] = packed_roots(data, map, None)?;
        for t in &mut trials[1..] {
            t.root = regular;
        }
        // The cold tail must change with the cache explicitly disabled.
        trials.push(Trial {
            root: flipped,
            slot: CACHE,
            count: 0,
            flipped: RECORDS,
        });
    }
    Ok(trials)
}

#[test]
fn resolved_material_replay_checks_offsets_and_redirects_only_packed_lights() -> Result<()> {
    let map = "index\tslot\tdword\tneeds_bias\tuser\n0\t0\t216\t1\t8\n2\t1\t80\t0\t9";
    let mut data = inputs(&SHADERS[0].0[..16], BIAS);
    let n = data.len();
    let steps = trials(&mut data, Some((map, true)))?;
    assert_eq!(steps[0].root, SHIFT_BASE);
    assert_eq!(steps[1].root, n);
    assert_eq!(&data[n..n + 3], &[LIGHTS as u32, BIAS as u32, GRID as u32]);
    let p = steps.last().unwrap().root;
    assert_eq!(
        &data[p..p + 3],
        &[(LIGHTS + 1) as u32, BIAS as u32, GRID as u32]
    );
    assert_eq!(data[A + 27], LIGHTS as u32);
    for bad in [
        map.replace("216", "220"),
        map.replace("216", "208"),
        map.replace("80", "104"),
        map.replace("\t9", "\t8"),
        map.replace("2\t1\t80", "1\t1\t80"),
    ] {
        assert!(packed(&data, &bad, None).is_err());
    }
    for (_, shift) in WINDOWS {
        data[SHIFT_BASE + LIGHTS] = shift as u32;
        data[SHIFT_BASE + LIGHTS + 1] = shift as u32 ^ 4;
        let [regular, flipped] = packed_roots(&mut data, map, None)?;
        assert_eq!(data[regular + 1], shift as u32);
        assert_eq!(data[flipped + 1], shift as u32 ^ 4);
        assert_eq!(data[regular + 2], data[flipped + 2]);
        assert_eq!(data[A + 27], LIGHTS as u32);
    }
    data[SHIFT_BASE + LIGHTS] = 7;
    assert!(packed(&data, map, None).is_err());
    Ok(())
}

fn verify_targets(data: &[u32], trials: &[Trial], rows: Option<usize>, hair: bool) -> Result<()> {
    let limit = rows.unwrap_or(COUNT);
    let pixel = |draw: usize, p: usize| {
        let out = &data[COLOR_START + draw * 3 * PIXELS..];
        [out[p * 2], out[p * 2 + 1], out[2 * PIXELS + p]]
    };
    for (draw, t) in trials.iter().enumerate() {
        let count = t.flipped;
        let mut changed = [[0usize; 2]; TILES_X];
        for (x, y) in positions() {
            let p = y * W + x;
            let original = pixel(0, p);
            let actual = pixel(draw, p);
            if rows.is_some() && draw == 3 {
                ensure!(actual == pixel(2, p), "flipped control mismatch at {x},{y}");
            }
            if !covered(x, y) {
                ensure!(
                    actual == GUARD,
                    "draw {draw} wrote a depth hole at {x},{y}: {actual:x?}"
                );
                continue;
            }
            ensure!(
                actual[..2] != GUARD[..2] && actual[2] != GUARD[2],
                "draw {draw} missed covered pixel at {x},{y}: {actual:x?}"
            );
            if actual != original {
                ensure!(
                    count != 0,
                    "draw {draw} at {x},{y}: expected {original:x?}, got {actual:x?}"
                );
                changed[x / 8][0] += usize::from(actual[..2] != original[..2]);
                changed[x / 8][1] += usize::from(actual[2] != original[2]);
            }
        }
        if count > 0 {
            // Empty tile, five single-light columns and one two-light
            // column. The final column covers degenerate inputs that may
            // make no contribution, so omit it from the positive checks.
            for (x, id) in [usize::MAX, 0, limit - 1, 31, 32, limit, 31]
                .into_iter()
                .enumerate()
            {
                let hit = id < count;
                ensure!(
                    (changed[x][0] != 0) == hit && ((changed[x][1] != 0) == hit || (hair && hit)),
                    "flipped count {count}, column {x} expected change={hit}, changed {changed:?}"
                );
            }
        }
    }
    if hair {
        // With these inputs the packed hair lobe is independent of the
        // light direction. Both control draws must still match bitwise.
        ensure!(
            positions().any(|(x, y)| covered(x, y) && pixel(0, y * W + x)[2] != 0),
            "empty packed hair response"
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Replay<'a> {
    Records,
    Resolved(&'a str, bool),
    Rows {
        count: usize,
        bias: usize,
        map: Option<&'a str>,
        origins: Option<&'a str>,
        cbv: bool,
        views: &'a [vint_shader::emit::ConstantView],
        planes: bool,
    },
    Command,
}

fn indirect_draw(device: &ID3D12Device) -> Result<ID3D12CommandSignature> {
    let arg = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW,
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: 16,
        NumArgumentDescs: 1,
        pArgumentDescs: &arg,
        NodeMask: 0,
    };
    let mut command = None;
    // SAFETY: One DRAW and no root or buffer arguments.
    unsafe {
        device.CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut command)?;
    }
    command.context("indirect material draw")
}

fn draw(
    h: &Host,
    root: &ID3D12RootSignature,
    control: &ID3D12PipelineState,
    companion: &ID3D12PipelineState,
    id: &str,
    replay: Replay<'_>,
) -> Result<()> {
    let device = &h.device;
    let list = h.new_list()?;
    let command = matches!(replay, Replay::Command)
        .then(|| indirect_draw(device))
        .transpose()?;
    let (rows, bias, source_words) = match replay {
        Replay::Rows { count, bias, .. } => {
            ensure!(matches!(count, 384 | 1024) && matches!(bias, 0 | 4 | 8 | 12));
            (Some(count), bias, count * LIGHT_WORDS + bias / 4)
        }
        Replay::Command => (Some(384), 0, 384 * LIGHT_WORDS),
        _ => (None, BIAS, SOURCE_WORDS),
    };
    let decode = if rows.is_none() || command.is_some() {
        let root = light_records::signature(device)?;
        let cs = super::companion(device, &root, light_records::CODE, "material decode")
            .context("material decode PSO")?;
        let records = || {
            h.uav_buffer(Pool::Bind, light_records::CAPACITY)
                .context("records UAV")
        };
        ensure!(light_records::CAPACITY == (COUNT * 48) as u64);
        let buffers = if command.is_some() {
            let scratch = list.light_record_buffer().context("list scratch")?;
            [scratch.clone(), scratch]
        } else {
            [records()?, records()?]
        };
        Some((root, cs, buffers))
    } else {
        None
    };
    let surface = |format, bytes, flags| {
        Surface::with_format(device, W as u32, H as u32, format, bytes, flags)
    };
    let depth = surface(DEPTH, 4, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)?;
    let planes = depth_layout(device, &depth)?;
    let targets = [
        surface(TARGETS[0], 8, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET)?,
        surface(TARGETS[1], 4, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET)?,
    ];
    let cbv = matches!(replay, Replay::Rows { cbv: true, .. });
    let mut data = inputs(id, bias);
    if matches!(replay, Replay::Rows { planes: true, .. }) {
        // Both descriptor windows use the same basis. Only the last
        // coefficient of the last plane changes. A difference between the
        // two controls must therefore come from the dynamic 16-byte read.
        for side in 0..2 {
            let start = LIGHTS * RAW + side * SOURCE_WORDS + bias / 4;
            for i in 0..RECORDS {
                let at = start + i * LIGHT_WORDS;
                let light = &mut data[at..at+LIGHT_WORDS];
                // The type bit at +24 bypasses the plane loop unless
                // enabled. The rejected class must stay rejected.
                light[6] = light_source(i, false)[6];
                if i % 32 != 30 {
                    light[6] |= 1 << 24;
                }
                let count = 1 + i % 5;
                light[15] |= (count as u32) << 24;
                for j in 0..count {
                    let lane = 40 + j * 8;
                    let w = if side == 1 && j+1 == count {0.35} else {1.0};
                    light[lane..lane+4].copy_from_slice(
                        &[0.001f32,-0.002,0.003,w].map(f32::to_bits));
                }
            }
        }
    }
    let payload = match replay {
        Replay::Rows { views, .. } => views,
        _ => &[][..],
    };
    let inline = (!payload.is_empty()
        || matches!(
            replay,
            Replay::Rows {
                origins: Some(_),
                ..
            }
        ))
        && matches!(bias, 8 | 12);
    if inline {
        inline_constants(&mut data);
        if !payload.is_empty() {
            // The deliberately invalid inline origin used in the offset
            // fixture must not be used as a root. Exercise both the first
            // zero page and the final live 4 KiB instead.
            for a in [A, ALTERNATE_A] {
                data[a + 177] = 0x8000_0000 | (RAW / 4) as u32;
            }
        }
    }
    let mut trials = match replay {
        Replay::Records => trials(&mut data, None)?,
        Replay::Resolved(map, combined) => trials(&mut data, Some((map, combined)))?,
        // A real SRV boundary with nonzero bytes beyond it. Draw each
        // source with both PSOs. Only Command uses a decode dispatch.
        Replay::Rows { .. } | Replay::Command => {
            let count = rows.unwrap();
            // Reuse one scratch buffer for forward, flipped and forward
            // again in a single command list, each against its own control.
            // Then redirect only the CS, keeping the unflipped graphics
            // input. This final draw must differ on every visible hot tile.
            [0, 0, count, count, 0, 0, 0, count]
                .into_iter()
                .take(if command.is_some() { 8 } else { 4 })
                .map(|flipped| Trial {
                    root: SHIFT_BASE,
                    slot: 0,
                    count: 0,
                    flipped,
                })
                .collect()
        }
    };
    if let Replay::Rows {
        map: Some(map),
        origins,
        ..
    } = replay
    {
        let [regular, flipped] = packed_roots(&mut data, map, origins)?;
        if cbv {
            ensure!(regular.is_multiple_of(64) && flipped.is_multiple_of(64));
        }
        trials[1].root = regular;
        trials[3].root = flipped;
    }
    let mut images = vec![(clusters(device)?, data.len() * 4)];
    for plane in 0..PLANES {
        for y in 0..TILES_Y {
            let start = data.len();
            data.extend((0..TILES_X).map(|x| grid(x, y, plane, rows.unwrap_or(COUNT))));
            data.resize(start + 64, 0);
        }
    }
    for (_, color) in IMAGES {
        let texture = surface(DXGI_FORMAT_R32G32B32A32_FLOAT, 16, D3D12_RESOURCE_FLAG_NONE)?;
        images.push((texture, data.len() * 4));
        data.extend(color.map(f32::to_bits).repeat(PIXELS));
    }
    let guard = data.len() * 4;
    data.extend(GUARD[..2].repeat(PIXELS));
    data.resize(data.len() + PIXELS, GUARD[2]);
    let args = (data.len() * 4) as u64;
    if command.is_some() {
        data.extend([3, 1, 0, 0]);
    }
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("upload")?;
    // SAFETY: The mapped allocation has room for this entire upload image.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
    }
    let heap = views(
        device,
        &upload,
        decode.as_ref().map(|d| (&d.2, rows.unwrap_or(COUNT))),
        &images,
        source_words,
        inline,
    )?;
    // The pinned root enables direct indexing of both heaps. These
    // programs use only the static samplers serialized into that root.
    // SAFETY: One live shader-visible sampler heap for the entire draw list.
    let samplers: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })?
    };
    let words = COLOR_START + 3 * PIXELS * trials.len();
    let back = h
        .read_back_buffer(Pool::ReadBack, (words * 4) as u64)
        .context("readback")?;
    let l = &list.list;
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let ps = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let render = D3D12_RESOURCE_STATE_RENDER_TARGET;
    let write = D3D12_RESOURCE_STATE_DEPTH_WRITE;
    let read = D3D12_RESOURCE_STATE_DEPTH_READ;
    // SAFETY: All resources, views and pipelines stay live through completion.
    // The image and readback offsets are multiples of 512. Both color targets
    // have exact pitches at W=64. Each draw receives fresh sentinel pixels.
    let result = unsafe {
        for (image, offset) in &images {
            l.CopyTextureRegion(
                &image.location(),
                0,
                0,
                0,
                &image.buffer(&upload, *offset),
                None,
            );
            l.ResourceBarrier(&[transition(&image.texture, dst, ps)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone()), Some(samplers.clone())]);
        if let Some((signature, cs, cache)) = &decode
            && command.is_none()
        {
            l.SetComputeRootSignature(signature);
            l.SetPipelineState(cs);
            for (i, resource) in cache.iter().enumerate() {
                l.ResourceBarrier(&[transition(resource, D3D12_RESOURCE_STATE_COMMON, uav)]);
                let input = [(LIGHTS + i) as u32, BIAS as u32, COUNT as u32, 0];
                l.SetComputeRoot32BitConstants(0, 4, input.as_ptr().cast(), 0);
                l.SetComputeRootUnorderedAccessView(1, resource.GetGPUVirtualAddress());
                l.Dispatch(COUNT.div_ceil(64) as u32, 1, 1);
                l.ResourceBarrier(&[transition(resource, uav, ps)]);
            }
        }

        l.ResourceBarrier(&[transition(&depth.texture, dst, write)]);
        let dsv = h.dsv(&depth.texture, None);
        let flags = D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL;
        l.ClearDepthStencilView(dsv, flags, 21845. * (1. / 65535.), 0x5a, None);
        let holes: Vec<RECT> = positions()
            .filter(|&(x, y)| !covered(x, y))
            .map(|(x, y)| RECT {
                left: x as i32,
                top: y as i32,
                right: x as i32 + 1,
                bottom: y as i32 + 1,
            })
            .collect();
        l.ClearDepthStencilView(dsv, flags, 0.75, 0xa5, Some(&holes));
        l.ResourceBarrier(&[transition(&depth.texture, write, src)]);
        copy_depth(l, &depth, &back, &planes, false);
        l.ResourceBarrier(&[transition(&depth.texture, src, read)]);
        let read_view = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: DEPTH,
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            Flags: D3D12_DSV_FLAG_READ_ONLY_DEPTH | D3D12_DSV_FLAG_READ_ONLY_STENCIL,
            ..Default::default()
        };
        let dsv = h.dsv(&depth.texture, Some(&read_view));
        let rtvs = [0, 1].map(|i| h.rtv(i as u32, Some(&targets[i].texture), None));
        l.SetGraphicsRootSignature(root);
        l.SetGraphicsRoot32BitConstants(0, 12, [0u32; 12].as_ptr().cast(), 0);
        let table = heap.GetGPUDescriptorHandleForHeapStart();
        l.SetGraphicsRootDescriptorTable(1, table);
        l.SetGraphicsRootDescriptorTable(3, table);
        l.RSSetViewports(&[D3D12_VIEWPORT {
            Width: W as f32,
            Height: H as f32,
            MaxDepth: 1.,
            ..Default::default()
        }]);
        l.RSSetScissorRects(&[RECT {
            left: 0,
            top: 0,
            right: W as i32,
            bottom: H as i32,
        }]);
        l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        for (draw, t) in trials.iter().enumerate() {
            for (i, target) in targets.iter().enumerate() {
                if draw > 0 {
                    l.ResourceBarrier(&[transition(&target.texture, src, dst)]);
                }
                let from = target.buffer(&upload, guard + i * PIXELS * 8);
                l.CopyTextureRegion(&target.location(), 0, 0, 0, &from, None);
                l.ResourceBarrier(&[transition(&target.texture, dst, render)]);
            }
            let mut ud = [0u32; 12];
            // A packed companion must follow only its t253 image. The
            // flipped control instead selects the alternate t252 table.
            let a = if rows.is_some() && t.flipped != 0 && t.root == SHIFT_BASE {
                ALTERNATE_A
            } else {
                A
            };
            ud[8..].copy_from_slice(&[
                (a * 32) as u32,
                (B * 32) as u32,
                t.slot as u32,
                t.count as u32,
            ]);
            // The last control and CS-only redirection deliberately rely
            // on the graphics state restored by Binding::end.
            if command.is_none() || draw < 6 {
                l.SetGraphicsRoot32BitConstants(2, 12, ud.as_ptr().cast(), 0);
                let shift_root = if cbv { SHIFT_BASE } else { t.root };
                l.SetGraphicsRootShaderResourceView(
                    4,
                    upload.GetGPUVirtualAddress() + (shift_root * 4) as u64,
                );
                if cbv && t.root != SHIFT_BASE {
                    l.SetGraphicsRootConstantBufferView(
                        5,
                        upload.GetGPUVirtualAddress() + (t.root * 4) as u64,
                    );
                    if !payload.is_empty() {
                        let base = upload.GetGPUVirtualAddress();
                        let addresses = super::resolved::constant_addresses(
                            payload,
                            &data[t.root..],
                            |index| {
                                let index = index as usize;
                                if inline && index == SHARED {
                                    Some((base, (4 * LIGHTS * RAW) as u64))
                                } else if index < LIGHTS {
                                    Some((base + (4 * index * RAW) as u64, (4 * RAW) as u64))
                                } else {
                                    None
                                }
                            },
                        )
                        .context("material raw root outside fixture")?;
                        for (i, &address) in addresses[..payload.len()].iter().enumerate() {
                            l.SetGraphicsRootShaderResourceView(6 + i as u32, address);
                        }
                    }
                }
                l.SetPipelineState(
                    if command.is_some() || draw == 0 || (rows.is_some() && draw == 2) {
                        control
                    } else {
                        companion
                    },
                );
            }
            l.OMSetRenderTargets(2, Some(rtvs.as_ptr()), false, Some(&dsv));
            if let Some(signature) = &command {
                let run = || {
                    l.ExecuteIndirect(signature, 1, &upload, args, None::<&ID3D12Resource>, 0);
                };
                let native = draw % 2 == 1;
                let old = crate::cardzones::title_records(Some("phase 1: lighting"));
                {
                    #[cfg(feature = "bench")]
                    let _light = crate::cardzones::lighting::command(
                        &list,
                        if native {
                            "indirect-material-draw"
                        } else {
                            "indirect-draw"
                        },
                        [1, 16, 0],
                    );
                    if native {
                        let (root, cs, _) = decode.as_ref().unwrap();
                        let i = usize::from(t.flipped != 0);
                        light_records::replay_command(
                            &list,
                            [control, companion],
                            (root, cs),
                            [
                                (LIGHTS + i) as u32,
                                bias as u32,
                                rows.unwrap() as u32,
                                (CACHE + i) as u32,
                            ],
                            run,
                        );
                    } else {
                        run();
                    }
                }
                crate::cardzones::title_records(old);
            } else {
                l.DrawInstanced(3, 1, 0, 0);
            }
            l.OMSetRenderTargets(0, None, false, None);
            for (i, target) in targets.iter().enumerate() {
                l.ResourceBarrier(&[transition(&target.texture, render, src)]);
                let offset = COLOR_START + (draw * 3 + i * 2) * PIXELS;
                let to = target.buffer(&back, 4 * offset);
                l.CopyTextureRegion(&to, 0, 0, 0, &target.location(), None);
            }
        }
        l.ResourceBarrier(&[transition(&depth.texture, read, src)]);
        copy_depth(l, &depth, &back, &planes, true);
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let data = std::slice::from_raw_parts(ptr.cast::<u32>(), words).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        data
    };
    verify_depth(&result, &planes)?;
    verify_targets(&result, &trials, rows, id == HAIR)
}

fn pinned(path: PathBuf, digest: &str) -> Result<Vec<u8>> {
    vint_core::ensure_outside_repo(&path)?;
    let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    ensure!(
        blake3::hash(&bytes).to_hex().as_str() == digest,
        "pin mismatch {}",
        path.display()
    );
    Ok(bytes)
}

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_MATERIAL_DIR + VINT_NATIVE_MATERIAL_CANDIDATE_DIR"]
fn material_reference() -> Result<()> {
    decoded_materials(Replay::Records)
}

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_MATERIAL_DIR + VINT_NATIVE_MATERIAL_CANDIDATE_DIR"]
fn material_decode_command_reference() -> Result<()> {
    decoded_materials(Replay::Command)
}

fn decoded_materials(replay: Replay<'_>) -> Result<()> {
    let dir =
        PathBuf::from(std::env::var_os("VINT_NATIVE_MATERIAL_DIR").context("material controls")?);
    let candidates = PathBuf::from(
        std::env::var_os("VINT_NATIVE_MATERIAL_CANDIDATE_DIR").context("material companions")?,
    );
    let h = host().context("D3D12 adapter")?;
    for (stem, original, candidate) in SHADERS {
        let id = &stem[..16];
        let file = |suffix: &str| dir.join(format!("{stem}.{suffix}"));
        pinned(file("state"), STATE)?;
        let bytes = pinned(file("rootsig"), ROOT)?;
        let ps = pinned(file("ps.dxil"), original)?;
        let variant = pinned(candidates.join(format!("{id}.ps.dxil")), candidate)?;
        ensure!(ps != variant, "unchanged companion {id}");
        // SAFETY: The serialized signature lives through creation.
        let root: ID3D12RootSignature = unsafe { h.device.CreateRootSignature(0, &bytes)? };
        let control = graphics(&h.device, &root, &ps).context("control PSO")?;
        let companion = graphics(&h.device, &root, &variant).context("companion PSO")?;
        draw(h, &root, &control, &companion, id, replay)
            .with_context(|| format!("material {id}"))?;
        if matches!(replay, Replay::Command) {
            println!(
                "{id} matched three repeated decoder dispatches and indirect controls, verified CS-only redirection, profiling={}",
                crate::cardzones::profiling()
            );
        } else {
            println!(
                "{id} matched both MRTs, coverage and D24S8, verified cached and uncached lights"
            );
        }
    }
    Ok(())
}

// Pinned output of pipeline::created::audit::native_resolved_inputs using
// the same host and translator choices as the captures above. Each triple
// is the layout, resolved PS and combined PS, in SHADERS order.
const RESOLVED: [(&str, &str, &str); 3] = [
    (
        "f3e212b8b2aee6b52876565a7205125c89bdfbd26ed7b87b79d643983b42aa30",
        "e4e2c4154819ec2b6d8486dc3673142f600b3b8d3a2eeb9281f5776be7f96ce2",
        "786b03993323de25fc3c9bc855dd7ed8ac940fb378a741a39bf2fdee9d8560ee",
    ),
    (
        "7e5ea17619d5c334a3d92462da334dc34c38e491f585c586564b32258285df65",
        "708cc3f5a318623651374e2a0dcf0c37fa563b604834bd3bbafad15970bfcf02",
        "d79ea9ec24d4d602477e4ea099960118cfc29a83f5a67953e4a6d2716b2b2b6e",
    ),
    (
        "5e90676be32acddc513deae5fe16f7bf8ba6ae9603917f93d993102a03796b5b",
        "695aed532d3b2b462acedbaa19eba64668f8e136d33d240f6a114908101cb347",
        "a7ae8c750744911d9bcb09c0495e8ba6b8fbe0983a4c1323a2ee5a60d0229c41",
    ),
];

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_MATERIAL_DIR + VINT_NATIVE_RESOLVED_CANDIDATE_DIR"]
fn resolved_material_reference() -> Result<()> {
    let dir =
        PathBuf::from(std::env::var_os("VINT_NATIVE_MATERIAL_DIR").context("material controls")?);
    let candidates = PathBuf::from(
        std::env::var_os("VINT_NATIVE_RESOLVED_CANDIDATE_DIR").context("resolved companions")?,
    );
    let h = host().context("D3D12 adapter")?;
    for ((stem, original, _), (layout, resolved, both)) in SHADERS.into_iter().zip(RESOLVED) {
        let id = &stem[..16];
        let file = |suffix: &str| dir.join(format!("{stem}.{suffix}"));
        pinned(file("state"), STATE)?;
        let bytes = pinned(file("rootsig"), ROOT)?;
        let ps = pinned(file("ps.dxil"), original)?;
        pinned(candidates.join(format!("{id}.control.ps.dxil")), original)?;
        // SAFETY: The serialized signature lives through creation.
        let root: ID3D12RootSignature = unsafe { h.device.CreateRootSignature(0, &bytes)? };
        let control = graphics(&h.device, &root, &ps).context("control PSO")?;
        for (suffix, combined, hash) in [("", false, resolved), (".combined", true, both)] {
            let path = |ext: &str| candidates.join(format!("{id}{suffix}.ps.{ext}"));
            let code = pinned(path("dxil"), hash)?;
            let map = String::from_utf8(pinned(path("tsv"), layout)?)?;
            ensure!(code != ps, "unchanged resolved shader {id}{suffix}");
            let companion = graphics(&h.device, &root, &code).context("resolved PSO")?;
            draw(
                h,
                &root,
                &control,
                &companion,
                id,
                Replay::Resolved(&map, combined),
            )
            .with_context(|| format!("resolved material {id}{suffix}"))?;
            println!(
                "{id}{suffix} matched both MRTs, coverage and D24S8, verified packed t253 redirect"
            );
        }
    }
    Ok(())
}

// The row-only companion uses all six material programs on the same
// graphics root. Match the analysis stem, control and candidate per PS.
const ROWS: [(&str, &str, &str); 6] = [
    (
        SHADERS[0].0,
        SHADERS[0].1,
        "a86f3753fe505b6f138208333ee610142d9efe4bb986f1850dfa1fd356737106",
    ),
    (
        SHADERS[1].0,
        SHADERS[1].1,
        "08903880be74c06abd6ddd6c05cc5741388d3ab5525020c127eea65159ebd95a",
    ),
    (
        SHADERS[2].0,
        SHADERS[2].1,
        "63cf5efafb696e5ed480189d6782b904d6c4fc019edb830a537095faa069084c",
    ),
    (
        "a944b2f732760372-1586874ce13aa3b4a24d4e7bee20469a",
        "690611b9f12cc1ed00cabfdca2f4c6daa595c0a891c2eb7d3dd2cad54b4eede8",
        "551d5e2bb4254191e965f2596c46061b2624052b7cd81547d494a64102c2f15c",
    ),
    (
        "1702071f810bed34-6cc65cfc297c0026dff8c95885e59441",
        "ee0379436073e150d462335f73daa954a4f334dbed4910c7867d06df3a398c4f",
        "8dbe63ee9442e024a143eea93294548559aab8d1f06bb021eb19270c59ffe938",
    ),
    (
        "1cd9bc634417a981-21c98f1449b2eedd51e8ecd379b2723d",
        "f5af0f391ed5b6782bcf2f697ccf9bbf264f8843e1ce7b60cee70a6bd5925cb5",
        "d97d629a12ca1e721bc36d423c222af6dfb3d306f0743b73877d8018a898cb40",
    ),
];
const WINDOWS: [(usize, usize); 4] = [(384, 0), (384, 12), (1024, 4), (1024, 8)];

// Resolved layout and coalesced PS. The private audit verifies the same
// layout with and without the row optimization, for every program.
const RESOLVED_ROWS: [(&str, &str); 6] = [
    (
        RESOLVED[0].0,
        "63d609a652beeec89791dd02dc405e4b3e37993b6d24579fa39a0db6efc85a5e",
    ),
    (
        RESOLVED[1].0,
        "659b27f17eb7875b2511dd2b39853c60e94b715556dbec1148ddd9ccbe5349aa",
    ),
    (
        RESOLVED[2].0,
        "9e6969d1dcbf2e6415a30c4250775d788acae9f56fff5b3c471e942fb45cb337",
    ),
    (
        "5e1551bc72517024cba141f6b1cc9de401d011d33bcdb23dfefebafc823759bc",
        "3952dcd1dedc55694f7be83f5323a2ddccf0709f07ca45674afab75a6599bfd8",
    ),
    (
        RESOLVED[0].0,
        "35aa0c093a40a089b4e5f38782b6f0f97bb4349c4d5007df783008db4b7b6599",
    ),
    (
        "f22acddd5eaa87b4a5943ff33d9a30c102268300f39f7e927df982791db0185b",
        "24d331db265682be883c389fb540e7e04e52b5642f900a45c609273d3db53ace",
    ),
];

#[test]
fn light_rows_material_views_are_distinct_and_hide_real_tail_data() {
    for ((stem, _, _), source) in ROWS.into_iter().zip(light_records::SOURCES) {
        let id = &stem[..16];
        assert_eq!(id, &source[..16]);
        for (count, bias) in WINDOWS {
            let data = inputs(id, bias);
            assert_eq!(data[ALTERNATE_A + 27], (LIGHTS + 1) as u32);
            assert_eq!(data[A + 27], LIGHTS as u32);
            for base in [A, ALTERNATE_A] {
                let slot = data[base + 27] as usize;
                assert_eq!(data[SHIFT_BASE + slot] as usize, bias);
                let end =
                    LIGHTS * RAW + (slot - LIGHTS) * SOURCE_WORDS + count * LIGHT_WORDS + bias / 4;
                assert_ne!(data[end + 6], 0);
                assert_ne!(data[end + 16], 0);
                assert_eq!(data[end + 6], data[end + 6 - LIGHT_WORDS]);
            }
            assert_eq!((grid(2, 1, 0, count) & 65535) as usize * 32 + 31, count - 1);
            assert_eq!((grid(5, 1, 0, count) & 65535) as usize * 32, count);
        }
    }
}

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_MATERIAL_DIR + VINT_NATIVE_LIGHT_ROWS_CANDIDATE_DIR"]
fn light_rows_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::Rows)
}

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_MATERIAL_DIR + VINT_NATIVE_LIGHT_ROWS_CANDIDATE_DIR"]
fn resolved_light_rows_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::ResolvedRows)
}

// Each row pins the plain constant packet and the same packet with
// grouped light reads. Compare both with the original t252/t253 PSO.
const BANK: [(&str, &str); 6] = [
    (
        "7ecb8bf12422a95743824922456509814b9e449efacac45af271709955becb8d",
        "7c0d72e9baeb57636e07d0343b20c505fd4b39c0a93da2a5df20669d19d54a09",
    ),
    (
        "e7980daa0850f01c04096ec2a14b878bb817c078ce2b8dc8148d72fb9e7c0d83",
        "fc08e18ce6a45ab100781ab2233800286ec06506d0bd1b128f903f1a3e7d6f5f",
    ),
    (
        "22b01b0fd0888d42fb96905ecaa60b940a4eaf929ad55aa8869ca22921fe78b0",
        "1bdd32b030eba4bb0e6b2714343c2c966336afd24950c49f0128ff45d6137d10",
    ),
    (
        "1f72bd9eb7eefd178d45bdc3e14f6201fc44de0e6ce5b76060985dc7fc4fb5e9",
        "765370a47ec7f8186ad1e5b077e8f4265e62e0d1a3f57d3b4aff870cef602913",
    ),
    (
        "19647ef06a835b67ef9b7e3e12bffd11d7fa29aa18b71554ff87ccf81ba80ed0",
        "2d98f1a9bec52188a830b0bb414e85f51b8dcfa7c37594cd35d9fb38890d3fd9",
    ),
    (
        "976ffffdb046c9c638832610c4e5e930a1a1a33ac22d088082062a37b94c9f6c",
        "495d5085e060f9cdc7cc104e94e054a5c532d05767203ce8aa8cf251a1b406ea",
    ),
];

#[test]
#[ignore = "requires D3D12 and private material, resolved and light-row exports"]
fn bank_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::Bank { rows: false })?;
    replay_rows(MaterialVariant::Bank { rows: true })
}

// Signed output from audit_pixel_variant, with VINT_NATIVE_TILED=1
// and VINT_NATIVE_PRODUCTS=1. Match the same six original PSOs as ROWS.
const PRODUCTS: [&str; 6] = [
    "e1e5f6cc25664c49f19a541dcdf62284b9f18fd216aa2a965bbbb7c76cd82b0d",
    "93aa816a1164a867066e892e94317db6a979b5849b3d41000d67499cdd63005d",
    "80be7ea2eec04757a3eb8fefc29043982e4d09b1724d5d6cb112afd6c5d03fa5",
    "717d2efff2dc83bbbc927442ab27e24468329541690683b00b1447ca3be60e51",
    "d0d5eef51b13ece9665d7c6656a88e927281730e430b5d043c16b05818e78516",
    "8766c5173ddad7b2510a5469135f5192676f4620b0d8902784d6933a49a1f9d2",
];

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_MATERIAL_DIR + VINT_NATIVE_PRODUCTS_DIR"]
fn products_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::Products)
}

// SDK checked, using the same resolved offsets and light rows as the 4K preset.
const PREDICATES: [(&str, &str); 6] = [
    (
        "dd911f618c177b4a35094e8c2fb40809651e7d8a8c2a8c2cedd48dcf2be976e0",
        "63d609a652beeec89791dd02dc405e4b3e37993b6d24579fa39a0db6efc85a5e",
    ),
    (
        "178a8276a7c764a915256c438dc444c8b3364aa6a62ec2ee4d3b888ce80d6178",
        "93b29a6e25efc26744b49bd16f39789cb0f8832b6a8868eee80b8960f5dfd23b",
    ),
    (
        "e0c16f47db7d79d18ae6de19350e58a326e3e682379fe7a8a07e3fd38b8b1011",
        "9623cbddd7979487fb5d37a624be97a717f1084053f6495faa65c37ae7c1bc25",
    ),
    (
        "12310b8246772ca8d750f2ca8dae7ba7433da8b988570c9b7ba1059a645d0d6a",
        "3952dcd1dedc55694f7be83f5323a2ddccf0709f07ca45674afab75a6599bfd8",
    ),
    (
        "968b263133a7ab666ab0755e35d6bd666d5ae25ba2fd9cb851dcdce97bdd631d",
        "b114d3c87bbde363476f2f0c048a11a3d12146bece86e5b1e4a4baf916cb49fa",
    ),
    (
        "87a9dadcf76cebd433e34734ede82d9fe66b7996c28c5a30d24e8a09eb606711",
        "2e4b2640c145b72797ed8baa858cce68b66d5a8a9c4402f5e1a38f614751955b",
    ),
];

#[test]
#[ignore = "requires private resolved light-row exports for both predicate passes"]
fn predicate_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::Magnitude)?;
    replay_rows(MaterialVariant::Demand)
}

const PLANE_DIGESTS: [&str; 6] = [
    "5495d6657e66af9339f40d116dd1db2fd7753901ca11a2acb7f3202a9a8d3929",
    "a1064eb3d93dc8d721b7b971eaf1509523ce8db0334b2e9185a25e5d4d675058",
    "e9f751b3a86bcbcc4d63a1db4fa9615b3bbfe0cd4c26a5b8a2ea97d7d883d3d6",
    "279cac7b001b571a10cd44b6761987145856d41208fcb7986a743e05cf1b9219",
    "45a4eba40ce46d8fb1b1e799e304bad23aea6e8aa0a1c47cfea8d2d0eebdd2fc",
    "94593e11d04e4c3a942d0d6eafaa68492da667a38e8416753b21a2b1478b3fc1",
];

#[test]
#[ignore = "requires private grouped plane reads and D3D12"]
fn plane_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::Planes)
}

const CHAINS: [&str; 6] = [
    "b363347e6ad51dac0955589f00d063c6662e3f31532fd6d3ef261f8db5d22eb6",
    "5694135e82161790d9e1843c057c02f637ddce001b24d2422fcd90e5e4cc8992",
    "e0c16f47db7d79d18ae6de19350e58a326e3e682379fe7a8a07e3fd38b8b1011",
    "12310b8246772ca8d750f2ca8dae7ba7433da8b988570c9b7ba1059a645d0d6a",
    "3a5934965bcbb4c8eeceee798a414093472130dd3c140081ceb6e5ac76027128",
    "87a9dadcf76cebd433e34734ede82d9fe66b7996c28c5a30d24e8a09eb606711",
];

#[test]
#[ignore = "requires VINT_NATIVE_ZERO_CHAINS_DIR grouped, resolved material exports"]
fn chain_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::Chains)
}

#[derive(Clone, Copy, Debug)]
enum MaterialVariant {
    Planes,
    Chains,
    Magnitude,
    Demand,
    Rows,
    ResolvedRows,
    Bank { rows: bool },
    Payload { rows: bool },
    Products,
}

#[test]
#[ignore = "requires pinned constant view exports and D3D12"]
fn payload_material_reference() -> Result<()> {
    replay_rows(MaterialVariant::Payload { rows: false })?;
    replay_rows(MaterialVariant::Payload { rows: true })
}

const PAYLOAD: [(&str, &str); 6] = [
    (
        "9187dedc4ecab522a46fb258bab8c920843958fa405adaf39b910e1fd64144f6",
        "ae982b220ae60266f3f06101b9635e67c717fef6417991b1a1bc1508349a2d2d",
    ),
    (
        "76ebffdd03aeb8a5ec248d126e5694ba1a0a30a6c261442207cf8240257c201d",
        "6cd27f55ddb074cc045fa7dd8a8e27eb5cdbc8ff2050295676a102776fedfad5",
    ),
    (
        "0dfbf25b7f186e6f640d8431a2a5bbf510a277ac5300957096079be53115ca47",
        "1427bee63a9c01c7329a9e8d6e0623e088aefef8f9de44f14b4895522e305774",
    ),
    (
        "fb740143cf8aee1c10f528aec1af73b439c0c9bf5225f3bd937271b32828b88f",
        "bbe0bd824f83c2b8c6c8279e8db8ee3279ff8a081c0dc0d2b1eaad8679cf649e",
    ),
    (
        "ebd7e801891d6c18d682964984f434583297b67ac1b5f72c87c177bb12033da9",
        "3de51706aaf1752de7d1a10d0f57fa35750a324fa6da26bd82ee7822c8e89b59",
    ),
    (
        "0ea23a32b9316d715a37e93ebec7ab0e69d441ed6c0b9b94c4b8dc96f5722af4",
        "746dce3eee06cafc700db274d3d4e92b2ce73256fb1bbf1fabd981e196efd0f0",
    ),
];

fn replay_rows(variant: MaterialVariant) -> Result<()> {
    let dir =
        PathBuf::from(std::env::var_os("VINT_NATIVE_MATERIAL_DIR").context("material controls")?);
    let candidate_dir = match variant {
        MaterialVariant::Planes => "VINT_NATIVE_LIGHT_PLANES_DIR",
        MaterialVariant::Chains => "VINT_NATIVE_ZERO_CHAINS_DIR",
        MaterialVariant::Magnitude => "VINT_NATIVE_ZERO_TESTS_DIR",
        MaterialVariant::Demand => "VINT_NATIVE_LANE_DEMAND_DIR",
        MaterialVariant::Products => "VINT_NATIVE_PRODUCTS_DIR",
        _ => "VINT_NATIVE_LIGHT_ROWS_CANDIDATE_DIR",
    };
    let candidates = PathBuf::from(std::env::var_os(candidate_dir).context(candidate_dir)?);
    let payload = matches!(variant, MaterialVariant::Payload { .. });
    let cbv = payload || matches!(variant, MaterialVariant::Bank { .. });
    let h = host().context("D3D12 adapter")?;
    for (idx, ((stem, original, candidate), (layout, combined))) in
        ROWS.into_iter().zip(RESOLVED_ROWS).enumerate()
    {
        let id = &stem[..16];
        let file = |suffix: &str| dir.join(format!("{stem}.{suffix}"));
        pinned(file("state"), STATE)?;
        let bytes = pinned(file("rootsig"), ROOT)?;
        let ps = pinned(file("ps.dxil"), original)?;
        let mut views = Vec::new();
        let (code, map) = if matches!(variant, MaterialVariant::Products) {
            pinned(candidates.join(format!("{id}.0.ps.dxil")), original)?;
            (
                pinned(candidates.join(format!("{id}.1.ps.dxil")), PRODUCTS[idx])?,
                None,
            )
        } else if matches!(variant, MaterialVariant::Rows) {
            pinned(candidates.join(format!("{id}.control.ps.dxil")), original)?;
            (
                pinned(candidates.join(format!("{id}.ps.dxil")), candidate)?,
                None,
            )
        } else {
            let map = pinned(candidates.join(format!("{id}.resolved.ps.tsv")), layout)?;
            let code = match variant {
                MaterialVariant::ResolvedRows | MaterialVariant::Magnitude | MaterialVariant::Demand | MaterialVariant::Chains | MaterialVariant::Planes => {
                    let digest = match variant {
                        MaterialVariant::Planes => PLANE_DIGESTS[idx],
                        MaterialVariant::Chains => CHAINS[idx],
                        MaterialVariant::Magnitude => PREDICATES[idx].0,
                        MaterialVariant::Demand => PREDICATES[idx].1,
                        _ => combined,
                    };
                    pinned(candidates.join(format!("{id}.resolved.ps.dxil")), digest)?
                }
                MaterialVariant::Payload { rows } => {
                    let (path, pin) = if rows {
                        (
                            candidates.join(format!("{id}.payload-rows.ps")),
                            PAYLOAD[idx].1,
                        )
                    } else {
                        let plain = PathBuf::from(
                            std::env::var_os("VINT_NATIVE_RESOLVED_CANDIDATE_DIR")
                                .context("constant view exports")?,
                        );
                        ensure!(map == pinned(plain.join(format!("{id}.ps.tsv")), layout)?);
                        (plain.join(format!("{id}.payload.ps")), PAYLOAD[idx].0)
                    };
                    let (blob, proof) = super::resolved::checked_payload(path, pin)?;
                    views = proof;
                    blob
                }
                MaterialVariant::Bank { rows: true } => pinned(
                    candidates.join(format!("{id}.bank-rows.ps.dxil")),
                    BANK[idx].1,
                )?,
                MaterialVariant::Bank { rows: false } => {
                    let plain = PathBuf::from(
                        std::env::var_os("VINT_NATIVE_RESOLVED_CANDIDATE_DIR")
                            .context("constant packets")?,
                    );
                    ensure!(map == pinned(plain.join(format!("{id}.ps.tsv")), layout)?);
                    pinned(plain.join(format!("{id}.bank.ps.dxil")), BANK[idx].0)?
                }
                _ => unreachable!(),
            };
            (code, Some(String::from_utf8(map)?))
        };
        ensure!(code != ps, "unchanged {variant:?} shader {id}");
        // SAFETY: The serialized signature lives through creation.
        let root = if cbv {
            crate::pipeline::host::packet_replay_root(&h.device, &bytes, false, payload)?
        } else {
            unsafe { h.device.CreateRootSignature(0, &bytes)? }
        };
        let control = graphics(&h.device, &root, &ps).context("control PSO")?;
        let rows = graphics(&h.device, &root, &code).context("row PSO")?;
        for (count, bias) in WINDOWS {
            draw(
                h,
                &root,
                &control,
                &rows,
                id,
                Replay::Rows {
                    count,
                    bias,
                    map: map.as_deref(),
                    origins: None,
                    cbv,
                    views: &views,
                    planes: matches!(variant, MaterialVariant::Planes),
                },
            )
            .with_context(|| format!("material {id} {variant:?} count={count} bias={bias}"))?;
        }
        println!(
            "{id} {variant:?} matched both directions, MRTs, coverage and D24S8 for {} bounded views",
            WINDOWS.len()
        );
    }
    Ok(())
}

// Both source tables name the same constants, even when the A[27]
// descriptor is flipped. A[178] occupies the final 4 KiB of the inline
// view. A[177] normally points at zeros; exercise a large in-range base
// beyond this fixture's raw SRV instead, preserving its zero reads.
fn inline_constants(data: &mut [u32]) {
    for base in [A, ALTERNATE_A] {
        data[base + 178] = 0x8000_0000 | (7 * RAW / 4) as u32;
        data[base + 177] = 0x87ff_f000;
    }
}

#[test]
fn material_origins_preserve_light_shift_and_reject_wrong_pairs() -> Result<()> {
    let map =
        "index\tslot\tdword\tneeds_bias\tuser\n0\t0\t216\t1\t8\n2\t0\t1416\t0\t8\n3\t0\t1424\t0\t8";
    let pairs = "index\tinline_slot\tlimit\n3\t606783\t999999\n2\t606783\t999999";
    for (_, bias) in WINDOWS {
        let mut data = inputs(&SHADERS[0].0[..16], bias);
        let (ordinary, light) = packed(&data, map, Some(pairs))?;
        assert_eq!(light, 0);
        assert_eq!(&ordinary[4..], &[7, 0, 1, 0]);
        inline_constants(&mut data);
        let (inline, _) = packed(&data, map, Some(pairs))?;
        assert_eq!(inline[..2], ordinary[..2]);
        assert_eq!(
            &inline[4..],
            &[
                SHARED as u32,
                (7 * RAW * 4) as u32,
                SHARED as u32,
                0x7fff_0000
            ]
        );
        for invalid in [
            pairs.replace("3\t606783", "2\t606783"),
            pairs.replace("3\t606783", "0\t606783"),
            pairs.replace("606783", "606784"),
            pairs.replace("999999", "998999"),
        ] {
            assert!(packed(&data, map, Some(&invalid)).is_err());
        }
        data[A + 177] += 1;
        assert!(packed(&data, map, Some(pairs)).is_err());
    }
    Ok(())
}

// Standalone origins, origins with light rows, and the origin-pair map.
// Both PSOs must consume exactly the same table as RESOLVED_ROWS.
const ORIGIN_ROWS: [(&str, &str, &str); 6] = [
    (
        "95a7875fa02ef704ff7cf38d31cb0049f79e5e82524cac9a7990e6e7696c177b",
        "e8e5f6e59260e2f4c225391e2ddb6af1d4240d93532d2d38342dc83c903b1b8e",
        "5e6ee385fe5db2136dfc73699a7d3cb13beb7fa2509be29e67eb5942ee16972f",
    ),
    (
        "fe7323623f25c2c1daab4dec314493c2ea78f2924f96d77c459b78ab60688d0b",
        "4c30d1bfa8601442460182349ea5f436a190cfc344919f94cd94bbdc08d7683b",
        "647ffd4c30016f8ede81ae1bb06ab58db329c4c5d5a0dc41115b31ccc9c6e05c",
    ),
    (
        "333fae674a2c194555ca8f01cc1f922b79e7c52e743245071e53b11e043f3414",
        "4225ae894a39c8d40358ef58001956bbeb21c8b8147ee71f258cf3d8a20a19aa",
        "ebd66ea59813ff7e57f696c2eeedb47914b8ea9560846cb820325bd828210fd5",
    ),
    (
        "446702facd66d2414b0d9ba5a7337aeb5a9fea4cd88a16ad5fd4a276f83462a7",
        "949975e1d834ee644bc76723dedd5af892e7ea1addd1716b21d5a6fcbfcd3979",
        "e911e46091d4f9b711b659794e0c4827eb5e2b89bedbceba793b854dc8f6fd0b",
    ),
    (
        "8aa3859ff78acc38aa3d389e63a023885f939082964d4f308669938c0a458e27",
        "cc9ff5d807218b11d4a3ecda6ab3cdd8a744ec662706e0cae496b507b6c33686",
        "5e6ee385fe5db2136dfc73699a7d3cb13beb7fa2509be29e67eb5942ee16972f",
    ),
    (
        "dcee1a3f6addb59cc069f9b63ca7e10a9400b74e117ad40089495448d9c1a475",
        "850a6c7722a2da6612991a08f010ff5c27caa6566ef58e998574eb201c0f9374",
        "3b2c701bb7a024580c19ff3a575cdea05cfc06168e66a15833d4d4e3c8f0368b",
    ),
];

#[test]
#[ignore = "requires D3D12 and private VINT_NATIVE_MATERIAL_DIR + VINT_NATIVE_LIGHT_ROWS_CANDIDATE_DIR"]
fn resolved_origin_material_reference() -> Result<()> {
    let dir =
        PathBuf::from(std::env::var_os("VINT_NATIVE_MATERIAL_DIR").context("material controls")?);
    let candidates = PathBuf::from(
        std::env::var_os("VINT_NATIVE_LIGHT_ROWS_CANDIDATE_DIR")
            .context("private rows and origins")?,
    );
    let h = host().context("D3D12 adapter")?;
    for (((stem, original, _), (layout, prior)), (plain, grouped, pairs)) in
        ROWS.into_iter().zip(RESOLVED_ROWS).zip(ORIGIN_ROWS)
    {
        let id = &stem[..16];
        let file = |suffix: &str| dir.join(format!("{stem}.{suffix}"));
        pinned(file("state"), STATE)?;
        let bytes = pinned(file("rootsig"), ROOT)?;
        let ps = pinned(file("ps.dxil"), original)?;
        let map = String::from_utf8(pinned(
            candidates.join(format!("{id}.resolved.ps.tsv")),
            layout,
        )?)?;
        let origins = String::from_utf8(pinned(
            candidates.join(format!("{id}.origin.ps.tsv")),
            pairs,
        )?)?;
        pinned(candidates.join(format!("{id}.resolved.ps.dxil")), prior)?;
        ensure!(plain != grouped, "unchanged grouped PS for {id}");
        // SAFETY: The verified serialized signature lives through creation.
        let root = unsafe { h.device.CreateRootSignature(0, &bytes)? };
        let control = graphics(&h.device, &root, &ps).context("control PSO")?;
        for (suffix, pin) in [("origin", plain), ("origin-rows", grouped)] {
            let code = pinned(candidates.join(format!("{id}.{suffix}.ps.dxil")), pin)?;
            ensure!(code != ps && pin != prior, "unchanged {suffix} shader {id}");
            let candidate = graphics(&h.device, &root, &code).context("origin PSO")?;
            for (count, bias) in WINDOWS {
                draw(
                    h,
                    &root,
                    &control,
                    &candidate,
                    id,
                    Replay::Rows {
                        count,
                        bias,
                        map: Some(&map),
                        origins: Some(&origins),
                        cbv: false,
                        views: &[],
                        planes: false,
                    },
                )
                .with_context(|| format!("{id} {suffix} count={count} bias={bias}"))?;
            }
        }
        println!(
            "{id} plain and grouped origins matched both light directions, MRTs, coverage and D24S8 on {} views",
            WINDOWS.len()
        );
    }
    Ok(())
}
