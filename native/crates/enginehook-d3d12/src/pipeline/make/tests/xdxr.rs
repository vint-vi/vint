//! GPU proof for the title's `XboxBvhBuilder.dll` compute pipelines.
//!
//! Every `DXBC` container in the DLL image is one builder program; its `RTS0`
//! is the root signature the builder passes. Each one goes the product way: the
//! flag bits the PC API does not define cleared, the signature created
//! as slot `0x80` does, the stage translated and the compute PSO created as
//! slot `0x1F0` does (`NodeMask` 0, the builder's value). The test prints one
//! line per program and asserts that every program creates.

use super::super::*;
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateVersionedRootSignatureDeserializer, ID3D12VersionedRootSignatureDeserializer,
    D3D_ROOT_SIGNATURE_VERSION_1_1,
};

/// Every `D3D12_ROOT_SIGNATURE_FLAGS` bit the PC API defines.
const PC_FLAGS: u32 = 0x0000_0FFF;

/// The `DXBC` containers of `image`, with their image offsets.
fn containers(image: &[u8]) -> Vec<(usize, &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = image[at..].windows(4).position(|w| w == b"DXBC") {
        let start = at + found;
        let size = u32_at(image, start + 0x18) as usize;
        if u32_at(image, start + 0x14) == 1 && size >= 32 && start + size <= image.len() {
            out.push((start, &image[start..start + size]));
            at = start + size;
        } else {
            at = start + 4;
        }
    }
    out
}

fn device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

/// The container's own root signature, serialized by PC with the bits it does
/// not define cleared.
fn root_blob(container: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let mut raw = std::ptr::null_mut();
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            container.as_ptr().cast(),
            container.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            &mut raw,
        )
    }
    .map_err(|e| format!("deserialize {e}"))?;
    let deserializer = unsafe { ID3D12VersionedRootSignatureDeserializer::from_raw(raw) };
    let desc = unsafe { deserializer.GetUnconvertedRootSignatureDesc() };
    let desc = unsafe { desc.as_ref() }.ok_or("deserialize null")?;
    if desc.Version != D3D_ROOT_SIGNATURE_VERSION_1_1 {
        return Err(format!("version {:?}", desc.Version));
    }
    let mut copy = *desc;
    let flags = unsafe { copy.Anonymous.Desc_1_1.Flags.0 } as u32;
    copy.Anonymous.Desc_1_1.Flags.0 = (flags & PC_FLAGS) as _;
    serialize_versioned_root_signature(&copy).map_err(|e| e.to_string())
}

/// One builder program the product way; the answer is the step that failed.
fn create(device: &ID3D12Device, container: &[u8]) -> std::result::Result<(), String> {
    let blob = root_blob(container)?;
    let mut plan = RootSignaturePlan::from_serialized(&blob).map_err(|e| e.to_string())?;
    plan.node_mask = 1;
    let (appended, _) = append_mask_param(plan.blob).map_err(|e| e.to_string())?;
    let plan = RootSignaturePlan { blob: &appended, ..plan };
    let root = RootSignature::create(device, &plan).map_err(|e| format!("root {e}"))?;
    let plan = ComputePipelinePlan {
        root_signature: &root,
        stage: ShaderBytecode { stage: ShaderStage::Compute, bytes: container, container: ShaderContainer::Console },
        node_mask: 0,
        flags: windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAGS(0),
        cached_pso: None,
    };
    Pipeline::create_compute(device, &plan).map(|_| ()).map_err(|e| e.to_string())
}

/// The title package's builder, as the site audit locates the title image.
const BUILDER_DLL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../game/title/XboxBvhBuilder.dll");

#[test]
#[ignore = "needs a D3D12 device and the title's XboxBvhBuilder.dll"]
fn every_xdxr_builder_pipeline_creates() {
    let image = std::fs::read(BUILDER_DLL).expect("the builder DLL");
    let device = device();
    let found = containers(&image);
    let mut created = 0;
    for (offset, container) in &found {
        let result = create(&device, container);
        created += usize::from(result.is_ok());
        println!("{offset:#07x} {}", result.err().as_deref().unwrap_or("created"));
    }
    println!("programs {} created {created}", found.len());
    assert_eq!(found.len(), 52, "the builder carries 52 programs");
    assert_eq!(created, found.len(), "every builder program creates");
}
