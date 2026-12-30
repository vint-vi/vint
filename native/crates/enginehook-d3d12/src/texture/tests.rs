//! Device-free texture checks: the plan admission and the refusal names.

use enginehook_contract::plan::{
    Decode, Dimension, Purpose, TextureFlags, TexturePlan, TextureShape,
};
use enginehook_contract::texture::Swizzle;

use super::*;

fn plan() -> TexturePlan {
    TexturePlan {
        shape: TextureShape {
            dimension: Dimension::Texture2D,
            width: 64,
            height: 32,
            depth_or_array: 1,
            mips: 3,
            samples: 1,
        },
        format: 28,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::None,
        cast: 0,
        layout: enginehook_contract::plan::InitialLayout::ShaderResource,
        clear: None,
    }
}

#[test]
fn the_desc_carries_exactly_the_plan() {
    let d = texture_desc(&plan()).unwrap();
    assert_eq!((d.Width, d.Height), (64, 32));
    assert_eq!((d.MipLevels, d.DepthOrArraySize), (3, 1));
    assert_eq!(d.Format.0, 28);
}

#[test]
fn display_never_changes_the_resource_flags() {
    let mut p = plan();
    p.flags.display = true;
    assert_eq!(texture_desc(&p).unwrap().Flags, texture_desc(&plan()).unwrap().Flags);
}

#[test]
fn unported_shapes_are_refused_by_name() {
    let mut p = plan();
    p.purpose = Purpose::CpuOnly;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Purpose));
    let mut p = plan();
    p.format = 0;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Format));
    let mut p = plan();
    p.shape.mips = 0;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Shape));
    let mut p = plan();
    p.shape.samples = 3;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Shape));
    assert_eq!(TextureRefusal::DepthStencilSplit.name(), "texture-depth-stencil-split-unported");
}

#[test]
fn the_console_layout_comes_from_the_plan_decode() {
    let mut p = plan();
    assert_eq!(console_layout(&p).unwrap_err(), TextureRefusal::LayoutInvalid, "no detile decode");
    p.decode = Decode::Detile { swizzle: Swizzle::LINEAR };
    let layout = console_layout(&p).unwrap();
    assert_eq!(layout.mips.len(), 3);
    p.format = 0;
    assert_eq!(console_layout(&p).unwrap_err(), TextureRefusal::LayoutInvalid);
}

#[test]
fn an_upload_into_a_gpu_written_texture_is_refused_by_name() {
    use crate::resource::tests::ring_test_device;
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let bytes = vec![0u8; (64 * 32 + 32 * 16 + 16 * 8) * 4];
    // A depth target never takes an upload.
    let mut p = TexturePlan { flags: TextureFlags { depth_stencil: true, ..TextureFlags::default() }, ..plan() };
    p.format = 40; // D32_FLOAT
    let host = create_texture(&allocator, &p).unwrap();
    assert_eq!(upload_texture(&up, &host, &p, &bytes, 0, 3).unwrap_err().name(), "texture-upload-gpu-written");
    // A render target takes its initial content once, from UNDEFINED.
    let p = TexturePlan { flags: TextureFlags { render_target: true, ..TextureFlags::default() }, ..plan() };
    let host = create_texture(&allocator, &p).unwrap();
    let done = upload_texture(&up, &host, &p, &bytes, 0, 3).expect("initial content of a render target");
    crate::resource::tests::wait_fence(&up, done);
    // A UAV texture takes its initial content once, from UNDEFINED; a later
    // upload is refused by `upload_start` (a STRICT STOP under the batch).
    let p = TexturePlan { flags: TextureFlags { unordered_access: true, ..TextureFlags::default() }, ..plan() };
    let host = create_texture(&allocator, &p).unwrap();
    assert_eq!(host.upload_start(), Ok(None));
    let done = upload_texture(&up, &host, &p, &bytes, 0, 3).expect("initial content of a UAV texture");
    crate::resource::tests::wait_fence(&up, done);
    assert_eq!(host.upload_start(), Err(TextureRefusal::GpuWritten));
}

#[test]
fn a_texture_upload_goes_through_the_ring_and_the_space_is_reused() {
    use crate::resource::tests::{ring_test_device, wait_fence};
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let p = plan();
    let allocator = allocator_on(&device);
    let host = create_texture(&allocator, &p).unwrap();
    // 64x32, 32x16, 16x8 RGBA8: tightly packed source rows.
    let bytes = vec![0x7Fu8; (64 * 32 + 32 * 16 + 16 * 8) * 4];
    let first = upload_texture(&up, &host, &p, &bytes, 0, 3).unwrap();
    wait_fence(&up, first);
    let second = upload_texture(&up, &host, &p, &bytes, 0, 3).unwrap();
    assert!(second > first, "the first batch was submitted, the second opens a new one");
    wait_fence(&up, second);
    assert_eq!(up.ring_segments(), 1, "two uploads, one ring, no growth");
}

