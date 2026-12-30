//! The R3..R5 arena: plan and node-view arithmetic (device-free) and one
//! real-device test of the arena's heap, the placed buffer and a node CBV and
//! SRV inside it.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAGS, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER, D3D12_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::arena::{self, ArenaPlan};
use super::node_view::{self, NODE_OFFSET, NODE_RANGE, NODE_SHAPE};
use super::shape::{BUFFER_FORMAT, VIEW_RAW, VIEW_STRUCTURED_FORMAT};
use super::{arena_heap, write};

/// `D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING`.
const MAPPING: u32 = 0x1688;

fn buffer_view(format: i32, first: u64, count: u32, stride: u32, flags: i32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: first,
                NumElements: count,
                StructureByteStride: stride,
                Flags: D3D12_BUFFER_SRV_FLAGS(flags),
            },
        },
    }
}

fn first_element(view: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> u64 {
    // SAFETY: every view built here is a buffer view.
    unsafe { view.Anonymous.Buffer.FirstElement }
}

#[test]
fn the_plan_refuses_a_null_base_and_short_or_wrapping_ranges() {
    assert!(ArenaPlan::new(0x1_0000, 0x4_0000, 0x5_0000).is_ok());
    assert_eq!(ArenaPlan::new(0, 0x4_0000, 0x5_0000), Err(arena::ARENA_PLAN));
    assert_eq!(ArenaPlan::new(0x1_0000, 0, 0x5_0000), Err(arena::ARENA_PLAN));
    assert_eq!(ArenaPlan::new(0x1_0000, 0x5_0000, 0x4_0000), Err(arena::ARENA_PLAN));
    assert_eq!(ArenaPlan::new(usize::MAX - 0xFFFF, 0x1_0000, 0x2_0000), Err(arena::ARENA_PLAN));
}

#[test]
fn a_node_offset_is_inside_the_arena_or_none() {
    let base = 0x10_0000;
    let at = base as u64;
    let plan = ArenaPlan::new(base, 0x1000, 0x1000).unwrap();
    assert_eq!(plan.offset_of(at, 0x1000), Some(0));
    assert_eq!(plan.offset_of(at + 0x800, 0x800), Some(0x800));
    assert_eq!(plan.offset_of(at + 0x800, 0x801), None, "past the end");
    assert_eq!(plan.offset_of(at - 16, 16), None, "below the base");
    assert_eq!(plan.offset_of(0x5000_0000, 4), None, "a texture address");
    assert_eq!(plan.offset_of(0, 1), None, "no card memory is no address");
}

#[test]
fn the_card_memory_follows_the_ram_in_the_buffer_from_its_own_address() {
    use super::arena::{Place, Video, cpu_offset_in, gpu_address_in, place_in};
    let ram = ArenaPlan::new(0x2_0000_0000, 0x4_0000, 0x5_0000).unwrap();
    // Above the RAM or below it: the driver chooses.
    for cpu in [0x7_0000_0000u64, 0x1_0000_0000] {
        let plan = ram.with_video(Video { cpu: cpu as usize, bytes: 0x3_0000 }).unwrap();
        assert_eq!(plan.engine_bytes, 0x8_0000, "the engine asks for the whole buffer");
        assert_eq!(plan.offset_of(cpu, 0x3_0000), Some(0x5_0000));
        assert_eq!(plan.offset_of(cpu + 0x2_FFF0, 0x10), Some(0x7_FFF0));
        assert_eq!(plan.offset_of(cpu + 0x2_FFF0, 0x11), None);
        assert_eq!(plan.offset_of(cpu - 1, 1), None);
        // A range never runs from the RAM on into the card memory: its CPU
        // addresses do not follow.
        assert_eq!(plan.offset_of(0x2_0004_FFF0, 0x20), None);
        for offset in [0, 0x4_FFFF, 0x5_0000, 0x7_FFFF] {
            assert_eq!(plan.offset_of(plan.cpu_of(offset), 1), Some(offset));
        }
        let gpu = Some((0x10_0000_0000, 0x8_0000));
        assert_eq!(cpu_offset_in(Some(plan), cpu + 4), Some(0x5_0004));
        assert_eq!(gpu_address_in(Some(plan), gpu, cpu + 4, 4), Some(0x10_0005_0004));
        assert_eq!(place_in(Some(plan), gpu, cpu + 4), Place::Cpu(0x5_0004));
    }
    // No address, no bytes, or over the RAM.
    for (cpu, bytes) in [(0, 0x1_0000), (0x7_0000_0000, 0), (0x2_0004_0000, 0x1_0000), (0x1_FFFF_0000, 0x2_0000)] {
        assert_eq!(ram.with_video(Video { cpu, bytes }), Err(arena::ARENA_PLAN));
    }
}

#[test]
fn a_raw_node_view_moves_its_first_element_by_the_offset() {
    // build_a: R32_TYPELESS RAW, NumElements = 128 / 4, node 16-aligned.
    let raw = buffer_view(39, 0, 32, 0, 1);
    assert_eq!(node_view::view_bytes(&raw), Ok(128));
    let (native, bytes, index) = node_view::native_desc(&raw, 0x2_0010).unwrap();
    assert_eq!((bytes, index), (0, 0), "raw views stay on the arena buffer");
    assert_eq!(first_element(&native), 0x2_0010 / 4);
    assert_eq!(native.Format, DXGI_FORMAT(39));
}

#[test]
fn typed_node_views_sit_on_their_element_and_structured_ones_keep_the_byte_offset() {
    // R32G32B32A32_FLOAT at a 16-aligned node: fine.
    let typed = buffer_view(2, 0, 4, 0, 0);
    let (native, bytes, index) = node_view::native_desc(&typed, 0x40).unwrap();
    assert_eq!((first_element(&native), bytes, index), (4, 0, 0));
    // R32G32B32_FLOAT (12 bytes) at a 16-byte node offset: `4 mod 12`, a
    // whole element from the buffer 128 KiB before R3 (`0x2_0000 % 12 ==
    // 8`), even in R3's first 64 KiB...
    let rgb = buffer_view(6, 0, 4, 0, 0);
    let (native, _, index) = node_view::native_desc(&rgb, 0x10).unwrap();
    assert_eq!((first_element(&native), index), ((0x10 + 0x2_0000) / 12, 1));
    // ...and at `0x1_0000 + 0x30` (`4 mod 12` too).
    let (native, _, index) = node_view::native_desc(&rgb, 0x1_0030).unwrap();
    assert_eq!((first_element(&native), index), ((0x1_0030 + 0x2_0000) / 12, 1));
    // Structured stride 48 at 0x40 (not a stride multiple): the desc is
    // kept and the whole offset goes to the raw placement.
    let structured = buffer_view(0, 0, 2, 48, 0);
    let (native, bytes, index) = node_view::native_desc(&structured, 0x40).unwrap();
    assert_eq!((first_element(&native), bytes, index), (0, 0x40, 0));
    assert_eq!(node_view::view_bytes(&structured), Ok(96));
}

/// The live typed stops. Stages read typed views by element index through a
/// typed handle, so each is a real typed view on a buffer starting before R3,
/// in the buffer-view format row: `4 mod 12` on the one 128 KiB before
/// (`0x2_0000 % 12 == 8`), `8 mod 12` on the one 64 KiB before
/// (`0x1_0000 % 12 == 4`); a 12-aligned node stays on the arena buffer.
#[test]
fn the_live_rgb32_nodes_are_typed_views_on_the_lead_buffers() {
    let rgb = buffer_view(6, 0, 32, 0, 0);
    assert_eq!(node_view::view_bytes(&rgb), Ok(32 * 12));
    let (native, bytes, index) = node_view::native_desc(&rgb, 0x150_ad80).unwrap();
    assert_eq!((index, bytes), (1, 0));
    assert_eq!(arena::VIEW_BASES[index], 0x2_0000);
    assert_eq!(first_element(&native), (0x150_ad80 + 0x2_0000) / 12);
    assert_eq!(native.Format, DXGI_FORMAT(6));
    // SAFETY: a buffer view.
    assert_eq!(unsafe { native.Anonymous.Buffer.NumElements }, 32);
    let (native, _, index) = node_view::native_desc(&rgb, 0x150_ad80 + 4).unwrap();
    assert_eq!((index, first_element(&native)), (2, (0x150_ad84 + 0x1_0000) / 12));
    let (native, _, index) = node_view::native_desc(&rgb, 0x150_ad80 - 4).unwrap();
    assert_eq!((index, first_element(&native)), (0, (0x150_ad80 - 4) / 12));
    // The second live stop: 42 elements at 0x1a600, on the 64 KiB lead.
    let low = buffer_view(6, 0, 42, 0, 0);
    let (native, bytes, index) = node_view::native_desc(&low, 0x1_a600).unwrap();
    assert_eq!((index, bytes, first_element(&native)), (2, 0, (0x1_a600 + 0x1_0000) / 12));
    assert_eq!((0x1_a600 + 0x1_0000) % 12, 0);
    // UINT and SINT take the same row; TYPELESS is no view format.
    for code in [7, 8] {
        assert_eq!(node_view::native_desc(&buffer_view(code, 0, 32, 0, 0), 0x150_ad80).unwrap().0.Format, DXGI_FORMAT(code));
    }
    assert_eq!(node_view::native_desc(&buffer_view(5, 0, 32, 0, 0), 0x150_ad80).err(), Some(BUFFER_FORMAT));
}

/// Every 4-aligned offset, from R3's first byte on, is a whole 12-byte
/// element from exactly one start, the first start that fits wins (the
/// arena buffer whenever possible), and an element no lead fits stays
/// refused.
#[test]
fn an_element_start_is_the_first_lead_that_fits() {
    assert_eq!(arena::VIEW_BASES, [0, arena::VIEW_LEAD, 0x1_0000]);
    for base in [0u64, 0x1_0000, 0x1_a600 - 0x10, 0x2_0000, 0x150_ad80] {
        for offset in (base..base + 4 * 12).step_by(4) {
            let fits: Vec<_> = arena::VIEW_BASES.iter().filter(|&&lead| (offset + lead) % 12 == 0).collect();
            assert_eq!(fits.len(), 1, "offset {offset:#x}");
            let (index, start) = arena::element_start(offset, 12).unwrap();
            assert_eq!(start, offset + arena::VIEW_BASES[index]);
            assert_eq!(start % 12, 0);
        }
    }
    for element in [1, 2, 4, 8, 16] {
        assert_eq!(arena::element_start(0x150_ad80, element), Some((0, 0x150_ad80)));
        assert_eq!(arena::element_start(0x10, element), Some((0, 0x10)));
    }
    // The old gap (below the 64 KiB / 128 KiB bases) is closed.
    assert_eq!(arena::element_start(4, 12), Some((1, 0x2_0004)));
    assert_eq!(arena::element_start(8, 12), Some((2, 0x1_0008)));
    assert_eq!(node_view::native_desc(&buffer_view(6, 0, 1, 0, 0), 0x8).map(|(_, b, i)| (b, i)), Ok((0, 2)));
    // A 24-byte element: the leads are 0, 8 and 16 mod 24, so an offset at
    // `20 mod 24` fits none; `0x1_0004 + 0x18 * 0x1000 = 20 mod 24`.
    assert_eq!(arena::element_start(0x1_0004 + 0x18 * 0x1000, 24), None);
    assert_eq!(arena::element_start(0x40, 0), None);
}

/// The named refusal stays for a typed element no start fits: a node off
/// 4 (never produced: nodes are 16-aligned) has no whole 12-byte element
/// on any of the three buffers.
#[test]
fn a_typed_node_no_start_fits_is_the_named_refusal() {
    let rgb = buffer_view(6, 0, 1, 0, 0);
    assert_eq!(node_view::native_desc(&rgb, 0x2).err(), Some(NODE_OFFSET));
    assert_eq!(node_view::native_desc(&rgb, 0x1_a601).err(), Some(NODE_OFFSET));
}

/// The first live shape.
#[test]
fn the_frame_struct_node_becomes_a_raw_view_with_its_stride_in_the_word() {
    let view = buffer_view(0, 0, 1, 104, 0);
    let (mut native, bytes, _) = node_view::native_desc(&view, 0x33_fe90).unwrap();
    let word = super::view_word::srv_word_at(&mut native, false, bytes).unwrap();
    assert_eq!(native.Format, DXGI_FORMAT(39));
    // SAFETY: a buffer view.
    let b = unsafe { native.Anonymous.Buffer };
    assert_eq!(b.Flags.0, 1);
    assert_eq!(b.StructureByteStride, 0);
    assert_eq!(b.FirstElement * 4, 0x33_fe90, "16-aligned node: no start remainder");
    assert_eq!(b.NumElements, 104 / 4);
    assert_eq!(word, 104);
}

#[test]
fn node_view_shapes_outside_the_buffer_forms_are_named() {
    // RAW on a typed format, RAW with a stride, a structured view with a
    // format, a texture view and a format with no element size.
    assert_eq!(node_view::view_bytes(&buffer_view(2, 0, 4, 0, 1)).err(), Some(VIEW_RAW));
    assert_eq!(node_view::view_bytes(&buffer_view(39, 0, 4, 4, 1)).err(), Some(VIEW_RAW));
    assert_eq!(node_view::view_bytes(&buffer_view(2, 0, 4, 16, 0)).err(), Some(VIEW_STRUCTURED_FORMAT));
    let mut texture = buffer_view(28, 0, 4, 0, 0);
    texture.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
    assert_eq!(node_view::view_bytes(&texture).err(), Some(NODE_SHAPE));
    assert_eq!(node_view::view_bytes(&buffer_view(71, 0, 4, 0, 0)).err(), Some(BUFFER_FORMAT));
}

#[test]
fn a_node_view_whose_bytes_or_first_element_wrap_is_the_named_range_refusal() {
    // `FirstElement + NumElements` wraps; `(first + count) * element` wraps.
    assert_eq!(node_view::view_bytes(&buffer_view(39, u64::MAX, 4, 0, 1)).err(), Some(NODE_RANGE));
    assert_eq!(node_view::view_bytes(&buffer_view(2, u64::MAX / 16, 4, 0, 0)).err(), Some(NODE_RANGE));
    // The node's own elements added to a `FirstElement` at the top wrap.
    assert_eq!(node_view::native_desc(&buffer_view(39, u64::MAX, 0, 0, 1), 16).err(), Some(NODE_RANGE));
}

#[test]
fn element_sizes_are_the_dxgi_buffer_formats() {
    assert_eq!(node_view::element_bytes(2), Some(16));
    assert_eq!(node_view::element_bytes(6), Some(12));
    assert_eq!(node_view::element_bytes(10), Some(8));
    assert_eq!(node_view::element_bytes(28), Some(4));
    assert_eq!(node_view::element_bytes(41), Some(4));
    assert_eq!(node_view::element_bytes(54), Some(2));
    assert_eq!(node_view::element_bytes(61), Some(1));
    assert_eq!(node_view::element_bytes(0), None);
    assert_eq!(node_view::element_bytes(71), None, "BC1 is not a buffer format");
}

/// A real device: the mapped heap, the buffers placed on it, a 256-aligned node CBV accepted and
/// a 16-aligned one refused, and a raw node SRV written on the buffer. The
/// one process-wide arena registration is this test's.
#[test]
fn the_arena_buffer_takes_node_cbvs_and_srvs() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
    };

    const ENGINE: u64 = 4 << 20;
    const NATIVE: u64 = ENGINE + 0x1_0000;
    const BEFORE: u64 = arena::VIEW_LEAD + 0x3_0000;
    let device = crate::resource::tests::ring_test_device();
    let plan = |before| {
        let flags = enginehook_contract::plan::BufferFlags { unordered_access: true, deny_shader_resource: false };
        enginehook_contract::plan::ArenaPlan::new(before, NATIVE, flags, enginehook_contract::plan::Lifetime::Process).unwrap()
    };
    let host = arena_heap::make(&device, &plan(BEFORE)).expect("the arena");
    assert_ne!(host.gpu_va, 0);
    // SAFETY: a live buffer.
    assert_eq!(unsafe { host.resource.GetDesc() }.Width, NATIVE);
    // The two typed-view starts: same memory, before R3, each to the end of
    // the arena.
    for (view, lead) in host.offset_views.iter().zip(&arena::VIEW_BASES[1..]) {
        // SAFETY: live buffers.
        assert_eq!(unsafe { view.GetDesc() }.Width, NATIVE + lead);
        assert_ne!(unsafe { view.GetGPUVirtualAddress() }, 0);
    }
    assert!(host.resources().iter().all(|&r| r != 0));

    arena::register(host.gpu_va, NATIVE).unwrap();
    assert_eq!(arena::register(host.gpu_va, NATIVE), Err(arena::ARENA_SECOND));
    // The three buffers' widths are read once at registration: the node
    // view creates use them instead of a `GetDesc` per create.
    arena::register_resources(host.resources()).unwrap();
    for (index, &raw) in host.resources().iter().enumerate() {
        let width = NATIVE + arena::VIEW_BASES[index];
        assert_eq!(arena::view_buffer(index), Some((raw, width)));
        assert_eq!(arena::buffer_width(raw), Some(width));
    }
    assert_eq!(arena::view_buffer(3), None);
    assert_eq!(arena::buffer_width(0x1000), None, "not an arena buffer");
    assert_eq!(arena::register_resources(host.resources()), Err(arena::ARENA_SECOND));
    // The engine's node CBV VA: node - R3 base + arena VA.
    let node = 0x3_0100u64;
    let cbv = write::cbv_desc(host.gpu_va + node, 0x90).unwrap();
    assert_eq!(cbv.SizeInBytes, 0x100, "rounded to 256");
    assert_eq!(write::cbv_desc(host.gpu_va + node + 0x10, 0x90), Err(write::CBV_ALIGNMENT));
    assert_eq!(write::cbv_desc(host.gpu_va + NATIVE, 0x100), Err(write::NODE_VA_UNPORTED));
    // The last 256 bytes of the engine range still round inside the buffer.
    assert!(write::cbv_desc(host.gpu_va + ENGINE - 0x100, 0x10).is_ok());

    let heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 2,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        })
    }
    .unwrap();
    let at: D3D12_CPU_DESCRIPTOR_HANDLE = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    // SAFETY: a live CPU heap slot, a checked desc inside the live buffer.
    unsafe { device.CreateConstantBufferView(Some(&cbv), at) };
    // The null view is a desc too (address 0), never a null pointer.
    // SAFETY: as above; address 0 names no buffer.
    unsafe { device.CreateConstantBufferView(Some(&write::cbv_desc(0, 0).unwrap()), at) };
    let (srv, _, _) = node_view::native_desc(&buffer_view(39, 0, 32, 0, 1), node).unwrap();
    // SAFETY: as above.
    unsafe { device.CreateShaderResourceView(&host.resource, Some(&srv), at) };
    // An R32G32B32_FLOAT node at `4 mod 12` on the buffer 128 KiB before
    // R3, and the same view past that buffer's end refused by its own width.
    let rgb = buffer_view(6, 0, 32, 0, 0);
    let (typed, bytes, index) = node_view::native_desc(&rgb, 0x30_0010).unwrap();
    assert_eq!((bytes, index), (0, 1));
    let shifted = &host.offset_views[index - 1];
    // SAFETY: as above.
    unsafe { device.CreateShaderResourceView(shifted, Some(&typed), at) };
    let mut past = typed;
    // SAFETY: a buffer view.
    let width = unsafe { shifted.GetDesc() }.Width;
    past.Anonymous.Buffer.FirstElement = width / 12 - 31;
    assert_eq!(super::view_word::srv_plan(&mut past, Some(width)), Err(super::view_word::VIEW_BUFFER_RANGE));
    // The CPU writes the engine's memory and reads it back at the same address.
    // SAFETY: inside the mapped heap.
    unsafe {
        let p = (host.cpu + node as usize) as *mut u32;
        p.write_volatile(0xC0FF_EE00);
        assert_eq!(p.read_volatile(), 0xC0FF_EE00);
    }
    // The buffers drop before their heap.
    drop(host);
}

