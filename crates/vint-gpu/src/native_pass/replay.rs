//! Test-only, offscreen depth reduction. The private fixture supplies the
//! translated PSO, never game pixels. Generate the same surfaces for each run.
use super::{DEPTH_DXIL, DEPTH_ROOT, DEPTH_TILE};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::PathBuf};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const TILE: u32 = 16;
const SENTINEL: [f32; 4] = [-1., -2., -3., -4.];

#[test]
#[ignore = "requires D3D12 wave64 and VINT_NATIVE_REPLAY_DIR with the analysed depth tile PSO"]
fn reference_twice() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_REPLAY_DIR")
            .context("set VINT_NATIVE_REPLAY_DIR to a private compute analysis directory")?,
    );
    let read = |extension: &str| -> Result<Vec<u8>> {
        let path = dir
            .join("5c6224a6bc3a4066-1fab34ead9687055efd0898807a0769a")
            .with_extension(extension);
        vint_core::ensure_outside_repo(&path)?;
        fs::read(path).with_context(|| format!("read depth tile {extension}"))
    };
    let root = read("rootsig")?;
    let reference = read("dxil")?;
    ensure!(
        blake3::hash(&root).to_hex().as_str() == DEPTH_ROOT,
        "unexpected root signature"
    );
    ensure!(
        blake3::hash(&reference).to_hex().as_str() == DEPTH_DXIL,
        "unexpected control shader"
    );
    ensure!(
        blake3::hash(&reference) != blake3::hash(DEPTH_TILE),
        "candidate equals control"
    );
    let h = host().context("D3D12 hardware required")?;
    println!("{}", h.workload_adapter());
    // SAFETY: The serialized signature lives until creation returns.
    let signature: ID3D12RootSignature = unsafe { h.device.CreateRootSignature(0, &root)? };
    for size in [[259, 293], [3840, 2160]] {
        let expected = dispatch(h, &signature, &reference, size)?;
        // Compare the mathematical maximum first. Use the GPU control to
        // resolve the sign of zero when equal extrema have different signs.
        check_maxima(size, &expected);
        for (name, bytes) in [("control 2", &reference[..]), ("native", DEPTH_TILE)] {
            let actual = dispatch(h, &signature, bytes, size)?;
            assert_eq!(actual.len(), expected.len());
            for (i, (got, want)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!(
                    got.map(f32::to_bits),
                    want.map(f32::to_bits),
                    "{name} {size:?}, texel {i}"
                );
            }
        }
        println!("{size:?} CPU maxima verified, repeated control and native matched bitwise");
    }
    Ok(())
}

#[test]
#[ignore = "requires D3D12 wave64, no title files"]
fn synthetic_depth_tile() -> Result<()> {
    let h = host().context("D3D12 hardware required")?;
    let table = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 252,
        RegisterSpace: 1,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let params = [
        crate::host::root_param_constants(0, 8),
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &table,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
        ..Default::default()
    };
    // SAFETY: The descriptor range and parameters outlive serialization.
    // The blob is consumed before its backing storage goes out of scope.
    let root: ID3D12RootSignature = unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.unwrap();
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
        h.device.CreateRootSignature(0, bytes)?
    };
    let size = [259, 293];
    check_maxima(size, &dispatch(h, &root, DEPTH_TILE, size)?);
    Ok(())
}

fn check_maxima(size: [u32; 2], actual: &[[f32; 4]]) {
    let expected = cpu(size);
    assert_eq!(actual.len(), expected.len());
    for (i, (got, want)) in actual.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "CPU maximum at {size:?}, texel {i}");
    }
}

// The first 16x16 tiles sweep every lane as the unique maximum. Next,
// alternate the sign of zero across all sixteen combinations of quadrants,
// followed by repeated extrema within each wave.
fn depth(x: u32, y: u32) -> f32 {
    if y / TILE == 16 {
        let quadrant = ((y >> 3) & 1) * 2 + ((x >> 3) & 1);
        return if (x / TILE) & (1 << quadrant) == 0 {
            0.0
        } else {
            -0.0
        };
    }
    if y / TILE == 17 {
        return if (x + y).is_multiple_of(2) { 1.0 } else { 0.25 };
    }
    let lane = (y % TILE) * TILE + x % TILE;
    let tile = (y / TILE) * TILE + x / TILE;
    if lane == tile % 256 {
        0.5 + tile as f32 / 8192.0
    } else {
        ((x * 37 + y * 13) % 256) as f32 / 1024.0
    }
}

fn cpu([w, h]: [u32; 2]) -> Vec<[f32; 4]> {
    let mut pixels = Vec::new();
    for y in 0..=h.div_ceil(TILE) {
        for x in 0..=w.div_ceil(TILE) {
            if x * TILE >= w || y * TILE >= h {
                pixels.push(SENTINEL);
                continue;
            }
            let mut maximum = 0f32;
            for row in y * TILE..((y + 1) * TILE).min(h) {
                for col in x * TILE..((x + 1) * TILE).min(w) {
                    maximum = maximum.max(depth(col, row));
                }
            }
            pixels.push([maximum; 4]);
        }
    }
    pixels
}

#[test]
fn odd_depth_edges_and_untouched_border() {
    let pixels = cpu([17, 17]);
    assert_eq!(pixels.len(), 9);
    assert_eq!(pixels[0], [0.5; 4]);
    assert_eq!(pixels[4], [depth(16, 16); 4]);
    for i in [2, 5, 6, 7, 8] {
        assert_eq!(pixels[i], SENTINEL);
    }
}

