//! Offscreen runs of the scene tone map replacements on made-up parameters.
//! `scene_tone_mappers` needs only the built `target/shader-replace`.
//! `scene_tone_reference` compares the game's own arithmetic in them with the
//! translations of the title's programs: `VINT_HDR_REFERENCE` names a private
//! folder of `<hash>.<stage>.dxil` and of `fullscreen.dxil`, `tone_vs.hlsl`
//! compiled as vs_6_0.
use super::{AT, BT2020, Words};
use crate::{
    host::{Host, host, root_param_constants, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::{mem::transmute_copy, path::Path};
use windows::Win32::{
    Foundation::RECT,
    Graphics::{Direct3D::*, Direct3D12::*, Dxgi::Common::*},
};

const LUT: &str = "9cf35ba02ea589f6.compute";
const LUT_PLAIN: &str = "56a4ccd7485ca6c1.compute";
const OUTPUT: &str = "76cf21306691cd0c.pixel";
const CALIBRATION: &str = "ef40c3effec760ba.pixel";

const EDGE: usize = 16;
const COLORS: usize = 64;
/// Dwords of each block of the constants, and what it holds.
const BLOCK: usize = 256;
const LISTS: usize = 0;
const PARAMS: usize = 1;
const CODING: usize = 2;
const HDR: usize = 3;
const DRAW: usize = 4;
const FRAME_AT: usize = 8 * BLOCK;
/// Heap slots: the blocks at their own numbers, then these.
const OUT: u32 = 8;
const FRAME: u32 = 9;
const NOISE: u32 = 10;

struct Inputs {
    tone: Words,
    blocks: Vec<u32>,
    /// Heap slots of the program's table, one per 32 units.
    list: Vec<u32>,
}

impl Inputs {
    fn new(list: &[usize], tone: Words, peak: f32) -> Self {
        let mut inputs = Self {
            tone,
            blocks: vec![0; FRAME_AT + 4 * COLORS],
            list: list.iter().map(|&v| v as u32).collect(),
        };
        inputs.params(peak);
        inputs.set(CODING, 0, &[1.0 / (EDGE as f32 - 1.0), 0.0, 1.0, 0.0]);
        inputs.set(CODING, 16, &[1.147, 1.264, 1.312, 0.815, 0.803, 0.880, 1.2]);
        // Paper white 250 against a reference of 200 nits, black 0.04.
        inputs.set(HDR, 80, &[250.0, peak]);
        inputs.set(HDR, 92, &[0.9, 0.5]);
        inputs.set(HDR, 104, &[250.0, 0.6]);
        inputs.set(HDR, 120, &[0.04]);
        inputs.set(HDR, 140, &[1.0]);
        inputs.set(HDR, 148, &[1.25]);
        for i in 0..COLORS {
            // Greys from 0 past the peak, then the same with colour.
            let level = 0.01 * 1.28f32.powi(i as i32 % 48) - 0.01;
            let color = match i / 16 {
                2 => [level * 3.0, level * 0.4, level * 0.1],
                3 => [level * 0.2, level * 0.7, level * 1.6],
                _ => [level; 3],
            };
            for (c, v) in color.into_iter().chain([0.5]).enumerate() {
                inputs.blocks[FRAME_AT + 4 * i + c] = v.to_bits();
            }
        }
        inputs
    }

    fn set(&mut self, block: usize, byte: usize, values: &[f32]) {
        for (i, v) in values.iter().enumerate() {
            self.blocks[block * BLOCK + byte / 4 + i] = v.to_bits();
        }
    }

    fn flag(&mut self, block: usize, byte: usize, value: u32) {
        self.blocks[block * BLOCK + byte / 4] = value;
    }

    /// The game's HDR preset: an ACES 1.1 tone scale from `black` to `peak`.
    fn params(&mut self, peak: f32) {
        let black = 0.04f32;
        let stops = 6.5 + 8.5 * (peak / 48.0).log10() / (10000f32 / 48.0).log10();
        let low = [0.18 * (-6.2f32).exp2(), black, 0.0];
        let mid = [0.18f32, 4.8, 1.55];
        let high = [0.18 * stops.exp2(), peak, 0.0];
        self.set(PARAMS, 112, &low);
        self.set(PARAMS, 124, &mid);
        self.set(PARAMS, 136, &high);
        let coefs = |a: [f32; 3], b: [f32; 3], shape: f32| {
            let [ax, ay, bx, by] = [a[0], a[1], b[0], b[1]].map(f32::log10);
            let inc = (bx - ax) / 3.0;
            let end = |y: f32, slope: f32, k: f32| y + slope * k * inc;
            [
                end(ay, a[2], -0.5),
                end(ay, a[2], 0.5),
                ay + shape * (by - ay),
                end(by, b[2], -0.5),
                end(by, b[2], 0.5),
                end(by, b[2], 0.5),
            ]
        };
        self.set(PARAMS, 148, &coefs(low, mid, 0.3));
        self.set(PARAMS, 172, &coefs(mid, high, 0.85));
        // XYZ to Rec.2020 for D65, and back.
        let to_2020 = [
            1.716_651_2,
            -0.355_670_78,
            -0.253_366_28,
            -0.666_684_35,
            1.616_481_2,
            0.015_768_546,
            0.017_639_857,
            -0.042_770_613,
            0.942_103_1,
        ];
        self.set(PARAMS, 196, &to_2020);
        self.set(PARAMS, 232, &BT2020);
        self.set(PARAMS, 268, &[black, peak, 1.0]);
        self.flag(PARAMS, 280, 1);
        self.set(PARAMS, 284, &[0.6, 0.9811]);
        // Linear encoding in the tone map. The output pass has the display
        // block first and PQ at 80.
        self.set(PARAMS, 292, &[2.4, 0.055]);
        self.flag(PARAMS, 300, 4);
        self.flag(PARAMS, 304, 1);
        self.set(PARAMS, 308, &[0.93]);
        self.set(PARAMS, 320, &[1.0, 1.0]);
        self.set(PARAMS, 336, &[0.02, 0.2, -4.0, -2.0, 0.15, 2.0, 10.0, 0.05]);
    }

    /// The output pass reads the display block at the start of its buffer.
    fn output_pass(&mut self) {
        let at = PARAMS * BLOCK;
        let params = self.blocks[at..at + BLOCK].to_vec();
        self.blocks[at..at + 20].copy_from_slice(&params[49..69]);
        self.set(PARAMS, 80, &[2.4, 0.055]);
        self.flag(PARAMS, 88, 3);
        self.flag(PARAMS, 92, 1);
    }
}

fn root(h: &Host, dwords: u32) -> Result<ID3D12RootSignature> {
    let view = |register| D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR {
                ShaderRegister: register,
                RegisterSpace: 1,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let params = [root_param_constants(0, dwords), view(252), view(253)];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        MaxAnisotropy: 1,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &sampler,
        Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
    };
    // SAFETY: the parameters live through serialization, the blob through
    // the signature's creation.
    unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.context("no root signature")?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
        Ok(h.device.CreateRootSignature(0, bytes)?)
    }
}

/// Runs one program: a LUT builder into a 16-cubed volume, or with a vertex
/// shader a blit over 64 pixels. Texels in row order.
fn run(h: &Host, code: &[u8], vertex: Option<&[u8]>, inputs: &Inputs) -> Result<Vec<[f32; 4]>> {
    let device = &h.device;
    let [width, height, depth] = if vertex.is_some() {
        [COLORS, 1, 1]
    } else {
        [EDGE; 3]
    };
    let texels = width * height * depth;
    let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    let root = root(h, if vertex.is_some() { 12 } else { 8 })?;
    let bytecode = |code: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    };
    let texture =
        |depth: Option<usize>, width: usize, height: usize, flags| -> Result<ID3D12Resource> {
            let mut made = None;
            // SAFETY: a plain committed texture.
            unsafe {
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: if depth.is_some() {
                            D3D12_RESOURCE_DIMENSION_TEXTURE3D
                        } else {
                            D3D12_RESOURCE_DIMENSION_TEXTURE2D
                        },
                        Width: width as u64,
                        Height: height as u32,
                        DepthOrArraySize: depth.unwrap_or(1) as u16,
                        MipLevels: 1,
                        Format: format,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Flags: flags,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut made,
                )?;
            }
            made.context("texture")
        };
    let frame = texture(None, COLORS, 1, D3D12_RESOURCE_FLAG_NONE)?;
    let out = if vertex.is_some() {
        texture(None, width, height, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET)?
    } else {
        texture(
            Some(depth),
            width,
            height,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        )?
    };
    let mut data = inputs.blocks.clone();
    data[LISTS * BLOCK..][..inputs.list.len()].copy_from_slice(&inputs.list);
    let shifts = vint_shader::emit::SLOT_STRIDES_COUNT as usize * 4;
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("upload")?;
    let (table, tail) = h
        .upload_buffer(Pool::Upload, shifts as u64)
        .context("shifts")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (texels * 16) as u64)
        .context("readback")?;
    let placed = |buffer: &ID3D12Resource, offset: usize, [w, h, d]: [usize; 3]| {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed for recording while the buffer is live.
            pResource: unsafe { transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: offset as u64,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: w as u32,
                        Height: h as u32,
                        Depth: d as u32,
                        RowPitch: (w * 16) as u32,
                    },
                },
            },
        }
    };
    let whole = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: every range is inside its buffer, row pitches are multiples of
    // 256 and offsets of 512. All objects live through synchronous execution.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        tail.write_bytes(0, shifts);
        tail.cast::<f32>()
            .add(AT)
            .copy_from_nonoverlapping(inputs.tone.as_ptr(), inputs.tone.len());
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // Whole-size, since the programs clamp and fall back to fixed slots.
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: 1_000_000,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + i as usize * step,
        };
        for block in 0..8 {
            device.CreateShaderResourceView(
                &upload,
                Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: (block * BLOCK) as u64,
                            NumElements: BLOCK as u32,
                            Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                            ..Default::default()
                        },
                    },
                }),
                at(block as u32),
            );
        }
        device.CreateShaderResourceView(&frame, None, at(FRAME));
        device.CreateShaderResourceView(
            None,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                        MipLevels: 1,
                        ArraySize: 32,
                        ..Default::default()
                    },
                },
            }),
            at(NOISE),
        );
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        l.CopyTextureRegion(
            &whole(&frame),
            0,
            0,
            0,
            &placed(&upload, FRAME_AT * 4, [COLORS, 1, 1]),
            None,
        );
        l.ResourceBarrier(&[transition(
            &frame,
            copy,
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        )]);
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        let gpu = [upload.GetGPUVirtualAddress(), table.GetGPUVirtualAddress()];
        // The table starts at the first list dword for either stage.
        let words = [0u32; 12];
        // The list needs the pipeline until it has run.
        let (written, _pso) = if let Some(vertex) = vertex {
            let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
            targets[0] = format;
            let mut blend = D3D12_BLEND_DESC::default();
            blend.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let pso: ID3D12PipelineState =
                device.CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                    pRootSignature: transmute_copy(&root),
                    VS: bytecode(vertex),
                    PS: bytecode(code),
                    BlendState: blend,
                    SampleMask: u32::MAX,
                    RasterizerState: D3D12_RASTERIZER_DESC {
                        FillMode: D3D12_FILL_MODE_SOLID,
                        CullMode: D3D12_CULL_MODE_NONE,
                        ..Default::default()
                    },
                    PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                    NumRenderTargets: 1,
                    RTVFormats: targets,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    ..Default::default()
                })?;
            let state = D3D12_RESOURCE_STATE_RENDER_TARGET;
            l.ResourceBarrier(&[transition(&out, copy, state)]);
            l.SetGraphicsRootSignature(&root);
            l.SetPipelineState(&pso);
            l.SetGraphicsRoot32BitConstants(0, 12, words.as_ptr().cast(), 0);
            l.SetGraphicsRootShaderResourceView(1, gpu[0]);
            l.SetGraphicsRootShaderResourceView(2, gpu[1]);
            l.OMSetRenderTargets(1, Some(&h.rtv(0, Some(&out), None)), false, None);
            l.RSSetViewports(&[D3D12_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]);
            l.RSSetScissorRects(&[RECT {
                right: width as i32,
                bottom: height as i32,
                ..Default::default()
            }]);
            l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            l.DrawInstanced(3, 1, 0, 0);
            (state, pso)
        } else {
            let pso: ID3D12PipelineState =
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: transmute_copy(&root),
                    CS: bytecode(code),
                    ..Default::default()
                })?;
            let state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            device.CreateUnorderedAccessView(&out, None, None, at(OUT));
            l.ResourceBarrier(&[transition(&out, copy, state)]);
            l.SetComputeRootSignature(&root);
            l.SetPipelineState(&pso);
            l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, gpu[0]);
            l.SetComputeRootShaderResourceView(2, gpu[1]);
            l.Dispatch(1, 1, EDGE as u32);
            (state, pso)
        };
        l.ResourceBarrier(&[transition(&out, written, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyTextureRegion(
            &placed(&back, 0, [width, height, depth]),
            0,
            0,
            0,
            &whole(&out),
            None,
        );
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut p = std::ptr::null_mut();
        back.Map(0, None, Some(&mut p))?;
        let actual = std::slice::from_raw_parts(p.cast::<[f32; 4]>(), texels).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(actual)
    }
}

fn replacement(name: &str) -> Result<Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/shader-replace")
        .join(format!("{name}.dxil"));
    std::fs::read(&path).with_context(|| format!("build vint first: {}", path.display()))
}

