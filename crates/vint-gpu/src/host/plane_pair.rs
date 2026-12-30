//! On whole D24S8 exits draw the classification and mask together. The
//! title still writes both twins, and still reads the actual DSV afterwards.
use super::*;
use crate::resource::{HostTexture, Twin};
use std::sync::{Arc, LazyLock};

const FORMAT: DXGI_FORMAT = DXGI_FORMAT_D24_UNORM_S8_UINT;

pub(super) fn enabled() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var("VINT_NATIVE_PLANE_PAIR").as_deref() == Ok("1"));
    cfg!(test) && *ON
}

// The depth function is exactly the original PLANE_STEPS, including the
// reciprocal rounding used by the material-class equality test.
pub(super) const STENCIL: &str = r#"
Texture2DArray<uint> stencilTwin : register(t1);
void paired(float4 p : SV_Position, out float depth : SV_Depth, out uint mask : SV_StencilRef) {
    depth = plane(p);
    mask = stencilTwin.Load(int4(int2(p.xy), 0, 0));
}
"#;

pub(super) fn replace() -> D3D12_DEPTH_STENCIL_DESC {
    let face = D3D12_DEPTH_STENCILOP_DESC {
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        StencilPassOp: D3D12_STENCIL_OP_REPLACE,
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
    };
    D3D12_DEPTH_STENCIL_DESC {
        StencilEnable: true.into(),
        StencilReadMask: 0xff,
        StencilWriteMask: 0xff,
        FrontFace: face,
        BackFace: face,
        ..Default::default()
    }
}

fn compatible(
    sub: [u32; 6],
    target: D3D12_RESOURCE_DESC,
    steps: D3D12_RESOURCE_DESC,
    mask: D3D12_RESOURCE_DESC,
) -> bool {
    let whole = |d: D3D12_RESOURCE_DESC| {
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && d.Width == target.Width
            && d.Height == target.Height
            && d.DepthOrArraySize == 1
            && d.MipLevels == 1
            && d.SampleDesc.Count == 1
            && d.SampleDesc.Quality == 0
    };
    let readable = |d: D3D12_RESOURCE_DESC| {
        whole(d)
            && d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
            && !d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
    };
    sub == crate::barriers::WHOLE
        && whole(target)
        && target
            .Flags
            .contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)
        && matches!(target.Format, DXGI_FORMAT_R24G8_TYPELESS | FORMAT)
        && readable(steps)
        && steps.Format == DXGI_FORMAT_R16_TYPELESS
        && readable(mask)
        && mask.Format == DXGI_FORMAT_R8_TYPELESS
}

fn pipeline(host: &Host) -> Option<&'static PlanePipeline> {
    static PASS: OnceLock<Option<PlanePipeline>> = OnceLock::new();
    PASS.get_or_init(|| {
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
        // SAFETY: a single in-place device capability query.
        let supported = unsafe {
            host.device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS,
                    (&raw mut options).cast(),
                    size_of_val(&options) as u32,
                )
                .is_ok()
                && options.PSSpecifiedStencilRefSupported.as_bool()
        };
        if !supported {
            tracing::warn!("native plane pair unavailable, no PS stencil reference");
            return None;
        }
        PlanePass::make(true, FORMAT, true)
            .inspect_err(|e| tracing::warn!(%e, "native plane pair unavailable"))
            .ok()
    })
    .as_ref()
}

fn views(
    host: &Host,
    plane: &ID3D12Resource,
    mask: &ID3D12Resource,
) -> windows::core::Result<ID3D12DescriptorHeap> {
    let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
    // SAFETY: two private slots initialized only here. The twin owns the
    // resources and the heap, and the list holds that twin to completion.
    unsafe {
        let heap: ID3D12DescriptorHeap =
            host.device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?;
        let mut cpu = heap.GetCPUDescriptorHandleForHeapStart();
        for (resource, format) in [(plane, DXGI_FORMAT_R16_UINT), (mask, DXGI_FORMAT_R8_UINT)] {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                        MipLevels: 1,
                        ArraySize: 1,
                        ..Default::default()
                    },
                },
            };
            host.device
                .CreateShaderResourceView(resource, Some(&view), cpu);
            crate::shows::wrote(cpu, Some(resource), "as a paired plane view");
            cpu.ptr += host.device.GetDescriptorHandleIncrementSize(kind) as usize;
        }
        Ok(heap)
    }
}

fn note(eligible: bool, drawn: bool) {
    static EXITS: AtomicU32 = AtomicU32::new(0);
    static ELIGIBLE: AtomicU32 = AtomicU32::new(0);
    static DRAWN: AtomicU32 = AtomicU32::new(0);
    let exits = EXITS.fetch_add(1, Ordering::Relaxed) + 1;
    let eligible = ELIGIBLE.fetch_add(eligible.into(), Ordering::Relaxed) + u32::from(eligible);
    let paired = DRAWN.fetch_add(drawn.into(), Ordering::Relaxed) + u32::from(drawn);
    if exits == 1 || exits.is_multiple_of(120) || (drawn && paired == 1) {
        tracing::info!(
            exits,
            eligible,
            paired,
            "native plane pair, stencil exits recorded"
        );
    }
}