pub(super) struct Surface {
    pub(super) texture: ID3D12Resource,
    pub(super) footprint: D3D12_SUBRESOURCE_FOOTPRINT,
}

impl Surface {
    pub(super) fn new(d: &ID3D12Device, width: u32, height: u32, output: bool) -> Result<Self> {
        let (format, bytes, flags) = if output {
            (
                DXGI_FORMAT_R32G32B32A32_FLOAT,
                16,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            )
        } else {
            (DXGI_FORMAT_R32_FLOAT, 4, D3D12_RESOURCE_FLAG_NONE)
        };
        Self::with_format(d, width, height, format, bytes, flags)
    }

    pub(super) fn flags(d: &ID3D12Device, width: u32, height: u32) -> Result<Self> {
        Self::with_format(
            d,
            width,
            height,
            DXGI_FORMAT_R32G32B32A32_UINT,
            16,
            D3D12_RESOURCE_FLAG_NONE,
        )
    }

    pub(super) fn with_format(
        d: &ID3D12Device,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        bytes: u32,
        flags: D3D12_RESOURCE_FLAGS,
    ) -> Result<Self> {
        let mut texture = None;
        // SAFETY: All formats are single-plane uncompressed 2D surfaces.
        unsafe {
            d.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: width.into(),
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    Flags: flags,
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
        Ok(Self {
            texture: texture.unwrap(),
            footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: format,
                Width: width,
                Height: height,
                Depth: 1,
                RowPitch: (width * bytes).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT),
            },
        })
    }

    pub(super) fn bytes(&self) -> usize {
        (self.footprint.RowPitch * self.footprint.Height) as usize
    }

    pub(super) fn location(&self) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: Borrowed for recording while the surface is live.
            pResource: unsafe { std::mem::transmute_copy(&self.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        }
    }

    pub(super) fn buffer(
        &self,
        buffer: &ID3D12Resource,
        offset: usize,
    ) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: Borrowed for recording while the backing buffer is live.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: offset as u64,
                    Footprint: self.footprint,
                },
            },
        }
    }
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    shader: &[u8],
    [w, height]: [u32; 2],
) -> Result<Vec<[f32; 4]>> {
    let device = &h.device;
    let (gx, gy) = (w.div_ceil(TILE), height.div_ceil(TILE));
    let src = Surface::new(device, w, height, false)?;
    let dst = Surface::new(device, gx + 1, gy + 1, true)?;
    let align = D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize;
    let src_at = align;
    let dst_at = (src_at + src.bytes()).next_multiple_of(align);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (dst_at + dst.bytes()) as u64)
        .context("upload")?;
    let readback = h
        .read_back_buffer(Pool::ReadBack, dst.bytes() as u64)
        .context("readback")?;
    let list = h.new_list()?;
    let pitch = dst.footprint.RowPitch as usize;
    // SAFETY: A raw lookup table and two non-overlapping, aligned texture
    // footprints fit the upload. Fill only the width of each padded row.
    unsafe {
        mapped.cast::<[u32; 4]>().write([0, 0, 1, 2]);
        for y in 0..height {
            let row = mapped
                .add(src_at + (y * src.footprint.RowPitch) as usize)
                .cast::<f32>();
            for x in 0..w {
                row.add(x as usize).write(depth(x, y));
            }
        }
        for y in 0..=gy {
            let row = mapped.add(dst_at + y as usize * pitch).cast::<[f32; 4]>();
            for x in 0..=gx {
                row.add(x as usize).write(SENTINEL);
            }
        }
        upload.Unmap(0, None);
    }
    // SAFETY: The PSO, heaps, uploads and both textures remain live until
    // synchronous execution completes. Root 0 holds eight b0 words, root 1
    // is t252 space1. Word 5 addresses table slots 2 and 3 in 32-byte units.
    unsafe {
        let pipeline: ID3D12PipelineState =
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: shader.as_ptr().cast(),
                    BytecodeLength: shader.len(),
                },
                ..Default::default()
            })?;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: 3,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        device.CreateShaderResourceView(
            &upload,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        NumElements: 4,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            }),
            at(0),
        );
        device.CreateShaderResourceView(&src.texture, None, at(1));
        device.CreateUnorderedAccessView(&dst.texture, None, None, at(2));
        let l = &list.list;
        for (surface, offset) in [(&src, src_at), (&dst, dst_at)] {
            l.CopyTextureRegion(
                &surface.location(),
                0,
                0,
                0,
                &surface.buffer(&upload, offset),
                None,
            );
        }
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        l.ResourceBarrier(&[
            transition(
                &src.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
            transition(&dst.texture, copy, write),
        ]);
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(&pipeline);
        let words = [0u32, 0, 0, 0, 0, 64, 0, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.Dispatch(gx, gy, 1);
        l.ResourceBarrier(&[transition(
            &dst.texture,
            write,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        l.CopyTextureRegion(&dst.buffer(&readback, 0), 0, 0, 0, &dst.location(), None);
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut data = std::ptr::null_mut();
        readback.Map(0, None, Some(&mut data))?;
        let mut pixels = Vec::new();
        for y in 0..=gy {
            let row = data.cast::<u8>().add(y as usize * pitch).cast::<[f32; 4]>();
            pixels.extend_from_slice(std::slice::from_raw_parts(row, (gx + 1) as usize));
        }
        readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(pixels)
    }
}