fn tone(mapper: f32, peak: f32, white: f32) -> Words {
    let mut words = [0.0; 12];
    words[..3].copy_from_slice(&[mapper, peak, white]);
    words[3..].copy_from_slice(&BT2020);
    words
}

#[test]
#[ignore = "requires D3D12 SM 6.6 and the built replacements, no title files"]
fn scene_tone_mappers() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let code = replacement(LUT)?;
    let list = [PARAMS, OUT as usize, CODING];
    for (peak, white) in [(400.0, 203.0), (1000.0, 203.0), (600.0, 400.0)] {
        let mut looks = Vec::new();
        for mapper in [1.0, 2.0, 3.0] {
            let mut inputs = Inputs::new(&list, tone(mapper, peak, white), peak);
            let lut = run(h, &code, None, &inputs)?;
            ensure!(
                lut.iter().flatten().all(|v| v.is_finite()),
                "{mapper} {peak}: not finite"
            );
            let grey: Vec<_> = (0..EDGE)
                .map(|i| lut[i * (EDGE * EDGE + EDGE + 1)])
                .collect();
            println!(
                "mapper {mapper} peak {peak} white {white}: {:.3?}",
                grey.iter().map(|g| g[1]).collect::<Vec<_>>()
            );
            for pair in grey.windows(2) {
                ensure!(
                    pair[1][1] >= pair[0][1] - 1e-3,
                    "{mapper} {peak}: greys fall"
                );
            }
            for g in &grey {
                let spread = g[..3].iter().fold(0f32, |m, v| m.max((v - g[1]).abs()));
                ensure!(
                    spread <= 0.01 + 0.01 * g[1],
                    "{mapper} {peak}: tinted grey {g:?}"
                );
            }
            ensure!(
                grey[0][1].abs() < 0.05,
                "{mapper} {peak}: black {:?}",
                grey[0]
            );
            ensure!(
                (0.9 * peak..=1.01 * peak).contains(&grey[EDGE - 1][1]),
                "{mapper} {peak}: top {:?}",
                grey[EDGE - 1]
            );
            // Texel 6 at scene 0.18: the SDR curve's mid grey.
            inputs.set(CODING, 0, &[428.0 / 1023.0 / 6.0]);
            let mid = run(h, &code, None, &inputs)?[6 * (EDGE * EDGE + EDGE + 1)][1];
            let sdr = (4.782f32 / 48.0).powf(0.9811) * white;
            ensure!(
                (mid / sdr - 1.0).abs() < 0.05,
                "{mapper} {peak}: mid grey {mid}, SDR {sdr}"
            );
            looks.push(lut);
        }
        ensure!(looks[0] != looks[1] && looks[1] != looks[2] && looks[0] != looks[2]);
    }
    Ok(())
}

