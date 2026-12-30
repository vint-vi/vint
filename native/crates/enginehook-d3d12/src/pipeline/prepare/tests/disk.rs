//! The disk tier: the driver keys on a real device.

use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_NONE;

use super::super::make::driver_key;
use super::super::*;

/// A host device; a machine with none fails the test, never skips it.
fn device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

const CS_SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=1, b0), UAV(u0)"
cbuffer C : register(b0) { uint v; };
RWByteAddressBuffer o : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main(uint3 i : SV_DispatchThreadID) { o.Store(i.x * 4, v); }
"#;

/// A compiled compute shader that carries its root signature, and that root
/// signature created on `device`.
fn compute_parts(device: &ID3D12Device) -> (Vec<u8>, RootSignature) {
    let blob = crate::test_process::compiler::compile_hlsl(
        CS_SOURCE,
        "pipeline-key-test",
        "main",
        "cs_5_1",
        "test-compiler",
        "test-compile",
    )
    .expect("the test compute shader compiles");
    let plan = RootSignaturePlan::from_serialized(&blob).expect("the blob carries RTS0");
    let root = RootSignature::create(device, &plan).expect("the root signature");
    (blob, root)
}

fn compute_desc<'a>(root: &'a RootSignature, cs: &'a [u8]) -> D3D12_COMPUTE_PIPELINE_STATE_DESC {
    D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: the root signature outlives the description (borrowed).
        pRootSignature: unsafe { std::mem::transmute_copy(root.raw()) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs.as_ptr().cast(), BytecodeLength: cs.len() },
        NodeMask: 0,
        CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
        Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
    }
}

#[test]
fn the_key_ignores_struct_padding_and_reads_every_state_field() {
    let device = device();
    let (cs, root) = compute_parts(&device);
    let base = compute_desc(&root, &cs);
    let name = driver_key::compute(&base);
    assert_eq!(driver_key::compute(&compute_desc(&root, &cs)), name, "the name is stable");
    let mut flags = compute_desc(&root, &cs);
    flags.Flags = windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_TOOL_DEBUG;
    assert_ne!(driver_key::compute(&flags), name);
    let mut code = cs.clone();
    let last = code.len() - 1;
    code[last] ^= 1;
    assert_ne!(driver_key::compute(&compute_desc(&root, &code)), name, "the bytecode is part of the name");

    // Graphics state: padding bytes after the u8 masks never enter the name.
    let mut zero: D3D12_GRAPHICS_PIPELINE_STATE_DESC = unsafe { std::mem::zeroed() };
    let mut ones: D3D12_GRAPHICS_PIPELINE_STATE_DESC = unsafe { std::mem::zeroed() };
    // SAFETY: the descriptions are plain data here (null pointers). The blend
    // and depth structs are filled with 0xFF and then every field is written
    // with zero, so 0xFF is left only in their padding.
    unsafe {
        std::ptr::write_bytes(std::ptr::from_mut(&mut ones.BlendState).cast::<u8>(), 0xFF, size_of::<D3D12_BLEND_DESC>());
        std::ptr::write_bytes(
            std::ptr::from_mut(&mut ones.DepthStencilState).cast::<u8>(),
            0xFF,
            size_of::<D3D12_DEPTH_STENCIL_DESC>(),
        );
    }
    let z = zero.BlendState.RenderTarget[0];
    ones.BlendState.AlphaToCoverageEnable = zero.BlendState.AlphaToCoverageEnable;
    ones.BlendState.IndependentBlendEnable = zero.BlendState.IndependentBlendEnable;
    for rt in &mut ones.BlendState.RenderTarget {
        rt.BlendEnable = z.BlendEnable;
        rt.LogicOpEnable = z.LogicOpEnable;
        rt.SrcBlend = z.SrcBlend;
        rt.DestBlend = z.DestBlend;
        rt.BlendOp = z.BlendOp;
        rt.SrcBlendAlpha = z.SrcBlendAlpha;
        rt.DestBlendAlpha = z.DestBlendAlpha;
        rt.BlendOpAlpha = z.BlendOpAlpha;
        rt.LogicOp = z.LogicOp;
        rt.RenderTargetWriteMask = z.RenderTargetWriteMask;
    }
    let d = zero.DepthStencilState;
    ones.DepthStencilState.DepthEnable = d.DepthEnable;
    ones.DepthStencilState.DepthWriteMask = d.DepthWriteMask;
    ones.DepthStencilState.DepthFunc = d.DepthFunc;
    ones.DepthStencilState.StencilEnable = d.StencilEnable;
    ones.DepthStencilState.StencilReadMask = d.StencilReadMask;
    ones.DepthStencilState.StencilWriteMask = d.StencilWriteMask;
    ones.DepthStencilState.FrontFace = d.FrontFace;
    ones.DepthStencilState.BackFace = d.BackFace;
    assert_eq!(driver_key::graphics(&zero), driver_key::graphics(&ones), "padding is not state");
    zero.BlendState.RenderTarget[3].RenderTargetWriteMask = 0x0F;
    assert_ne!(driver_key::graphics(&zero), driver_key::graphics(&ones), "a write mask is state");
}

#[test]
fn the_root_signature_key_rides_on_the_object() {
    let device = device();
    let (cs, root) = compute_parts(&device);
    let borrowed = RootSignature::borrowed(root.raw());
    // A borrowed reference is the same object: the same key, the same name.
    assert_eq!(driver_key::compute(&compute_desc(&root, &cs)), driver_key::compute(&compute_desc(&borrowed, &cs)));
}
