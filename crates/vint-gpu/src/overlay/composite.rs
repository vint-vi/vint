//! Optional composition after presentation scaling. Never sample the swap
//! chain as an SRV or require UAV access on a display surface.
use super::Texel;
use crate::host::{
    Host, compile, root_param_constants, root_param_descriptor, root_signature_from_params,
    transition,
};
use std::sync::{Arc, LazyLock, OnceLock};
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::{Interface, s},
};

pub(super) fn source_enabled() -> bool {
    static ENABLED: LazyLock<bool> =
        LazyLock::new(|| std::env::var("VINT_NATIVE_PANEL_SOURCE").as_deref() == Ok("1"));
    cfg!(test) && *ENABLED
}

// Only the 4K SDR whole-copy path. Raw copies within this RGBA8 family
// preserve even the alpha byte and do not apply a transfer function.
fn compatible(source: D3D12_RESOURCE_DESC, target: D3D12_RESOURCE_DESC) -> bool {
    let full = |d: D3D12_RESOURCE_DESC| {
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && d.Width == 3840
            && d.Height == 2160
            && d.DepthOrArraySize == 1
            && d.MipLevels == 1
            && d.SampleDesc.Count == 1
            && d.SampleDesc.Quality == 0
    };
    full(source)
        && full(target)
        && target.Format == DXGI_FORMAT_R8G8B8A8_UNORM
        && matches!(
            source.Format,
            DXGI_FORMAT_R8G8B8A8_UNORM
                | DXGI_FORMAT_R8G8B8A8_TYPELESS
                | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
        )
}

#[test]
fn native_panel_source_requires_a_matching_single_sdr_subresource() {
    let mut back = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 3840,
        Height: 2160,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ..Default::default()
    };
    back.SampleDesc.Count = 1;
    for format in [
        DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        DXGI_FORMAT_R8G8B8A8_TYPELESS,
    ] {
        assert!(compatible(
            D3D12_RESOURCE_DESC {
                Format: format,
                ..back
            },
            back
        ));
    }
    let mut ms = back;
    ms.SampleDesc.Count = 4;
    for incompatible in [
        ms,
        D3D12_RESOURCE_DESC {
            Width: 2560,
            ..back
        },
        D3D12_RESOURCE_DESC {
            Height: 1440,
            ..back
        },
        D3D12_RESOURCE_DESC {
            DepthOrArraySize: 2,
            ..back
        },
        D3D12_RESOURCE_DESC {
            MipLevels: 2,
            ..back
        },
        D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ..back
        },
        D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R10G10B10A2_UNORM,
            ..back
        },
        D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            ..back
        },
    ] {
        assert!(!compatible(incompatible, back));
        assert!(!compatible(back, incompatible));
    }
}

pub(super) fn source_matches(
    texture: &ID3D12Resource,
    back: &ID3D12Resource,
    format: DXGI_FORMAT,
    size: [u32; 2],
) -> bool {
    size == [3840, 2160]
        && format == DXGI_FORMAT_R8G8B8A8_UNORM
        && texture.as_raw() != back.as_raw()
        // SAFETY: the title and swap-chain textures are both live.
        && unsafe { compatible(texture.GetDesc(), back.GetDesc()) }
}

pub(super) fn note_source(eligible: bool, used: bool) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static TOTAL: AtomicU64 = AtomicU64::new(0);
    static ELIGIBLE: AtomicU64 = AtomicU64::new(0);
    static USED: AtomicU64 = AtomicU64::new(0);
    let total = TOTAL.fetch_add(1, Relaxed) + 1;
    let eligible = ELIGIBLE.fetch_add(u64::from(eligible), Relaxed) + u64::from(eligible);
    let native = USED.fetch_add(u64::from(used), Relaxed) + u64::from(used);
    if total <= 3 || total.is_multiple_of(256) || (used && native == 1) {
        tracing::info!(
            total,
            eligible,
            native,
            fallback = total - native,
            "native panel source"
        );
    }
}

fn opacity(value: Option<&str>) -> u8 {
    let percent = value
        .and_then(|s| s.trim().trim_end_matches('%').parse::<u32>().ok())
        .filter(|&n| n <= 100)
        .unwrap_or(80);
    ((percent * 255 + 50) / 100) as u8
}

pub(super) static OPACITY: LazyLock<u8> =
    LazyLock::new(|| opacity(std::env::var("VINT_OVERLAY_OPACITY").ok().as_deref()));
static BLUR: LazyLock<bool> =
    LazyLock::new(|| std::env::var("VINT_OVERLAY_BLUR").as_deref() == Ok("1"));

const SOURCE: &str = concat!(
    include_str!("../hdr/pq.hlsl"),
    include_str!("composite.hlsl")
);

struct Pipeline {
    root: ID3D12RootSignature,
    state: ID3D12PipelineState,
}
static PIPE: OnceLock<Option<Pipeline>> = OnceLock::new();

