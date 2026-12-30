//! Which lists hold host commands,
//! on WARP only: bind state leaves a list empty, everything else marks it, a
//! cut keeps the mark per part and a reset clears it.

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12Resource, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_VIEWPORT,
};
use windows::Win32::Foundation::RECT;

use super::tests::{as_this, drop_proven, live_list};
use super::*;
use crate::command::Allocator;
use crate::console::queue::submission::{Batch, Submitted, Units};
use crate::fence::{FenceTimeline as _, Submit};
use crate::frame::FrameHost;
use crate::queue::DirectQueue;
use crate::resource::buffer::committed_buffer;

fn device() -> ID3D12Device {
    crate::texture::gpu_detile::tests::warp_device()
}

/// Every bind-state slot that needs no title object.
fn bind_state(this: This) {
    super::dispatch::rs_set_viewports(this, 1, &D3D12_VIEWPORT { Width: 8.0, Height: 8.0, MaxDepth: 1.0, ..Default::default() });
    super::dispatch::rs_set_scissor_rects(this, 1, &RECT { left: 0, top: 0, right: 8, bottom: 8 });
    super::dispatch::ia_set_primitive_topology(this, 4);
    assert_eq!(super::dispatch::om_set_stencil_ref(this, 3), S_OK);
    assert_eq!(super::dispatch::om_set_blend_factor(this, &[1.0; 4]), S_OK);
    assert_eq!(super::dispatch::ia_set_index_buffer(this, std::ptr::null()), S_OK);
    assert_eq!(super::quad_mask::sample_mask(this, u64::MAX), S_OK);
    super::binds::om_set_render_targets(this, 0, std::ptr::null(), 0, std::ptr::null());
    super::binds::clear_state(this, std::ptr::null());
}

#[test]
fn bind_state_alone_leaves_a_list_without_commands() {
    let device = device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let console = unsafe { &*list };
    assert!(!console.part_has_commands(0), "a new list holds nothing");
    bind_state(this);
    assert!(!console.faulted());
    assert!(!console.part_has_commands(0));
    // The answer does not depend on the close.
    assert_eq!(super::dispatch::close(this), S_OK);
    assert!(!console.part_has_commands(0));
    drop_proven(list);
}

/// Every way to the native list that is not a bind-state slot marks it: the
/// default is "holds commands".
#[test]
fn every_other_way_to_the_native_list_marks_it() {
    let device = device();
    type Reach = fn(This);
    let ways: [(&str, Reach); 4] = [
        ("recording_any", |this| assert!(recording_any(this).is_ok())),
        ("recording", |this| assert!(super::recording::recording(this).is_ok())),
        ("raytracing_list", |this| {
            let _ = raytracing_list(this);
        }),
        // SAFETY: a live console list of this test.
        ("foreign_recording", |this| assert!(unsafe { foreign_recording(this.cast_mut().cast()) }.is_ok())),
    ];
    for (name, reach) in ways {
        let (list, _allocator) = live_list(&device);
        reach(as_this(list));
        assert!(unsafe { &*list }.part_has_commands(0), "{name}");
        drop_proven(list);
    }
}

/// The slots that may take the state-only accessor, by name: a slot that
/// records work and is added here by mistake would lose its list.
#[test]
fn only_the_bind_state_slots_take_the_state_accessor() {
    const STATE_SLOTS: [&str; 22] = [
        "set_descriptor_heaps",
        "ia_set_primitive_topology",
        "rs_set_viewports",
        "rs_set_scissor_rects",
        "om_set_blend_factor",
        "om_set_stencil_ref",
        "set_compute_root_descriptor_table",
        "set_graphics_root_descriptor_table",
        "set_compute_root_32bit_constants",
        "set_graphics_root_32bit_constants",
        "set_compute_root_shader_resource_view",
        "set_graphics_root_shader_resource_view",
        "ia_set_index_buffer",
        "ia_set_vertex_buffers",
        "set_pipeline_state",
        "set_compute_root_signature",
        "set_graphics_root_signature",
        "om_set_render_targets",
        "clear_state",
        "sample_mask",
        // Change the bound pipeline; the draw that follows takes the list.
        "limit",
        "settle",
    ];
    let sources = [
        include_str!("arena_cpu.rs"),
        include_str!("barrier_groups.rs"),
        include_str!("binds.rs"),
        include_str!("copy_texture.rs"),
        include_str!("dispatch.rs"),
        include_str!("foreign.rs"),
        include_str!("labels.rs"),
        include_str!("markers.rs"),
        include_str!("newer.rs"),
        include_str!("quad_mask.rs"),
        include_str!("readback_write_end.rs"),
        include_str!("timestamps.rs"),
        include_str!("waits.rs"),
        include_str!("work.rs"),
    ];
    let mut found = Vec::new();
    for source in sources {
        let mut function = "";
        for line in source.lines() {
            if let Some(at) = line.find("fn ").filter(|_| !line.trim_start().starts_with("//")) {
                function = line[at + 3..].split(['(', '<']).next().unwrap_or("");
            }
            if line.contains("recording_state(this)") || line.contains("recording_state_any(this)") {
                found.push(function);
            }
            assert!(!line.contains("native_for_state()"), "{function} reaches past the accessors");
        }
    }
    found.sort_unstable();
    let mut expected = STATE_SLOTS.to_vec();
    expected.sort_unstable();
    assert_eq!(found, expected);
}

