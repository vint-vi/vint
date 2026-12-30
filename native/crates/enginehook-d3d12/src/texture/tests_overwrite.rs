//! Overwrites of a live texture:
//! a texture resting in `COMMON` (every streamed slot texture) is rewritten
//! and read by the uploader without any layout move, so engine lists still
//! reading it on another queue never see one; a texture resting elsewhere
//! still moves (the open callers), and the new content reads back.

use enginehook_contract::plan::{Dimension, InitialLayout};
use enginehook_contract::texture::Swizzle;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_DEST, D3D12_BARRIER_LAYOUT_COPY_SOURCE,
    D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_UNDEFINED, D3D12_TEXTURE_BARRIER,
    D3D12_TEXTURE_BARRIER_FLAG_DISCARD, D3D12_TEXTURE_BARRIER_FLAG_NONE,
};

use super::tests_detile::{allocator_on, assert_reads_back, content, plan};
use super::*;
use crate::resource::tests::{bound_uploader, ring_test_device, wait_fence};

fn layouts(barriers: &[D3D12_TEXTURE_BARRIER]) -> Vec<(i32, i32)> {
    barriers.iter().map(|b| (b.LayoutBefore.0, b.LayoutAfter.0)).collect()
}

fn texture(layout: InitialLayout) -> (crate::resource::upload::Uploader, HostTexture, TexturePlan) {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let mut p = plan(Dimension::Texture2D, (64, 64, 1, 3), 28, Swizzle::SW_4KB_S);
    p.layout = layout;
    let host = create_texture(&allocator_on(&device), &p).unwrap();
    (up, host, p)
}

#[test]
fn an_overwrite_of_a_common_texture_moves_no_layout() {
    let (_up, host, _) = texture(InitialLayout::Common);
    let common = D3D12_BARRIER_LAYOUT_COMMON.0;
    // A streamed upgrade of mips 0..2 over content: COMMON stays COMMON on
    // exactly the subresources written.
    let (to_copy, back) = upload_barriers(host.resource(), false, 0, 2, Some(D3D12_BARRIER_LAYOUT_COMMON), D3D12_BARRIER_LAYOUT_COMMON);
    assert_eq!(layouts(&to_copy), vec![(common, common); 2]);
    assert_eq!(layouts(&back), vec![(common, common); 2]);
    assert_eq!(to_copy.iter().map(|b| b.Subresources.IndexOrFirstMipLevel).collect::<Vec<_>>(), vec![0, 1]);
    // The first content still starts from UNDEFINED (no engine list has it).
    let (first, _) = upload_barriers(host.resource(), true, 0, 3, None, D3D12_BARRIER_LAYOUT_COMMON);
    assert_eq!(layouts(&first), vec![(D3D12_BARRIER_LAYOUT_UNDEFINED.0, common)]);
}

#[test]
fn the_copy_layout_is_common_only_for_a_common_rest() {
    let common = D3D12_BARRIER_LAYOUT_COMMON;
    assert_eq!(layout::copy_layout(common, D3D12_BARRIER_LAYOUT_COPY_DEST), common);
    assert_eq!(layout::copy_layout(common, D3D12_BARRIER_LAYOUT_COPY_SOURCE), common);
    let srv = D3D12_BARRIER_LAYOUT_SHADER_RESOURCE;
    assert_eq!(layout::copy_layout(srv, D3D12_BARRIER_LAYOUT_COPY_DEST), D3D12_BARRIER_LAYOUT_COPY_DEST);
    assert_eq!(layout::copy_layout(srv, D3D12_BARRIER_LAYOUT_COPY_SOURCE), D3D12_BARRIER_LAYOUT_COPY_SOURCE);
}

#[test]
fn an_overwrite_of_a_shader_resource_texture_still_moves_its_layout() {
    // The open callers' shape: named in the contract, counted
    // `texture/overwrite-relayout`.
    let (_up, host, _) = texture(InitialLayout::ShaderResource);
    let srv = D3D12_BARRIER_LAYOUT_SHADER_RESOURCE;
    let (to_copy, back) = upload_barriers(host.resource(), true, 0, 3, Some(srv), srv);
    assert_eq!(layouts(&to_copy), vec![(srv.0, D3D12_BARRIER_LAYOUT_COPY_DEST.0)]);
    assert_eq!(layouts(&back), vec![(D3D12_BARRIER_LAYOUT_COPY_DEST.0, srv.0)]);
    assert_eq!(to_copy[0].Flags, D3D12_TEXTURE_BARRIER_FLAG_NONE, "an overwrite keeps what it does not write");
}