fn create(host: &Host) -> windows::core::Result<Pipeline> {
    let root = root_signature_from_params(
        &host.device,
        &[
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            root_param_constants(0, 10),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
        ],
    )?;
    let code = compile(SOURCE, s!("main"), s!("cs_5_1"))?;
    // SAFETY: root and bytecode outlive synchronous pipeline creation.
    let state = unsafe {
        host.device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })?
    };
    Ok(Pipeline { root, state })
}

// Each panel maintains its own pool. In-flight lists retain their leases
// until retirement, so overlapping presents never share writable scratch.
pub(crate) type Lease = Arc<ID3D12Resource>;
#[derive(Default)]
pub(super) struct Pool(Vec<(u64, Lease)>);
impl Pool {
    fn acquire(&mut self, host: &Host, bytes: u64) -> Option<Lease> {
        let mut idle = None;
        for (index, (size, b)) in self.0.iter_mut().enumerate() {
            if Arc::get_mut(b).is_some() {
                if *size >= bytes {
                    return Some(b.clone());
                }
                idle = Some(index);
            }
        }
        let resource = Arc::new(host.uav_buffer(crate::hostmem::Pool::Bind, bytes)?);
        if let Some(index) = idle {
            self.0[index] = (bytes, resource.clone());
        } else if self.0.len() < 6 {
            self.0.push((bytes, resource.clone()));
        }
        Some(resource)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        panel: &ID3D12Resource,
        layout: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        texel: Texel,
        x: u32,
        y: u32,
        masked: bool,
        motion: [f32; 3],
        previous: Option<&ID3D12Resource>,
        original: Option<&ID3D12Resource>,
    ) -> Option<Lease> {
        let pipe = PIPE
            .get_or_init(|| {
                create(host)
                    .map_err(|err| tracing::warn!(%err, "Overlay composition unavailable"))
                    .ok()
            })
            .as_ref()?;
        let f = layout.Footprint;
        let offset = (u64::from(f.RowPitch) * u64::from(f.Height)).next_multiple_of(512);
        let tmp = self.acquire(host, 2 * offset)?;
        let mode = match texel {
            Texel::Rgba16f => 2,
            Texel::Rgb10a2 => 1,
            Texel::Rgb10a2Pq => 3,
            _ => 0,
        };
        let args = [
            f.Width,
            f.Height,
            f.RowPitch,
            offset as u32,
            mode,
            u32::from(*BLUR && masked),
            u32::from(masked),
            motion[0].to_bits(),
            motion[1].to_bits(),
            motion[2].to_bits(),
        ];
        let area = D3D12_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + f.Width,
            bottom: y + f.Height,
            back: 1,
        };
        // SAFETY: the caller bounds the panel against the display. Only this
        // list owns tmp, both halves are aligned and the caller retires the
        // upload and scratch together. Restore both incoming states.
        unsafe {
            let texture = |t: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(t),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let region = |offset| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(tmp.as_ref()),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: offset,
                        ..layout
                    },
                },
            };
            let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
            let dst = D3D12_RESOURCE_STATE_COPY_DEST;
            let common = D3D12_RESOURCE_STATE_COMMON;
            let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let display = texture(back);
            if let Some(scene) = original {
                // The same source as CopyResource, still in its read bracket.
                // Keep the destination in COPY_DEST throughout, exactly as
                // for an opaque panel. Both writes use ordered legacy copies.
                list.ResourceBarrier(&[transition(&tmp, common, dst)]);
                list.CopyTextureRegion(&region(0), 0, 0, 0, &texture(scene), Some(&area));
                list.ResourceBarrier(&[transition(&tmp, dst, uav)]);
            } else {
                list.ResourceBarrier(&[transition(back, dst, src), transition(&tmp, common, dst)]);
                list.CopyTextureRegion(&region(0), 0, 0, 0, &display, Some(&area));
                list.ResourceBarrier(&[transition(back, src, dst), transition(&tmp, dst, uav)]);
            }
            list.SetComputeRootSignature(&pipe.root);
            list.SetPipelineState(&pipe.state);
            list.SetComputeRootShaderResourceView(0, panel.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(1, tmp.GetGPUVirtualAddress());
            list.SetComputeRootShaderResourceView(
                3,
                previous.unwrap_or(panel).GetGPUVirtualAddress(),
            );
            list.SetComputeRoot32BitConstants(2, args.len() as u32, args.as_ptr().cast(), 0);
            list.Dispatch(f.Width.div_ceil(8), f.Height.div_ceil(8), 1);
            list.ResourceBarrier(&[transition(&tmp, uav, src)]);
            list.CopyTextureRegion(&display, x, y, 0, &region(offset), None);
            list.ResourceBarrier(&[transition(&tmp, src, common)]);
        }
        Some(tmp)
    }
}

#[test]
fn panel_settings_and_shader() {
    for value in [None, Some("101"), Some("-1"), Some("bad")] {
        assert_eq!(opacity(value), 204);
    }
    assert_eq!(opacity(Some("100%")), 255);
    assert_eq!(opacity(Some("50%")), 128);
    assert_eq!(opacity(Some("0")), 0);
    compile(SOURCE, s!("main"), s!("cs_5_1")).unwrap();
}
