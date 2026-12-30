//! `Barrier(groups)` (`+0x490`): the console record layouts against the host
//! ones, the shared enum values, each refusal and a live record.

use super::barrier_groups::*;
use super::barrier_table::*;
use super::tests::{as_this, drop_proven, live_list, test_device};
use super::*;
use std::ffi::c_void;
use std::mem::offset_of;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::*;

#[test]
fn the_console_records_are_the_host_layouts() {
    assert_eq!(offset_of!(ConsoleGroup, barriers), offset_of!(D3D12_BARRIER_GROUP, Anonymous));
    assert_eq!(offset_of!(ConsoleTexture, layout), offset_of!(D3D12_TEXTURE_BARRIER, LayoutBefore));
    assert_eq!(offset_of!(ConsoleTexture, resource), 0x18);
    assert_eq!(offset_of!(ConsoleTexture, range), 0x20);
    assert_eq!(offset_of!(ConsoleTexture, flags), 0x38);
    assert_eq!(offset_of!(ConsoleBuffer, resource), offset_of!(D3D12_BUFFER_BARRIER, pResource));
    assert_eq!(offset_of!(ConsoleBuffer, offset), offset_of!(D3D12_BUFFER_BARRIER, Offset));
    assert_eq!(offset_of!(ConsoleGlobal, access), offset_of!(D3D12_GLOBAL_BARRIER, AccessBefore));
}

#[test]
fn the_shared_values_are_the_host_values() {
    // Every bit the masks pass is a host bit of the same value.
    assert_eq!(D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0 as u32, 0x8000);
    assert_eq!(D3D12_BARRIER_SYNC_COPY_RAYTRACING_ACCELERATION_STRUCTURE.0 as u32, 0x0100_0000);
    assert_eq!(D3D12_BARRIER_SYNC_VIDEO_DECODE.0 as u32, 0x0010_0000);
    assert_eq!(D3D12_BARRIER_SYNC_SPLIT.0 as u32, 0x8000_0000);
    assert_eq!(D3D12_BARRIER_ACCESS_VIDEO_ENCODE_WRITE.0 as u32, 0x0040_0000);
    assert_eq!(D3D12_BARRIER_ACCESS_SHADING_RATE_SOURCE.0 as u32, 0x1_0000);
    assert_eq!(D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32, ACCESS_NO_ACCESS);
    assert_eq!(D3D12_BARRIER_LAYOUT_UNDEFINED.0 as u32, LAYOUT_UNDEFINED);
    assert_eq!(D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ.0 as u32, 19);
    assert_eq!(D3D12_BARRIER_LAYOUT_VIDEO_QUEUE_COMMON.0 as u32, LAYOUT_LAST_SHARED);
    // The desktop PRESENT is COMMON; the console's is 31.
    assert_eq!(D3D12_BARRIER_LAYOUT_PRESENT.0 as u32, LAYOUT_COMMON);
    assert_eq!(D3D12_TEXTURE_BARRIER_FLAG_DISCARD.0 as u32, TEXTURE_FLAG_DISCARD);
    assert_eq!(D3D12_BARRIER_TYPE_BUFFER.0 as u32, GROUP_BUFFER);
}

fn resource() -> *mut c_void {
    std::ptr::dangling_mut::<u64>().cast()
}

fn texture(layout: [u32; 2]) -> ConsoleTexture {
    ConsoleTexture {
        sync: [0x80, 0x10],
        access: [0x10, 0x80],
        layout,
        resource: resource(),
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
    }
}

fn buffer() -> ConsoleBuffer {
    ConsoleBuffer { sync: [0x1000, 0x80], access: [0x10, 0x80], resource: resource(), offset: 0, size: u64::MAX }
}

fn group<T>(kind: u32, records: &[T]) -> ConsoleGroup {
    ConsoleGroup { kind, count: records.len() as u32, barriers: records.as_ptr().cast() }
}