#[test]
fn a_cbv_location_is_placed_against_the_arena_for_the_stop_report() {
    use super::arena::{Place, place_in};
    let plan = ArenaPlan::new(0x2_0000_0000, 0x4_0000, 0x5_0000).unwrap();
    let gpu = Some((0x10_0000_0000, 0x5_0000));
    // The engine's translation with the CPU base hands over the CPU address.
    assert_eq!(place_in(Some(plan), gpu, 0x2_0000_1230), Place::Cpu(0x1230));
    assert_eq!(place_in(Some(plan), gpu, 0x10_0000_1200), Place::Gpu(0x1200));
    assert_eq!(place_in(Some(plan), gpu, 0x10_0005_0000), Place::Outside);
    assert_eq!(place_in(None, None, 0x2_0000_1230), Place::Outside);
    assert_eq!(Place::Cpu(0x1230).name(), "arena-cpu");
    assert_eq!(Place::Outside.offset(), 0);
}

#[test]
fn a_gpu_address_inside_the_arena_cpu_allocation_is_named_by_its_offset() {
    use super::arena::cpu_offset_in;
    let plan = ArenaPlan::new(0x2_0000_0000, 0x4_0000, 0x5_0000).unwrap();
    // The live fault: R3..R5 CPU base + 0x4ca4000 handed over as a GPU VA.
    assert_eq!(cpu_offset_in(Some(plan), 0x2_0000_0000), Some(0));
    assert_eq!(cpu_offset_in(Some(plan), 0x2_0004_c000), Some(0x4_c000));
    // The committed tail counts: the allocation is `native_bytes` wide.
    assert_eq!(cpu_offset_in(Some(plan), 0x2_0004_ffff), Some(0x4_ffff));
    assert_eq!(cpu_offset_in(Some(plan), 0x2_0005_0000), None);
    assert_eq!(cpu_offset_in(Some(plan), 0x1_ffff_ffff), None);
    // A native GPU VA and the null address are not arena CPU addresses.
    assert_eq!(cpu_offset_in(Some(plan), 0x10_0000_1200), None);
    assert_eq!(cpu_offset_in(Some(plan), 0), None);
    // Before the regions seam ran nothing is named.
    assert_eq!(cpu_offset_in(None, 0x2_0000_1230), None);
}