fn allocator_on(device: &ID3D12Device) -> Arc<Allocator> {
    use crate::device::DeviceInfo;
    use crate::resource::alloc::AllocatorConfig;
    let info = DeviceInfo::from_device(device).unwrap();
    Arc::new(Allocator::new(device.clone(), &info, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
}

#[test]
fn targets_are_placed_in_their_allocator_categories_and_return_their_range() {
    use crate::resource::alloc::HeapCategory;
    use crate::resource::tests::ring_test_device;
    let device = ring_test_device();
    let allocator = allocator_on(&device);
    let mut rt = plan();
    rt.shape.mips = 1;
    rt.flags.render_target = true;
    let host = create_texture(&allocator, &rt).unwrap();
    assert_eq!(host.layout(), windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_LAYOUT_SHADER_RESOURCE);
    assert!(!host.has_content());
    assert!(host.placed.as_ref().unwrap().allocation.offset() % (64 << 10) == 0);
    let mut msaa = rt;
    msaa.shape.samples = 4;
    let m = create_texture(&allocator, &msaa).unwrap();
    let a = &m.placed.as_ref().unwrap().allocation;
    assert_eq!(a.category(), HeapCategory::Msaa);
    assert_eq!(a.offset() % (4 << 20), 0);
    let mut ds = plan();
    ds.shape.mips = 1;
    ds.format = 40;
    ds.flags.depth_stencil = true;
    ds.flags.deny_shader_resource = true;
    ds.layout = enginehook_contract::plan::InitialLayout::DepthStencilWrite;
    drop(create_texture(&allocator, &ds).unwrap());
    drop((host, m));
    // The ranges came back: the same target fits again in the same pool.
    let again = create_texture(&allocator, &rt).unwrap();
    assert_ne!(again.placed.as_ref().unwrap().allocation.category(), HeapCategory::Msaa);
}

#[test]
fn a_display_plan_is_refused_by_name_not_dropped() {
    use crate::resource::tests::ring_test_device;
    let device = ring_test_device();
    let mut p = plan();
    p.flags.display = true;
    p.flags.render_target = true;
    let err = create_texture(&allocator_on(&device), &p).err().unwrap();
    assert_eq!(err.name(), "texture-display-heap-unported");
}

#[test]
fn a_console_linear_upload_goes_through_the_ring_and_the_space_is_reused() {
    use crate::resource::tests::{ring_test_device, wait_fence};
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let mut p = plan();
    p.shape.mips = 1;
    p.decode = Decode::Detile { swizzle: Swizzle::LINEAR };
    let host = create_texture(&allocator, &p).unwrap();
    let size = console_layout(&p).unwrap().size as usize;
    let first = upload_texture(&up, &host, &p, &vec![0x3Cu8; size], 0, 1).unwrap();
    assert!(host.has_content(), "set while recording, in batch order");
    wait_fence(&up, first);
    // The second upload reaps the first batch and reuses its ring space.
    let second = upload_texture(&up, &host, &p, &vec![0x3Cu8; size], 0, 1).unwrap();
    assert_eq!(second, first + 1);
    wait_fence(&up, second);
    assert_eq!(up.ring_segments(), 1);
}

/// A declared view format: the resource is placed castable to it and an SRV
/// of the view format on it is valid (R32_UINT UAV read as R9G9B9E5).
#[test]
fn a_castable_texture_takes_an_srv_of_its_view_format() {
    use crate::resource::tests::ring_test_device;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_SHADER_RESOURCE_VIEW_DESC,
        D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV,
        ID3D12DescriptorHeap,
    };
    let device = ring_test_device();
    let allocator = allocator_on(&device);
    let mut p = plan();
    p.shape.mips = 1;
    p.format = 42;
    p.flags.unordered_access = true;
    p.cast = 67;
    let host = create_texture(&allocator, &p).unwrap();
    // SAFETY: a fresh CPU heap; the SRV desc and resource outlive the call.
    unsafe {
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(67),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        device.CreateShaderResourceView(host.resource(), Some(&srv), heap.GetCPUDescriptorHandleForHeapStart());
        assert!(device.GetDeviceRemovedReason().is_ok(), "the SRV of the view format is valid");
    }
}
