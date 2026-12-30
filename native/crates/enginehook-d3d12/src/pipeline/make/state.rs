use super::super::*;

/// The desktop blend state from a console stream's `0x148`-byte payload.
///
/// The payload is exactly `D3D12_BLEND_DESC` (`0x08 + 8 * 0x28`): a payload of
/// another length is `blend-payload-shape`, never a truncated or padded read.
pub fn blend_from_bytes(bytes: &[u8]) -> Result<D3D12_BLEND_DESC> {
    if bytes.len() != std::mem::size_of::<D3D12_BLEND_DESC>() {
        return Err(Error::Unsupported {
            step: Step::Pipeline,
            shape: "blend-payload-shape",
        });
    }
    let mut desc = D3D12_BLEND_DESC::default();
    // SAFETY: the length is exactly the desktop struct's, so the copy is one
    // whole `D3D12_BLEND_DESC` into a POD destination.
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            (&mut desc as *mut D3D12_BLEND_DESC).cast(),
            std::mem::size_of::<D3D12_BLEND_DESC>(),
        );
    }
    Ok(desc)
}

/// The desktop rasterizer state from the stream's `0x2C`-byte payload.
///
/// The payload is exactly `D3D12_RASTERIZER_DESC`; another length is
/// `rasterizer-payload-shape`.
pub fn rasterizer_from_bytes(bytes: &[u8]) -> Result<D3D12_RASTERIZER_DESC> {
    const RASTERIZER_BYTES: usize = 0x2C;
    const _: () = assert!(std::mem::size_of::<D3D12_RASTERIZER_DESC>() == RASTERIZER_BYTES);
    if bytes.len() != RASTERIZER_BYTES {
        return Err(Error::Unsupported {
            step: Step::Pipeline,
            shape: "rasterizer-payload-shape",
        });
    }
    let mut desc = D3D12_RASTERIZER_DESC::default();
    // SAFETY: the length is exactly the desktop struct's.
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            (&mut desc as *mut D3D12_RASTERIZER_DESC).cast(),
            RASTERIZER_BYTES,
        );
    }
    Ok(desc)
}

/// The depth-stencil state from the stream's `0x38`-byte
/// `D3D12_DEPTH_STENCIL_DESC1` payload.
///
/// The payload is exactly `D3D12_DEPTH_STENCIL_DESC1`; another length is
/// `depth-stencil-payload-shape`. Answers the state and whether the stream
/// enables the depth-bounds test (the plan's `depth_bounds`).
pub fn depth_stencil_from_bytes(bytes: &[u8]) -> Result<(D3D12_DEPTH_STENCIL_DESC, bool)> {
    const DEPTH_STENCIL_BYTES: usize = 0x38;
    const _: () = assert!(std::mem::size_of::<D3D12_DEPTH_STENCIL_DESC1>() == DEPTH_STENCIL_BYTES);
    if bytes.len() != DEPTH_STENCIL_BYTES {
        return Err(Error::Unsupported {
            step: Step::Pipeline,
            shape: "depth-stencil-payload-shape",
        });
    }
    let mut desc = D3D12_DEPTH_STENCIL_DESC1::default();
    // SAFETY: the length is exactly `D3D12_DEPTH_STENCIL_DESC1`.
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            (&mut desc as *mut D3D12_DEPTH_STENCIL_DESC1).cast(),
            DEPTH_STENCIL_BYTES,
        );
    }
    let bounds = desc.DepthBoundsTestEnable.as_bool();
    Ok((D3D12_DEPTH_STENCIL_DESC {
        DepthEnable: desc.DepthEnable,
        DepthWriteMask: desc.DepthWriteMask,
        DepthFunc: desc.DepthFunc,
        StencilEnable: desc.StencilEnable,
        StencilReadMask: desc.StencilReadMask,
        StencilWriteMask: desc.StencilWriteMask,
        FrontFace: desc.FrontFace,
        BackFace: desc.BackFace,
    }, bounds))
}

/// Whether a render-target format is an integer (UINT/SINT) colour format.
fn integer_target(format: DXGI_FORMAT) -> bool {
    use windows::Win32::Graphics::Dxgi::Common::*;
    matches!(
        format,
        DXGI_FORMAT_R32G32B32A32_UINT | DXGI_FORMAT_R32G32B32A32_SINT
            | DXGI_FORMAT_R32G32B32_UINT | DXGI_FORMAT_R32G32B32_SINT
            | DXGI_FORMAT_R16G16B16A16_UINT | DXGI_FORMAT_R16G16B16A16_SINT
            | DXGI_FORMAT_R32G32_UINT | DXGI_FORMAT_R32G32_SINT
            | DXGI_FORMAT_R10G10B10A2_UINT
            | DXGI_FORMAT_R8G8B8A8_UINT | DXGI_FORMAT_R8G8B8A8_SINT
            | DXGI_FORMAT_R16G16_UINT | DXGI_FORMAT_R16G16_SINT
            | DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_SINT
            | DXGI_FORMAT_R8G8_UINT | DXGI_FORMAT_R8G8_SINT
            | DXGI_FORMAT_R16_UINT | DXGI_FORMAT_R16_SINT
            | DXGI_FORMAT_R8_UINT | DXGI_FORMAT_R8_SINT
    )
}

/// The PC form of blending on integer render targets: the console ignores
/// blending on a UINT/SINT target and the title leaves it on (a mesh
/// pipeline blending into an R8_UINT target); D3D12 refuses such a pipeline
/// with E_INVALIDARG. Blending is turned off on those targets only, decoded
/// once with the pipeline. A shared description (`IndependentBlendEnable`
/// off) is first spread to every target so the others keep theirs.
pub fn integer_targets_unblended(blend: &mut D3D12_BLEND_DESC, formats: &[DXGI_FORMAT]) {
    let blended = |i: usize| {
        let rt = if blend.IndependentBlendEnable.as_bool() { &blend.RenderTarget[i] } else { &blend.RenderTarget[0] };
        rt.BlendEnable.as_bool()
    };
    let hit = formats.iter().take(8).enumerate().any(|(i, f)| integer_target(*f) && blended(i));
    if !hit {
        return;
    }
    if !blend.IndependentBlendEnable.as_bool() {
        let first = blend.RenderTarget[0];
        blend.RenderTarget = [first; 8];
        blend.IndependentBlendEnable = true.into();
    }
    for (i, f) in formats.iter().take(8).enumerate() {
        if integer_target(*f) {
            blend.RenderTarget[i].BlendEnable = false.into();
        }
    }
}