#[test]
fn an_arena_cpu_address_maps_to_the_same_byte_of_the_registered_buffer() {
    use super::arena::gpu_address_in;
    let plan = ArenaPlan::new(0x2_0000_0000, 0x4_0000, 0x5_0000).unwrap();
    let gpu = Some((0x10_0000_0000, 0x5_0000));
    // Heap-1 geometry carved at R3 base + 0x4ca40: same offset on the GPU.
    assert_eq!(gpu_address_in(Some(plan), gpu, 0x2_0004_ca40, 12 * 46), Some(0x10_0004_ca40));
    assert_eq!(gpu_address_in(Some(plan), gpu, 0x2_0000_0000, 1), Some(0x10_0000_0000));
    // The last byte fits; one past, a range crossing the end, null, a GPU VA: none.
    assert_eq!(gpu_address_in(Some(plan), gpu, 0x2_0004_ffff, 1), Some(0x10_0004_ffff));
    assert_eq!(gpu_address_in(Some(plan), gpu, 0x2_0005_0000, 1), None);
    assert_eq!(gpu_address_in(Some(plan), gpu, 0x2_0004_fff0, 0x20), None);
    assert_eq!(gpu_address_in(Some(plan), gpu, 0, 1), None);
    assert_eq!(gpu_address_in(Some(plan), gpu, 0x10_0000_0040, 1), None);
    // Before the plan or the registration nothing maps.
    assert_eq!(gpu_address_in(None, gpu, 0x2_0000_0040, 1), None);
    assert_eq!(gpu_address_in(Some(plan), None, 0x2_0000_0040, 1), None);
}