fn checked(groups: &[ConsoleGroup]) -> std::result::Result<bool, Refused> {
    // SAFETY: each group names its own records.
    unsafe { check(groups, true) }.map(|split| split.present)
}

fn shape(groups: &[ConsoleGroup]) -> &'static str {
    checked(groups).expect_err("refused").shape
}

#[test]
fn the_title_shapes_pass_and_only_layout_31_needs_the_split() {
    let textures = [texture([6, 2]), texture([LAYOUT_UNDEFINED, 3])];
    let buffers = [buffer()];
    let globals = [ConsoleGlobal { sync: [0x1, 0x1], access: [0, 0] }];
    let groups = [group(GROUP_TEXTURE, &textures), group(GROUP_BUFFER, &buffers), group(GROUP_GLOBAL, &globals)];
    assert_eq!(checked(&groups), Ok(false));
    let present = [texture([2, LAYOUT_CONSOLE_PRESENT])];
    assert_eq!(checked(&[group(GROUP_TEXTURE, &present)]), Ok(true));
    assert_eq!(host_texture(&present[0]).layout, [2, LAYOUT_COMMON]);
    assert_eq!(host_texture(&textures[1]).layout, [LAYOUT_UNDEFINED, 3]);
    // The state-22 side (sync NONE, NO_ACCESS alone) passes.
    let displayed = [ConsoleTexture { sync: [0x40, 0], access: [0x8, ACCESS_NO_ACCESS], ..present[0] }];
    assert_eq!(checked(&[group(GROUP_TEXTURE, &displayed)]), Ok(true));
}

/// A side with `SYNC_NONE` is told apart by the side, in every kind of group.
#[test]
fn a_barrier_with_no_sync_on_a_side_is_noted() {
    // SAFETY: the group names its own records.
    let of = |groups: &[ConsoleGroup]| unsafe { check(groups, true) }.unwrap().unsynced;
    let (none, full) = ([0, 0x40], [ACCESS_NO_ACCESS, 0x8]);
    let first = [texture([6, 2]), ConsoleTexture { sync: none, access: full, ..texture([31, 2]) }];
    let last = [ConsoleTexture { sync: [0x40, 0], access: [0x8, ACCESS_NO_ACCESS], ..texture([2, 31]) }];
    assert_eq!(of(&[group(GROUP_TEXTURE, &first[..1]), group(GROUP_BUFFER, &[buffer()])]), [false, false]);
    assert_eq!(of(&[group(GROUP_TEXTURE, &first)]), [true, false]);
    assert_eq!(of(&[group(GROUP_TEXTURE, &last)]), [false, true]);
    assert_eq!(of(&[group(GROUP_TEXTURE, &last), group(GROUP_TEXTURE, &first)]), [true, true]);
    let buffers = [buffer(), ConsoleBuffer { sync: [0, 0x80], access: [ACCESS_NO_ACCESS, 0x80], ..buffer() }];
    assert_eq!(of(&[group(GROUP_BUFFER, &buffers)]), [true, false]);
}