#[test]
#[ignore = "requires private translations in VINT_HDR_REFERENCE"]
fn scene_tone_reference() -> Result<()> {
    let dir = std::env::var_os("VINT_HDR_REFERENCE").context("private folder of translations")?;
    let read = |name: &str| {
        std::fs::read(Path::new(&dir).join(format!("{name}.dxil"))).context(name.to_owned())
    };
    let h = host().context("D3D12 adapter")?;
    let vertex = read("fullscreen")?;
    let mut failed = Vec::new();
    for (name, list) in [
        (LUT, vec![PARAMS, OUT as usize, CODING]),
        (LUT_PLAIN, vec![PARAMS, OUT as usize, CODING]),
        (
            OUTPUT,
            vec![PARAMS, NOISE as usize, FRAME as usize, HDR, DRAW],
        ),
        (CALIBRATION, vec![PARAMS, FRAME as usize]),
    ] {
        let (ours, title) = (replacement(name)?, read(name)?);
        let vertex = name.ends_with("pixel").then_some(&vertex[..]);
        for peak in [400.0, 1000.0] {
            for variant in 0..4 {
                let mut inputs = Inputs::new(&list, [0.0; 12], peak);
                match variant {
                    1 => inputs.set(PARAMS, 332, &[0.3]),
                    2 => inputs.flag(PARAMS, 316, 1),
                    3 => inputs.flag(PARAMS, 312, 1),
                    _ => {}
                }
                if name == OUTPUT {
                    inputs.output_pass();
                }
                let expected = run(h, &title, vertex, &inputs)?;
                let actual = run(h, &ours, vertex, &inputs)?;
                let lit = expected.iter().filter(|v| v[1] != 0.0).count();
                let (mut worst, mut at) = (0f32, 0);
                // Scaling only luminance, the title's gamut compression tints the
                // black texel by 0.06 nits. Its hue there is rounding.
                let skip = usize::from(name == LUT && variant == 2);
                for (i, (a, b)) in actual.iter().zip(&expected).enumerate().skip(skip) {
                    let scale = b[..3].iter().fold(0.01f32, |m, v| m.max(v.abs()));
                    for (a, b) in a.iter().zip(b) {
                        let error = if a.is_finite() == b.is_finite() {
                            (a - b).abs() / scale
                        } else {
                            f32::INFINITY
                        };
                        if error > worst {
                            (worst, at) = (error, i);
                        }
                    }
                }
                println!(
                    "{name} peak {peak} variant {variant}: worst relative error {worst:.2e} at {at}, {:?} against {:?}, {lit} texels lit",
                    actual[at], expected[at]
                );
                if worst > 2e-3 || lit * 2 < expected.len() {
                    failed.push(format!("{name} {peak} {variant}: {worst:.2e}, {lit} lit"));
                }
            }
        }
    }
    ensure!(failed.is_empty(), "{failed:#?}");
    Ok(())
}