pub(super) fn record(
    list: &HostList,
    depth: &Arc<HostTexture>,
    twin: &Arc<Twin>,
    sub: [u32; 6],
) -> bool {
    let (Some(plane), Some(host)) = (&twin.plane, host()) else {
        note(false, false);
        return false;
    };
    // SAFETY: the original and both its private companions are live.
    let (target, steps, mask) = unsafe {
        (
            depth.texture.GetDesc(),
            plane.texture.GetDesc(),
            twin.colour.texture.GetDesc(),
        )
    };
    if !compatible(sub, target, steps, mask) {
        note(false, false);
        return false;
    }
    let Some((root, pso)) = pipeline(host) else {
        note(true, false);
        return false;
    };
    let Some(heap) = twin.pair_views.get_or_init(|| {
        views(host, &plane.texture, &twin.colour.texture)
            .inspect_err(|e| tracing::warn!(%e, "native plane pair views unavailable"))
            .ok()
    }) else {
        note(true, false);
        return false;
    };

    // No fallback after touching the list. Preserve the original query
    // exclusion and both enhanced transitions on the actual depth texture.
    list.note_twin(depth, twin, false);
    crate::query::outside(list, || {
        let [write, back] = crate::barriers::depth_written(depth);
        let l = &list.list;
        crate::barriers::record_textures(l, &[write]);
        for image in [plane, &twin.colour] {
            list.own_use(image, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 as u32);
        }
        let dsv = host.dsv(
            &depth.texture,
            Some(&D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: FORMAT,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                ..Default::default()
            }),
        );
        // SAFETY: an open list, immutable heap and live pipeline. No
        // intervening call allocates another DSV on this thread.
        unsafe {
            l.SetDescriptorHeaps(&[Some(heap.clone())]);
            l.SetGraphicsRootSignature(root);
            l.SetPipelineState(pso);
            l.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            l.SetGraphicsRootDescriptorTable(0, heap.GetGPUDescriptorHandleForHeapStart());
            l.OMSetRenderTargets(0, None, false, Some(&dsv));
            l.RSSetViewports(&[D3D12_VIEWPORT {
                Width: target.Width as f32,
                Height: target.Height as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]);
            l.RSSetScissorRects(&[RECT {
                right: target.Width as i32,
                bottom: target.Height as i32,
                ..Default::default()
            }]);
            l.DrawInstanced(3, 1, 0, 0);
        }
        for image in [plane, &twin.colour] {
            list.own_use(image, D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32);
        }
        crate::barriers::record_textures(l, &[back]);
    });
    crate::resource::PLANES[0].fetch_add(1, Ordering::Relaxed);
    note(true, true);
    true
}

#[test]
fn native_plane_pair_requires_whole_matching_d24s8_and_step_twins() {
    use crate::barriers::WHOLE;
    let target = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Format: DXGI_FORMAT_R24G8_TYPELESS,
        Width: 3840,
        Height: 2160,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        ..Default::default()
    };
    let steps = D3D12_RESOURCE_DESC {
        Format: DXGI_FORMAT_R16_TYPELESS,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..target
    };
    let mask = D3D12_RESOURCE_DESC {
        Format: DXGI_FORMAT_R8_TYPELESS,
        ..steps
    };
    assert!(compatible(WHOLE, target, steps, mask));
    assert!(compatible(
        WHOLE,
        D3D12_RESOURCE_DESC {
            Format: FORMAT,
            ..target
        },
        steps,
        mask
    ));
    assert!(!compatible([0; 6], target, steps, mask));
    assert!(!compatible([0, 1, 0, 1, 0, 1], target, steps, mask));
    assert!(!compatible(WHOLE, target, mask, steps));
    assert!(!compatible(
        WHOLE,
        D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R32G8X24_TYPELESS,
            ..target
        },
        steps,
        mask
    ));
    let mut ms = target;
    ms.SampleDesc.Count = 4;
    for wrong in [
        ms,
        D3D12_RESOURCE_DESC {
            DepthOrArraySize: 2,
            ..target
        },
        D3D12_RESOURCE_DESC {
            MipLevels: 2,
            ..target
        },
        D3D12_RESOURCE_DESC {
            Width: 1920,
            ..target
        },
        D3D12_RESOURCE_DESC {
            Height: 1080,
            ..target
        },
    ] {
        assert!(!compatible(WHOLE, wrong, steps, mask));
        assert!(!compatible(
            WHOLE,
            target,
            D3D12_RESOURCE_DESC {
                Format: steps.Format,
                Flags: steps.Flags,
                ..wrong
            },
            mask
        ));
        assert!(!compatible(
            WHOLE,
            target,
            steps,
            D3D12_RESOURCE_DESC {
                Format: mask.Format,
                Flags: mask.Flags,
                ..wrong
            }
        ));
    }
    assert!(!compatible(
        WHOLE,
        target,
        D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ..steps
        },
        mask
    ));
    assert!(!compatible(
        WHOLE,
        target,
        steps,
        D3D12_RESOURCE_DESC {
            Flags: mask.Flags | D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE,
            ..mask
        }
    ));
}