#[test]
fn each_unported_shape_is_refused_with_its_fields() {
    let mut bad = texture([2, 32]);
    let refused = checked(&[group(GROUP_TEXTURE, std::slice::from_ref(&bad))]).expect_err("layout 32");
    assert_eq!((refused.shape, refused.group, refused.index, refused.kind, refused.layout), ("barrier-layout", 0, 0, 1, [2, 32]));
    bad = ConsoleTexture { flags: 2, ..texture([0, 2]) };
    assert_eq!(shape(&[group(GROUP_TEXTURE, std::slice::from_ref(&bad))]), "barrier-texture-flags");
    bad = ConsoleTexture { resource: std::ptr::null_mut(), ..texture([0, 2]) };
    assert_eq!(shape(&[group(GROUP_TEXTURE, std::slice::from_ref(&bad))]), "barrier-resource-null");
    bad = ConsoleTexture { sync: [0x0200_0000, 0], ..texture([0, 2]) };
    assert_eq!(shape(&[group(GROUP_TEXTURE, std::slice::from_ref(&bad))]), "barrier-sync-bits");
    bad = ConsoleTexture { access: [0x0080_0000, 0], ..texture([0, 2]) };
    assert_eq!(shape(&[group(GROUP_TEXTURE, std::slice::from_ref(&bad))]), "barrier-access-bits");
    bad = ConsoleTexture { access: [ACCESS_NO_ACCESS | 0x80, 0], ..texture([0, 2]) };
    assert_eq!(shape(&[group(GROUP_TEXTURE, std::slice::from_ref(&bad))]), "barrier-no-access-mixed");
    let ranged = ConsoleBuffer { offset: 256, ..buffer() };
    assert_eq!(shape(&[group(GROUP_BUFFER, std::slice::from_ref(&ranged))]), "barrier-buffer-range");
    let null = ConsoleBuffer { resource: std::ptr::null_mut(), ..buffer() };
    assert_eq!(shape(&[group(GROUP_BUFFER, std::slice::from_ref(&null))]), "barrier-resource-null");
    let empty = ConsoleGroup { kind: GROUP_BUFFER, count: 1, barriers: std::ptr::null() };
    assert_eq!(shape(&[empty]), "barrier-group-null");
    let unknown = ConsoleGroup { kind: 3, count: 0, barriers: std::ptr::null() };
    let refused = checked(&[group(GROUP_BUFFER, &[buffer()]), unknown]).expect_err("type 3");
    assert_eq!((refused.shape, refused.group, refused.kind), ("barrier-group-type", 1, 3));
}

type BarrierSlot = extern "system" fn(This, u32, *const ConsoleGroup) -> HRESULT;

fn committed(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut out: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, desc, D3D12_RESOURCE_STATE_COMMON, None, &mut out)
    }
    .expect("a committed resource");
    out.expect("a resource")
}

#[test]
fn a_live_list_records_the_title_groups_and_closes() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    // SAFETY: a live list box from `live_list`.
    let console = unsafe { &*list };
    assert!(console.barriers.is_some(), "the test device has enhanced barriers");
    let target = committed(
        &device,
        &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 8,
            Height: 8,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        },
    );
    let data = committed(
        &device,
        &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 256,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        },
    );
    // The title's present pair: render target to its layout 31 and back.
    let textures = [
        ConsoleTexture { sync: [0, 0x40], access: [ACCESS_NO_ACCESS, 0x8], layout: [0, 2], resource: target.as_raw(), ..texture([0, 2]) },
        ConsoleTexture {
            sync: [0x40, 0],
            access: [0x8, ACCESS_NO_ACCESS],
            layout: [2, LAYOUT_CONSOLE_PRESENT],
            resource: target.as_raw(),
            ..texture([0, 2])
        },
    ];
    let buffers = [ConsoleBuffer { sync: [0x200, 0x80], access: [0x400, 0x80], resource: data.as_raw(), ..buffer() }];
    let groups = [group(GROUP_BUFFER, &buffers), group(GROUP_TEXTURE, &textures)];
    let entry = TABLE.0[at(console_slot::BARRIER_GROUPS)];
    // SAFETY: the table's `0x490` entry is `barrier_groups`.
    let slot: BarrierSlot = unsafe { std::mem::transmute_copy(&entry) };
    assert_eq!(slot(this, groups.len() as u32, groups.as_ptr()), S_OK);
    assert!(!console.faulted(), "the call recorded");
    // (A refusal stops the process at the `extern "system"` boundary; the
    // refusals are proved on `check` above.)
    drop_proven(list);
}

