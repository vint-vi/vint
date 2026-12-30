//! Object names (`crate::measure::debug_name`): as the runtime holds them and as the debug layer prints them.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_HEAP_TYPE_READBACK,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_BARRIER_FLAG_NONE, ID3D12Resource,
};
use windows::core::{GUID, Interface};

use crate::resource::buffer::committed_buffer;
use crate::resource::tests::bound_uploader;

use super::tests_cpu::allocator_on;
use super::tests_first_use::{debug_warp, depth, problems};
use super::{create_texture, layout};

/// `WKPDID_D3DDebugObjectNameW` (d3dcommon.h): where the runtime keeps the name.
const NAME: GUID = GUID::from_u128(0x4cca5fd8_921f_42c8_8566_70caf2a9b741);

fn name_of(resource: &ID3D12Resource) -> String {
    let mut text = [0u16; 256];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: a live resource and an out buffer of `bytes` bytes.
    unsafe { resource.GetPrivateData(&NAME, &mut bytes, Some(text.as_mut_ptr().cast())) }.unwrap();
    String::from_utf16_lossy(&text[..bytes as usize / 2]).trim_end_matches('\0').to_string()
}

#[test]
fn a_committed_buffer_is_named_and_a_later_name_replaces_the_first() {
    let device = super::gpu_detile::tests::warp_device();
    let make = || committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, 4096, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let (first, second) = (make(), make());
    assert!(name_of(&first).starts_with("committed buffer heap=3 bytes=4096 #"), "{}", name_of(&first));
    assert_ne!(name_of(&first), name_of(&second), "the creation number tells them apart");
    crate::measure::debug_name::set(&first, format_args!("hang report cells"));
    assert!(name_of(&first).starts_with("hang report cells #"), "{}", name_of(&first));
}

#[test]
#[ignore = "makes its own device factory with the debug layer: run alone"]
fn the_debug_layer_names_the_texture_of_a_wrong_before_layout() {
    let (device, info) = debug_warp();
    let (allocator, up) = (allocator_on(&device), bound_uploader(&device));
    let host = create_texture(&allocator, &depth()).unwrap();
    let name = name_of(host.resource());
    assert!(name.starts_with("placed ") && name.contains(" mips=") && name.contains(" flags="), "{name}");
    problems(&info);
    // Whatever layout the depth target was made in, it is not both of these.
    for before in [D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_COPY_SOURCE] {
        let lease = up.lease_for(host.resource(), crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible);
        let wrong = layout::barrier(host.resource(), before, before, layout::ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE);
        let _ = up.record(lease, |list| {
            layout::record(&list.raw().cast().unwrap(), &[wrong]);
            Ok(None)
        });
    }
    let found = problems(&info);
    assert!(found.iter().any(|m| m.contains(&name)), "{name}: {found:?}");
}