#[test]
fn a_first_fill_discards_what_the_memory_held() {
    let (_up, host, _) = texture(InitialLayout::Common);
    let common = D3D12_BARRIER_LAYOUT_COMMON;
    let (to_copy, back) = upload_barriers(host.resource(), true, 0, 3, None, common);
    assert_eq!(layouts(&to_copy), vec![(D3D12_BARRIER_LAYOUT_UNDEFINED.0, common.0)]);
    assert_eq!((to_copy[0].Flags, back[0].Flags), (D3D12_TEXTURE_BARRIER_FLAG_DISCARD, D3D12_TEXTURE_BARRIER_FLAG_NONE));
}

#[test]
fn a_common_texture_overwritten_in_place_reads_back_the_new_content() {
    let (up, host, p) = texture(InitialLayout::Common);
    let (linear, tiled) = content(&p);
    let first = upload_texture(&up, &host, &p, &tiled, 0, 3).unwrap();
    wait_fence(&up, first);
    // Different bytes over the live content, copied in COMMON.
    let mut linear = linear;
    linear.bytes.iter_mut().for_each(|b| *b ^= 0x5a);
    let other = console_layout(&p).unwrap().tile_resource(&linear).unwrap();
    let second = upload_texture(&up, &host, &p, &other, 0, 3).unwrap();
    assert!(second >= first);
    wait_fence(&up, second);
    assert_eq!(host.layout(), D3D12_BARRIER_LAYOUT_COMMON);
    assert_reads_back(&up, &host, &linear);
}

/// The COMMON overwrite (copy into `COMMON`, same-layout barriers) on a
/// debug device with GPU-based validation: no message. Process-wide debug
/// layer: `cargo test -p enginehook-d3d12 --lib texture::tests_overwrite -- --ignored`.
#[test]
#[ignore = "process-wide debug layer: run alone"]
fn the_common_overwrite_passes_the_debug_layer() {
    let (device, info) = super::tests_layout::debug_device();
    let up = bound_uploader(&device);
    let mut p = plan(Dimension::Texture2D, (64, 64, 1, 3), 28, Swizzle::SW_4KB_S);
    p.layout = InitialLayout::Common;
    let host = create_texture(&allocator_on(&device), &p).unwrap();
    let (_, tiled) = content(&p);
    upload_texture(&up, &host, &p, &tiled, 0, 3).unwrap();
    // A streamed upgrade's shape: mips 0..2 over live content.
    let last = upload_texture(&up, &host, &p, &tiled, 0, 3).unwrap();
    wait_fence(&up, last);
    assert_eq!(super::tests_layout::messages(&info), Vec::<String>::new(), "overwrite in COMMON");
}

/// The copy-queue probe: a
/// texture resting in `COMMON`, never GPU-written, is filled twice in one
/// upload value on the COPY queue with no barrier of any kind (the second
/// copy in an execute call of its own), then the direct queue reads it
/// back (its own `COMMON -> COPY_SOURCE` bracket, after the copy queue's
/// fence). Debug layer and GPU-based validation on: the second content reads
/// back and no message is reported. Run alone:
/// `cargo test -p enginehook-d3d12 --lib -- --ignored --exact texture::tests_overwrite::a_common_texture_copied_on_the_copy_queue_passes_the_debug_layer`.
#[test]
#[ignore = "process-wide debug layer: run alone"]
fn a_common_texture_copied_on_the_copy_queue_passes_the_debug_layer() {
    let (device, info) = super::tests_layout::debug_device();
    let up = bound_uploader(&device);
    let mut p = plan(Dimension::Texture2D, (64, 64, 1, 3), 28, Swizzle::SW_4KB_S);
    p.layout = InitialLayout::Common;
    let host = create_texture(&allocator_on(&device), &p).unwrap();
    assert_eq!(upload_route(&host), crate::resource::upload::Engine::Copy, "COMMON, no GPU-write flag");
    let (linear, tiled) = content(&p);
    // First content, then an overwrite of it in the same open value.
    let first = upload_texture(&up, &host, &p, &tiled, 0, 3).unwrap();
    let mut linear = linear;
    linear.bytes.iter_mut().for_each(|b| *b ^= 0x5a);
    let other = console_layout(&p).unwrap().tile_resource(&linear).unwrap();
    let second = upload_texture(&up, &host, &p, &other, 0, 3).unwrap();
    assert_eq!(first, second, "both copies in one upload value");
    wait_fence(&up, second);
    assert_eq!(host.layout(), D3D12_BARRIER_LAYOUT_COMMON);
    assert_reads_back(&up, &host, &linear);
    assert_eq!(super::tests_layout::messages(&info), Vec::<String>::new(), "copy queue, no barrier");
}

#[test]
fn only_a_common_texture_no_engine_queue_writes_routes_to_the_copy_queue() {
    use crate::resource::upload::Engine;
    let common = D3D12_BARRIER_LAYOUT_COMMON;
    assert_eq!(layout::copy_queue_texture(common, false), Engine::Copy);
    assert_eq!(layout::copy_queue_texture(common, true), Engine::Direct, "RT/DS/UAV: the engine moves its layout");
    assert_eq!(layout::copy_queue_texture(D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, false), Engine::Direct);
}