#[test]
fn a_cut_keeps_the_mark_per_part_and_a_reset_clears_it() {
    let device = device();
    let raw = try_create_pool(&device, ListKind::Direct).expect("a pool list");
    let allocator = Allocator::<crate::queue::Direct>::create(&device).expect("an allocator");
    // SAFETY: the allocator outlives the list.
    let borrowed = unsafe { AllocatorRef::from_raw(allocator.raw().as_raw()) };
    // SAFETY: the live box made above, used by this thread only.
    let console = unsafe { &mut *raw };
    console.reset_pool(&borrowed).unwrap();
    assert!(!console.part_has_commands(0));
    // Part 0 holds commands, part 1 bind state only, part 2 commands.
    assert!(console.native().is_some());
    console.cut().unwrap();
    bind_state(as_this(raw));
    console.cut().unwrap();
    assert!(console.native().is_some());
    assert_eq!([0, 1, 2].map(|part| console.part_has_commands(part)), [true, false, true]);
    console.title_close().unwrap();
    assert_eq!([0, 1, 2].map(|part| console.part_has_commands(part)), [true, false, true]);

    // The next generation starts empty.
    console.reset_pool(&borrowed).unwrap();
    assert_eq!(console.part_count(), 1);
    assert!(!console.part_has_commands(0));
    console.title_close().unwrap();
    drop_proven(raw);
}

fn buffer(device: &ID3D12Device, readback: bool) -> ID3D12Resource {
    let (heap, state) = if readback {
        (D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)
    } else {
        (D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)
    };
    committed_buffer(device, heap, state, 8, D3D12_RESOURCE_FLAG_NONE).unwrap()
}

fn word(buffer: &ID3D12Resource, at: usize, write: Option<u32>) -> u32 {
    let mut base = std::ptr::null_mut();
    // SAFETY: an 8-byte CPU-visible buffer, mapped for the access.
    unsafe {
        buffer.Map(0, None, Some(&mut base)).unwrap();
        let word = base.cast::<u32>().add(at);
        if let Some(value) = write {
            word.write_volatile(value);
        }
        let value = word.read_volatile();
        buffer.Unmap(0, None);
        value
    }
}

/// `[copy, empty, copy]` on a WARP queue: two native lists run, in order.
#[test]
fn the_lists_around_an_empty_one_execute_in_order() {
    let device = device();
    let (source, target) = (buffer(&device, false), buffer(&device, true));
    word(&source, 0, Some(11));
    word(&source, 1, Some(22));
    let queue = std::sync::Arc::new(DirectQueue::create(&device).unwrap());
    let host = FrameHost::new(&device, &queue).unwrap();

    let mut made: Vec<_> = (0..3).map(|_| live_list(&device)).collect();
    let copy = |list: usize, at: u64| {
        super::work::copy_buffer_region(as_this(made[list].0), target.as_raw().cast_const().cast(), 0, source.as_raw().cast_const().cast(), at, 4);
    };
    copy(0, 0);
    bind_state(as_this(made[1].0));
    copy(2, 4);
    for (list, _) in &made {
        assert_eq!(super::dispatch::close(as_this(*list)), S_OK);
    }

    // SAFETY: three live boxes, each borrowed once.
    let [a, b, c] = [0, 1, 2].map(|i| unsafe { &mut *made[i].0 });
    let lists: [&mut dyn Submitted; 3] = [a, b, c];
    assert_eq!([0, 1, 2].map(|i| lists[i].has_commands(0)), [true, false, true]);
    let handles = [Some(lists[0].handle(0).unwrap()), Some(lists[2].handle(0).unwrap())];
    let units = Units { count: 3, empty: 0b010 };
    let batch = Batch { lists: &lists, units, handles: &handles, update: 0 };
    let value = host.submit(&Submit::Batch(&batch), &mut |_| {}).unwrap();
    host.engine().wait_for(value, 5_000).unwrap();
    assert_eq!(word(&target, 0, None), 22, "the later copy lands last");
    for (list, _) in made {
        drop_proven(list);
    }
}
