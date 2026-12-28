//! Private pinned control and deferred-level companion. Use synthetic, spatially
//! varying inputs. Perturb each of the three affected planes independently to
//! verify both material branches actually depend on its sampled values.
use super::{deferred, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

type Pixel = [u32; 4];
const BLOCK: usize = 1024;
const B: usize = 128;
const BIAS: usize = 256;
const RAW: [usize; 8] = [1, 6, 8, 9, 16, 101, B, B + 7];
const MASK: usize = 71;
const DEPTH: usize = B + 1;
const COLOR: usize = B + 2;
const TRANSMISSION: usize = B + 3;
const RANGE: usize = B + 4;
const SECOND: usize = B + 5;
const OUT: usize = B + 6;
const PLANES: [usize; 12] = [
    23,
    38,
    69,
    MASK,
    75,
    78,
    DEPTH,
    COLOR,
    TRANSMISSION,
    RANGE,
    SECOND,
    OUT,
];
const W: usize = 32;
const H: usize = 24;

#[derive(Clone, Copy, Debug)]
enum Mask {
    First,
    Second,
    Mixed,
}

#[derive(Clone, Copy, Debug)]
struct Case {
    mask: Mask,
    seed: usize,
    alter: usize,
}
impl Case {
    /// A default one-mip texture, or one level of a two-mip texture.
    /// Rotate the descriptor type independently across B2, B3 and B4.
    fn view(self, slot: usize) -> Option<D3D12_TEX2D_SRV> {
        if !matches!(slot, COLOR | TRANSMISSION | RANGE) {
            return None;
        }
        let (first, count) = match (self.seed + slot - COLOR) % 4 {
            0 => return None,
            1 => (1, 1),
            2 => (1, u32::MAX),
            _ => (0, 1),
        };
        Some(D3D12_TEX2D_SRV {
            MostDetailedMip: first,
            MipLevels: count,
            ..Default::default()
        })
    }

    fn input(self) -> Vec<u32> {
        let mut data = vec![0; (1 + RAW.len()) * BLOCK];
        let shifted = self.seed % 2 == 1;
        for (i, &slot) in RAW.iter().enumerate() {
            let id = i + 1;
            data[slot] = id as u32;
            let bias = if shifted && !matches!(slot, 101 | 135) {
                16
            } else {
                0
            };
            data[BIAS + id] = bias as u32;
            let at = BLOCK * id + bias / 4;
            let row = &mut data[at..at + BLOCK - 4];
            match slot {
                6 => row[..2].copy_from_slice(&[1.125f32.to_bits(), 0.875f32.to_bits()]),
                8 => {
                    row[576 / 4] = 4f32.to_bits();
                    row[592 / 4] = 0.75f32.to_bits();
                    row[596 / 4] = 1f32.to_bits();
                }
                9 => {
                    row[900 / 4] = W as u32;
                    row[904 / 4] = 2;
                    row[1520 / 4] = self.seed as u32;
                }
                101 => {
                    row[424 / 4] = 1f32.to_bits();
                    row[432 / 4] = (1.0 / W as f32).to_bits();
                    row[436 / 4] = (1.0 / 16f32).to_bits();
                    let radius = [2f32, 0., 7., 18., 55., 0.5][self.seed % 6].to_bits();
                    row[1264 / 4] = radius;
                    row[1268 / 4] = radius;
                    row[1280 / 4] = radius;
                }
                B => {
                    row[8 / 4] = 1f32.to_bits();
                    row[56 / 4] = 128f32.to_bits();
                    row[76 / 4] = (1.0 / W as f32).to_bits();
                    row[80 / 4] = (1.0 / 16f32).to_bits();
                }
                _ => {}
            }
        }
        data
    }

    fn pixel(self, slot: usize, x: usize, y: usize, z: usize) -> Pixel {
        let n = (x * 17 + y * 29 + z * 7 + self.seed * 37) % 59;
        let p = (n + 1) as f32 / 64.;
        let opaque = [p, 1. - p, 0.5 * p, 0.25 * p];
        let v = match slot {
            MASK => {
                return [match self.mask {
                    Mask::First => 0,
                    Mask::Second => u16::MAX.into(),
                    Mask::Mixed => {
                        if x % 2 == 0 {
                            0x5555
                        } else {
                            0xaaaa
                        }
                    }
                }; 4];
            }
            // Invalid material id, so neither interpretation of A23 is read.
            69 => [1.; 4],
            DEPTH => [0.5; 4],
            SECOND => [if self.seed % 6 == 5 { 0.5 } else { 0.4 }; 4],
            COLOR if self.alter == COLOR => [0.75; 4],
            TRANSMISSION if self.alter == TRANSMISSION => [0.25, 0.5, 0.75, 0.5 * p],
            TRANSMISSION => [p, 1. - p, 0.5 * p, 0.5 * p],
            RANGE if self.alter == RANGE => [0.125; 4],
            RANGE => {
                [match self.seed % 6 {
                    0 => 1.75,
                    1 => 0.125,
                    2 if n % 2 == 0 => 4.,
                    3 if n % 4 != 0 => 0.25,
                    4 => p * 4.,
                    _ => 1.625 + p * 0.375,
                }; 4]
            }
            OUT => [p + 0.125, 0.375, 0.5, 0.75],
            _ => opaque,
        };
        v.map(f32::to_bits)
    }
}

fn texture(device: &ID3D12Device, slot: usize, view: Option<D3D12_TEX2D_SRV>) -> Result<Surface> {
    match slot {
        MASK => return Surface::flags(device, W as u32, 2),
        75 | 38 | 78 => {}
        COLOR | TRANSMISSION | RANGE if view.is_some() => {}
        OUT => return Surface::new(device, W as u32, H as u32, true),
        _ => {
            let (w, h) = if matches!(slot, COLOR | TRANSMISSION | RANGE) {
                (16, 8)
            } else {
                (W as u32, 16)
            };
            return Surface::with_format(
                device,
                w,
                h,
                DXGI_FORMAT_R32G32B32A32_FLOAT,
                16,
                D3D12_RESOURCE_FLAG_NONE,
            );
        }
    }
    let (dim, w, h, layers) = match slot {
        38 | 78 => (D3D12_RESOURCE_DIMENSION_TEXTURE3D, 16, 8, 4),
        75 => (D3D12_RESOURCE_DIMENSION_TEXTURE2D, 32, 32, 2),
        _ => (D3D12_RESOURCE_DIMENSION_TEXTURE2D, 16, 8, 1),
    };
    let first = view.map_or(0, |v| v.MostDetailedMip);
    let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    let mut texture = None;
    // SAFETY: Uncompressed surfaces, aligned rows. For a narrowed SRV the
    // footprint describes only the subresource exposed by the descriptor.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: dim,
                Width: (w as u64) << first,
                Height: h << first,
                DepthOrArraySize: layers,
                MipLevels: if view.is_some() { 2 } else { 1 },
                Format: format,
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
        texture: texture.context("deferred texture")?,
        footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: format,
            Width: w,
            Height: h,
            Depth: if dim == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
                layers.into()
            } else {
                1
            },
            RowPitch: w * 16,
        },
    })
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
) -> Result<Vec<Pixel>> {
    let device = &h.device;
    let mut data = case.input();
    let mut surfaces = vec![];
    for (i, &slot) in PLANES.iter().enumerate() {
        let id = 1 + RAW.len() + i;
        data[slot] = id as u32;
        let tex = texture(device, slot, case.view(slot))?;
        let at = data.len() * 4;
        let subresources = if slot == 75 { 2 } else { 1 };
        let f = tex.footprint;
        for z in 0..subresources * f.Depth {
            for y in 0..f.Height {
                for x in 0..f.Width {
                    data.extend(case.pixel(slot, x as usize, y as usize, z as usize))
                }
            }
        }
        ensure!(at.is_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize));
        ensure!(data.len() * 4 - at == tex.bytes() * (subresources * f.Depth) as usize);
        surfaces.push((id, slot, tex, subresources, at));
    }
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("deferred upload")?;
    let out = &surfaces.last().unwrap().2;
    let back = h
        .read_back_buffer(Pool::ReadBack, out.bytes() as u64)
        .context("deferred readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: All views, upload ranges and PSOs remain alive through synchronous
    // execution. Descriptor 0 is t252, t253 addresses its own aligned section.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: (1 + RAW.len() + surfaces.len()) as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        for i in 0..=RAW.len() {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: (i * BLOCK) as u64,
                        NumElements: BLOCK as u32,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(&upload, Some(&desc), at(i));
        }
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        for &(id, slot, ref tex, subresources, pos) in &surfaces {
            let view = case.view(slot);
            for n in 0..subresources {
                let mut dst = tex.location();
                dst.Anonymous.SubresourceIndex = n + view.map_or(0, |v| v.MostDetailedMip);
                let src = tex.buffer(&upload, pos + n as usize * tex.bytes());
                l.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            }
            let state = if slot == OUT {
                device.CreateUnorderedAccessView(&tex.texture, None, None, at(id));
                write
            } else {
                let desc = view.map(|d| D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: tex.footprint.Format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: d },
                });
                if matches!(slot, COLOR | TRANSMISSION | RANGE) {
                    ensure!(deferred::single_level(desc.as_ref(), || tex
                        .texture
                        .GetDesc()));
                    ensure!(
                        deferred::single_level(None, || tex.texture.GetDesc()) == desc.is_none()
                    );
                }
                device.CreateShaderResourceView(
                    &tex.texture,
                    desc.as_ref().map(std::ptr::from_ref),
                    at(id),
                );
                read
            };
            l.ResourceBarrier(&[transition(
                &tex.texture,
                D3D12_RESOURCE_STATE_COPY_DEST,
                state,
            )]);
        }
        // The captured root declares both heaps directly indexed, even
        // though every sampled path in this shader uses a static sampler.
        let samplers: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                NumDescriptors: 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        l.SetDescriptorHeaps(&[Some(heap.clone()), Some(samplers.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIAS as u64);
        let words = [0, 0, 0, 0, 0, B as u32 * 32, 0, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.Dispatch(W as u32 / 8, 2, 1);
        l.ResourceBarrier(&[transition(
            &out.texture,
            write,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        l.CopyTextureRegion(&out.buffer(&back, 0), 0, 0, 0, &out.location(), None);
        list.close();
        if let Some(message) = h.log_messages() {
            anyhow::bail!("{case:?} D3D12 recording error {message}");
        }
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<Pixel>(), W * H).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}

fn pinned(path: PathBuf, digest: &str) -> Result<Vec<u8>> {
    vint_core::ensure_outside_repo(&path)?;
    let bytes = std::fs::read(&path).with_context(|| path.display().to_string())?;
    ensure!(
        blake3::hash(&bytes).to_hex().as_str() == digest,
        "deferred replay pin for {}",
        path.display()
    );
    Ok(bytes)
}

#[test]
#[ignore = "requires private deferred compute exports and D3D12"]
fn deferred_reference() -> Result<()> {
    let path = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .with_context(|| key.to_owned())
    };
    let base =
        path("VINT_NATIVE_DEFERRED_DIR")?.join("577248728544d74b-c1cc8c1fbafd8fb9558b5cfab366e4df");
    let signature = pinned(base.with_extension("rootsig"), deferred::ROOT)?;
    let original = pinned(
        base.with_extension("dxil"),
        "0122fd82608e5b83cb834b995af7b92b53217fe563e7fd562c7680f63ff49243",
    )?;
    let trial = pinned(path("VINT_NATIVE_DEFERRED_DXIL")?, deferred::COMPANION)?;
    let h = host().context("D3D12 adapter")?;
    eprintln!("{}", h.workload_adapter());
    // SAFETY: Verified signature remains live during creation.
    let root = unsafe { h.device.CreateRootSignature(0, &signature)? };
    let create = |code: &[u8]| {
        super::companion(&h.device, &root, code, "deferred replay").context("deferred PSO")
    };
    let control = create(&original)?;
    let native = create(&trial)?;
    let mut count = 0;
    for mask in [Mask::First, Mask::Second, Mask::Mixed] {
        let mut baseline = None;
        let cases = (0..12)
            .map(|seed| Case {
                mask,
                seed,
                alter: 0,
            })
            .chain([COLOR, TRANSMISSION, RANGE].map(|alter| Case {
                mask,
                seed: 0,
                alter,
            }));
        for case in cases {
            let expected = dispatch(h, &root, &control, case)?;
            let actual = dispatch(h, &root, &native, case)?;
            for (i, (&a, &b)) in expected.iter().zip(&actual).enumerate() {
                ensure!(
                    a == b,
                    "{case:?} ({},{}) control {a:x?}, trial {b:x?}",
                    i % W,
                    i / W
                );
                if i >= 16 * W {
                    ensure!(
                        a == case.pixel(OUT, i % W, i / W, 0),
                        "{case:?} guard row {i}"
                    );
                }
            }
            if case.seed == 0 {
                if let Some(ref base) = baseline {
                    ensure!(base != &expected, "{case:?} altered input had no effect");
                } else {
                    ensure!(
                        expected[..16 * W]
                            .iter()
                            .enumerate()
                            .all(|(i, p)| *p != case.pixel(OUT, i % W, i / W, 0)),
                        "{case:?} inactive pixel"
                    );
                    baseline = Some(expected);
                }
            }
            count += 1;
        }
    }
    eprintln!("deferred {count} exact runs including independent B2/B3/B4 perturbations");
    Ok(())
}