/// The companion barrier shapes: a range selects the companion planes and
/// slices it names, one naming no companion plane is refused; the moves into
/// and out of the UAV layout.
#[test]
fn companion_ranges_and_moves() {
    use super::barrier_companion::{Selection, moves_uav, select, touches_uav};
    let sel = |plane, planes, slice, slices| Some(Selection { plane, planes, slice, slices });
    assert_eq!(select([u32::MAX, 0, 0, 0, 0, 0], 1, 1), sel(0, 1, 0, 1), "all subresources");
    assert_eq!(select([0, 0, 0, 0, 0, 0], 1, 1), sel(0, 1, 0, 1), "subresource 0");
    assert_eq!(select([1, 0, 0, 0, 0, 0], 1, 1), None, "the stencil plane alone, no stencil companion");
    assert_eq!(select([0, 1, 0, 1, 0, 2], 1, 1), sel(0, 1, 0, 1), "mip 0, slice 0, both planes");
    assert_eq!(select([0, 1, 0, 1, 1, 1], 1, 1), None, "plane 1 only");
    assert_eq!(select([1, 1, 0, 1, 0, 1], 1, 1), None, "mip 1");
    // Two companions (D16S8).
    assert_eq!(select([u32::MAX, 0, 0, 0, 0, 0], 2, 1), sel(0, 2, 0, 1), "all subresources");
    assert_eq!(select([0, 0, 0, 0, 0, 0], 2, 1), sel(0, 1, 0, 1), "subresource 0: depth");
    assert_eq!(select([1, 0, 0, 0, 0, 0], 2, 1), sel(1, 1, 0, 1), "subresource 1: stencil");
    assert_eq!(select([0, 1, 0, 1, 0, 2], 2, 1), sel(0, 2, 0, 1), "both planes");
    assert_eq!(select([0, 1, 0, 1, 0, 1], 2, 1), sel(0, 1, 0, 1), "the depth plane alone (live)");
    assert_eq!(select([0, 1, 0, 1, 1, 1], 2, 1), sel(1, 1, 0, 1), "the stencil plane alone");
    // A D16 array (one plane, 6 slices).
    assert_eq!(select([u32::MAX, 0, 0, 0, 0, 0], 1, 6), sel(0, 1, 0, 6), "all subresources");
    assert_eq!(select([3, 0, 0, 0, 0, 0], 1, 6), sel(0, 1, 3, 1), "subresource 3: slice 3");
    assert_eq!(select([0, 1, 0, 6, 0, 1], 1, 6), sel(0, 1, 0, 6), "every slice");
    assert_eq!(select([0, 1, 0, 1, 0, 1], 1, 6), sel(0, 1, 0, 1), "one slice");
    assert_eq!(select([0, 1, 2, 4, 0, 1], 1, 6), sel(0, 1, 2, 4), "slices 2..6");
    assert_eq!(select([0, 1, 6, 1, 0, 1], 1, 6), None, "a slice past the target");
    assert!(touches_uav([3, 3]) && touches_uav([4, 3]) && !touches_uav([4, 5]));
    assert!(moves_uav([4, 3]) && moves_uav([3, 5]));
    assert!(!moves_uav([3, 3]) && !moves_uav([4, 5]));
}

#[test]
fn the_census_counts_layout_moves_common_sides_and_full_syncs() {
    let mut census = Census::default();
    // RENDER_TARGET -> SHADER_RESOURCE: a move, no COMMON, no SYNC_ALL.
    census.texture(&texture([2, 4]));
    // The console PRESENT (31) -> COMMON side, same layout both sides.
    census.texture(&texture([LAYOUT_CONSOLE_PRESENT, LAYOUT_CONSOLE_PRESENT]));
    census.texture(&ConsoleTexture { sync: [0x1, 0x2], ..texture([LAYOUT_COMMON, 4]) });
    census.sync([0x4, 0x1]);
    census.sync([0x4, 0x8]);
    assert_eq!(census.layout_moves, 2);
    assert_eq!(census.layout_common, 2);
    assert_eq!(census.sync_all, 2);
    assert_eq!(census.undefined_kept, 0);
    census.texture(&texture([u32::MAX, 2]));
    census.texture(&ConsoleTexture { flags: 1, ..texture([u32::MAX, 2]) });
    census.texture(&texture([2, u32::MAX]));
    assert_eq!(census.undefined_kept, 1, "UNDEFINED before, no DISCARD, a named layout after");
}