#[test]
fn a_geometry_range_that_starts_in_the_arena_and_leaves_it_is_an_overrun() {
    use super::arena::gpu_overrun_in;
    let gpu = Some((0x10_0000_0000, 0x5_0000));
    assert!(!gpu_overrun_in(gpu, 0x10_0004_ca40, 12 * 46));
    assert!(!gpu_overrun_in(gpu, 0x10_0004_fff0, 0x10));
    assert!(gpu_overrun_in(gpu, 0x10_0004_fff0, 0x11));
    // Outside the arena entirely, or before it is registered: not this check's.
    assert!(!gpu_overrun_in(gpu, 0x20_0000_0000, 1 << 30));
    assert!(!gpu_overrun_in(None, 0x10_0004_fff0, 0x100));
}

/// The node SRV the slot writes now (scalar arm, desc built once) is the
/// one the desc path wrote before (`native_desc`, then `srv_word_at` and
/// `srv_plan` on the copy): same desc, word, plan and refusals, for every
/// buffer form, a lead-buffer start, a structured start off its stride, an
/// empty view and one past the buffer.
#[test]
fn a_node_srv_desc_from_scalars_is_the_desc_path_one() {
    use super::view_word::{self, BufferView};
    type Out = (D3D12_SHADER_RESOURCE_VIEW_DESC, u32, BufferView);
    fn before(view: &D3D12_SHADER_RESOURCE_VIEW_DESC, offset: u64, width: u64) -> Result<Out, &'static str> {
        let (mut desc, bytes, _) = node_view::native_desc(view, offset)?;
        let word = view_word::srv_word_at(&mut desc, false, bytes)?;
        let plan = view_word::srv_plan(&mut desc, Some(width))?;
        Ok((desc, word, plan))
    }
    fn now(view: &D3D12_SHADER_RESOURCE_VIEW_DESC, offset: u64, width: u64) -> Result<Out, &'static str> {
        let (arm, bytes, _) = node_view::native_arm(view, offset)?;
        super::view::node_srv_desc(view.Shader4ComponentMapping, arm, bytes, width)
    }
    fn fields(out: Result<Out, &'static str>) -> Result<(i32, i32, u32, u64, u32, u32, i32, u32, BufferView), &'static str> {
        out.map(|(d, word, plan)| {
            // SAFETY: a buffer view.
            let b = unsafe { d.Anonymous.Buffer };
            (d.Format.0, d.ViewDimension.0, d.Shader4ComponentMapping, b.FirstElement, b.NumElements, b.StructureByteStride, b.Flags.0, word, plan)
        })
    }
    let width = 0x40_0000;
    let mut texture = buffer_view(28, 0, 4, 0, 0);
    texture.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
    let mut mapping = buffer_view(39, 0, 32, 0, 1);
    mapping.Shader4ComponentMapping = 0x7;
    let cases = [
        (buffer_view(39, 0, 32, 0, 1), 0x2_0010),
        (buffer_view(39, 3, 32, 0, 1), 0x2_0014),
        (buffer_view(2, 0, 4, 0, 0), 0x40),
        (buffer_view(42, 1, 8, 0, 0), 0x24),
        (buffer_view(6, 0, 32, 0, 0), 0x150_ad80),
        (buffer_view(6, 0, 42, 0, 0), 0x1_a600),
        (buffer_view(0, 0, 1, 104, 0), 0x33_fe90),
        (buffer_view(0, 1, 2, 20, 0), 0x1c),
        (buffer_view(0, 0, 2, 6, 0), 0x2),
        (buffer_view(39, 0, 0, 0, 1), 0x100),
        (buffer_view(39, 0, 32, 0, 1), width),
        (buffer_view(6, 0, 1, 0, 0), 0x2),
        (buffer_view(5, 0, 32, 0, 0), 0x150_ad80),
        (buffer_view(39, u64::MAX, 0, 0, 1), 16),
        (texture, 0x40),
        (mapping, 0x40),
    ];
    for (view, offset) in cases {
        assert_eq!(fields(now(&view, offset, width)), fields(before(&view, offset, width)), "offset {offset:#x}");
    }
    assert_eq!(fields(now(&buffer_view(39, 0, 32, 0, 1), width - 64, width)).err(), Some(view_word::VIEW_BUFFER_RANGE));
}

/// The slot reads the engine's desc field by field: the same value a whole
/// copy reads, on every four-byte boundary (the alignment `read` asks for).
#[test]
fn the_engine_node_desc_reads_field_by_field() {
    let desc = node_view::NodeSrvDesc { view: buffer_view(6, 7, 42, 0, 0), node: 0x1234_5678_9abc };
    let mut words = [0u32; 13];
    for skew in [0usize, 1] {
        let at = words[skew..].as_mut_ptr().cast::<node_view::NodeSrvDesc>();
        // SAFETY: 0x30 bytes inside `words`, four-aligned.
        let read = unsafe {
            at.write_unaligned(desc);
            node_view::NodeSrvDesc::read(at)
        };
        // SAFETY: buffer views.
        let (a, b) = unsafe { (read.view.Anonymous.Buffer, desc.view.Anonymous.Buffer) };
        assert_eq!((read.view.Format, read.view.ViewDimension, read.view.Shader4ComponentMapping), (desc.view.Format, desc.view.ViewDimension, desc.view.Shader4ComponentMapping));
        assert_eq!((a.FirstElement, a.NumElements, a.StructureByteStride, a.Flags), (b.FirstElement, b.NumElements, b.StructureByteStride, b.Flags));
        assert_eq!(read.node, desc.node);
    }
}

/// Element arithmetic without a divide for power-of-two elements: the same
/// starts and counts as the divide.
#[test]
fn element_starts_and_counts_match_the_divide() {
    for element in [1u64, 2, 4, 8, 12, 16, 20, 24] {
        for offset in (0..0x200u64).chain([0x150_ad80, 0x1_a600, 0x33_fe90]) {
            let expect = arena::VIEW_BASES.iter().enumerate().find_map(|(i, &lead)| ((offset + lead) % element == 0).then_some((i, offset + lead)));
            assert_eq!(arena::element_start(offset, element), expect, "{offset:#x} / {element}");
            if let Some((_, start)) = expect {
                assert_eq!(arena::whole(start, element), start / element);
            }
        }
    }
}

#[test]
fn an_offset_names_the_engine_region_it_lies_in() {
    use arena::{Region, region_in};
    let starts = [0x100, 0x300, 0x400];
    let cases = [(0, Region::R3), (0xFF, Region::R3), (0x100, Region::R4), (0x2FF, Region::R4), (0x3FF, Region::R5), (0x400, Region::Card), (u64::MAX, Region::Card)];
    for (offset, region) in cases {
        assert_eq!(region_in(starts, offset), region, "{offset:#x}");
    }
}
