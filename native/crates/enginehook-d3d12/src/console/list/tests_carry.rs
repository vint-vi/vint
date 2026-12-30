//! The cut at a late label wait: the carried bind state (device-free), the
//! cut's named refusals, and a device run of a cut list against a producer
//! on another queue.

use super::carry::{Bound, RootCall, CUT_QUERY_OPEN, CUT_ROOT_UNTRACKED, CUT_VERTEX_UNTRACKED, CUT_VIEWPORT_UNTRACKED};
use super::tests::{as_this, drop_proven, live_list};
use super::*;
use crate::console::labels;
use crate::console::queue::submission::{label_segments, Batch, Submitted, Units};

fn calls(args: &super::carry::RootArgs) -> Vec<String> {
    let mut out = Vec::new();
    args_each(args, &mut out);
    out
}

fn args_each(args: &super::carry::RootArgs, out: &mut Vec<String>) {
    super::carry::each_for_test(args, &mut |call| {
        out.push(match call {
            RootCall::Constants(param, offset, values) => format!("c{param}@{offset}={values:?}"),
            RootCall::Srv(param, address) => format!("srv{param}={address:#x}"),
            RootCall::Uav(param, address) => format!("uav{param}={address:#x}"),
            RootCall::Table(param, handle) => format!("table{param}={handle:#x}"),
        })
    });
}

/// Root arguments come back as the calls that set them: contiguous constant
/// runs, views by kind, in parameter order.
#[test]
fn root_arguments_come_back_as_runs_and_views() {
    let mut bound = Box::new(Bound::EMPTY);
    bound.root_constants(false, 3, 0, &[7]);
    bound.root_constants(false, 1, 2, &[1, 2, 3]);
    bound.root_constants(false, 1, 6, &[9]);
    bound.root_view(false, 0, 0x1000, false);
    bound.root_view(false, 5, 0x2000, true);
    bound.root_constants(false, 1, 3, &[20]);
    assert_eq!(
        calls(&bound.graphics),
        vec!["srv0=0x1000", "c1@2=[1, 20, 3]", "c1@6=[9]", "c3@0=[7]", "uav5=0x2000"]
    );
    // A constant over a view replaces it; a view over constants too.
    bound.root_constants(false, 0, 0, &[4]);
    bound.root_view(false, 3, 0x3000, false);
    assert_eq!(calls(&bound.graphics), vec!["c0@0=[4]", "c1@2=[1, 20, 3]", "c1@6=[9]", "srv3=0x3000", "uav5=0x2000"]);
    assert!(bound.check().is_ok());
    // The full 64-word parameter.
    bound.root_constants(true, 63, 0, &[1; 64]);
    assert_eq!(calls(&bound.compute).len(), 1);
}

/// A table's base word ([`Bound::root_word`], the table bind's one-word
/// write) leaves the block exactly as a one-word `root_constants` does: over
/// nothing, over constants, over a view, and past the limit.
#[test]
fn a_table_word_is_a_one_word_constant() {
    let mut word = Box::new(Bound::EMPTY);
    let mut constants = Box::new(Bound::EMPTY);
    for compute in [false, true] {
        for bound in [&mut word, &mut constants] {
            bound.root_constants(compute, 1, 2, &[5, 6]);
            bound.root_view(compute, 2, 0x2000, true);
            bound.root_table(compute, 3, 0x3000);
        }
        for (param, value) in [(0, 0x40), (1, 0x80), (2, 0xC0), (3, 0x100), (63, 1)] {
            word.root_word(compute, param, value);
            constants.root_constants(compute, param, 0, &[value]);
        }
    }
    assert_eq!(calls(&word.graphics), calls(&constants.graphics));
    assert_eq!(calls(&word.compute), calls(&constants.compute));
    assert_eq!(calls(&word.graphics), vec!["c0@0=[64]", "c1@0=[128]", "c1@2=[5, 6]", "c2@0=[192]", "c3@0=[256]", "c63@0=[1]"]);
    assert!(word.check().is_ok());
    word.root_word(false, 64, 1);
    assert_eq!(word.check(), Err(CUT_ROOT_UNTRACKED));
}

/// A bind slot leaves out only what the native list holds: the same word on
/// a constant, the same address on an SRV, the same bind point; nothing after a
/// library recorded on the list, until the list is reset.
#[test]
fn a_held_word_or_view_is_the_same_value_of_the_same_kind() {
    let mut bound = Box::new(Bound::EMPTY);
    bound.root_signature_at(false, 0x10);
    assert!(!bound.holds_word(false, 1, 0), "never written, though its place reads 0");
    bound.root_word(false, 1, 7);
    bound.root_view(false, 2, 0x2000, false);
    bound.root_view(false, 3, 0x3000, true);
    bound.root_table(false, 4, 0x4000);
    assert!(bound.holds_word(false, 1, 7) && bound.holds_srv(false, 2, 0x2000));
    assert!(!bound.holds_word(false, 1, 8) && !bound.holds_word(true, 1, 7) && !bound.holds_word(false, 64, 7));
    assert!(!bound.holds_srv(false, 2, 0x2008) && !bound.holds_srv(true, 2, 0x2000) && !bound.holds_srv(false, 64, 0));
    assert!(!bound.holds_srv(false, 3, 0x3000), "a UAV is not the SRV");
    assert!(!bound.holds_srv(false, 4, 0x4000), "a table is not the SRV");
    // Another value by the constants slot counts, a word past the first does not.
    bound.root_constants(false, 1, 0, &[9]);
    assert!(bound.holds_word(false, 1, 9) && !bound.holds_word(false, 1, 7));
    bound.root_constants(false, 5, 1, &[9]);
    assert!(!bound.holds_word(false, 5, 0));
    // The same signature keeps the arguments, another one drops them for good.
    bound.root_signature_at(false, 0x10);
    assert!(bound.holds_word(false, 1, 9));
    bound.root_signature_at(false, 0x20);
    bound.root_signature_at(false, 0x10);
    assert!(!bound.holds_word(false, 1, 9) && !bound.holds_srv(false, 2, 0x2000));
    // A library's binds: nothing is left out, not even what is bound after it.
    bound.root_word(false, 1, 7);
    bound.root_table(false, 4, 0x4000);
    bound.forget_native();
    bound.root_word(false, 1, 7);
    assert!(!bound.holds_word(false, 1, 7) && !bound.holds_table(false, 4, 0x4000));
    assert_eq!(calls(&bound.graphics), vec!["c1@0=[7]", "table4=0x4000"], "a cut still sets them again");
    bound.clear();
    assert!(!bound.holds_word(false, 1, 7));
    bound.root_word(false, 1, 7);
    assert!(bound.holds_word(false, 1, 7));
}

/// The held table is the same handle on the same parameter of the same bind
/// point, nothing else.
#[test]
fn a_held_table_is_the_same_handle_on_the_same_parameter() {
    let mut bound = Box::new(Bound::EMPTY);
    assert!(!bound.holds_table(false, 5, 0x1000));
    bound.root_table(false, 5, 0x1000);
    assert!(bound.holds_table(false, 5, 0x1000));
    assert!(!bound.holds_table(false, 5, 0x1020));
    assert!(!bound.holds_table(false, 4, 0x1000));
    assert!(!bound.holds_table(true, 5, 0x1000));
    assert!(!bound.holds_table(false, 64, 0x1000));
    // A root view or constant over the table, or a new signature, drops it.
    bound.root_view(false, 5, 0x1000, false);
    assert!(!bound.holds_table(false, 5, 0x1000));
    bound.root_table(false, 5, 0x1000);
    bound.root_word(false, 5, 7);
    assert!(!bound.holds_table(false, 5, 0x1000));
    bound.root_table(false, 5, 0x1000);
    bound.root_signature_at(false, 0x10);
    assert!(!bound.holds_table(false, 5, 0x1000));
}

/// Vertex-buffer binds mark exactly their slots, from one view to all 32,
/// and an empty bind at the last slot marks none.
#[test]
fn vertex_binds_mark_their_slots() {
    let view = D3D12_VERTEX_BUFFER_VIEW { BufferLocation: 0x1000, SizeInBytes: 64, StrideInBytes: 16 };
    let views = [view; 32];
    for start in 0..=32u32 {
        for len in 0..=(32 - start as usize) {
            let mut bound = Box::new(Bound::EMPTY);
            bound.vertex(start, &views[..len]);
            let expected = (start as usize..start as usize + len).fold(0u32, |mask, slot| mask | 1 << slot);
            assert_eq!(bound.vertex_set_for_test(), expected, "start={start} len={len}");
        }
    }
    let mut bound = Box::new(Bound::EMPTY);
    bound.vertex(31, &views[..2]);
    assert_eq!(bound.check(), Err(CUT_VERTEX_UNTRACKED));
}

/// A table constant view's table (`pipeline/make/table_cbv_param.rs`) comes back
/// as a table call; a root view over it replaces it.
#[test]
fn a_table_argument_comes_back_as_a_table() {
    let mut bound = Box::new(Bound::EMPTY);
    bound.root_constants(true, 0, 0, &[0x40]);
    bound.root_table(true, 2, 0xABC0);
    assert_eq!(calls(&bound.compute), vec!["c0@0=[64]", "table2=0xabc0"]);
    bound.root_view(true, 2, 0x5000, false);
    assert_eq!(calls(&bound.compute), vec!["c0@0=[64]", "srv2=0x5000"]);
    bound.root_table(true, 2, 0xABC0);
    bound.root_constants(true, 2, 0, &[1]);
    assert_eq!(calls(&bound.compute), vec!["c0@0=[64]", "c2@0=[1]"]);
    bound.root_table(true, 64, 0xABC0);
    assert_eq!(bound.check(), Err(CUT_ROOT_UNTRACKED));
}

/// A new root signature drops the arguments; the same one keeps them.
#[test]
fn a_new_root_signature_starts_with_no_arguments() {
    let (first, second) = (0x1000, 0x2000);
    let mut bound = Box::new(Bound::EMPTY);
    bound.root_signature_at(false, first);
    bound.root_constants(false, 2, 0, &[5]);
    bound.root_signature_at(false, first);
    assert_eq!(calls(&bound.graphics), vec!["c2@0=[5]"]);
    bound.root_signature_at(false, second);
    assert!(calls(&bound.graphics).is_empty());
    bound.root_constants(false, 2, 0, &[6]);
    bound.clear();
    assert!(calls(&bound.graphics).is_empty(), "a list reset clears the masks");
}

/// A bind the block cannot keep, or an open query, refuses the cut by name.
#[test]
fn state_that_cannot_cross_refuses_the_cut() {
    let mut bound = Box::new(Bound::EMPTY);
    bound.root_constants(false, 64, 0, &[1]);
    assert_eq!(bound.check(), Err(CUT_ROOT_UNTRACKED));
    bound.clear();
    bound.root_constants(false, 2, 60, &[1; 5]);
    assert_eq!(bound.check(), Err(CUT_ROOT_UNTRACKED));
    bound.clear();
    bound.vertex(30, &[Default::default(); 3]);
    assert_eq!(bound.check(), Err(CUT_VERTEX_UNTRACKED));
    bound.clear();
    bound.viewports(&[Default::default(); 17]);
    assert_eq!(bound.check(), Err(CUT_VIEWPORT_UNTRACKED));
    bound.clear();
    bound.begin_query();
    assert_eq!(bound.check(), Err(CUT_QUERY_OPEN));
    bound.end_query();
    assert!(bound.check().is_ok());
    bound.end_query();
    assert!(bound.check().is_ok(), "an end without a begin does not underflow");
}

/// An open query on a live list: the late wait faults the list with the
/// named refusal, and nothing was cut.
#[test]
fn a_cut_inside_an_open_query_is_refused_on_a_live_list() {
    let device = test_device_for_cut();
    let (list, _allocator) = live_list(device);
    let console = unsafe { &mut *list };
    console.carry.get().begin_query();
    console.record_label(|sync| sync.record_write(110, 1)).unwrap();
    assert_eq!(console.cut(), Err(CUT_QUERY_OPEN));
    assert_eq!(console.part_count(), 1);
    // A list with no allocator cannot open its next part.
    console.carry.get().end_query();
    console.allocator = None;
    assert_eq!(console.cut(), Err(super::cut::CUT_ALLOCATOR));
    assert_eq!(console.part_count(), 1);
    drop_proven(list);
}

fn test_device_for_cut() -> &'static windows::Win32::Graphics::Direct3D12::ID3D12Device {
    labels::tests::registered_device()
}

/// The live stop's shape on a device: a direct list writes label A, waits
/// late on label B that a compute-queue list produces after waiting on A
/// (submitted first, as in the run), then records more and writes C. The wait
/// cuts the list; the queue gets part 0, the producer goes, then part 1.
/// Without the cut the two queues' lists wait for each other.
#[test]
fn a_cut_list_runs_against_a_producer_on_another_queue() {
    use crate::console::queue::{ComputeOrder, QueueOrder};
    use crate::fence::{FenceTimeline as _, Submit};
    use crate::frame::FrameHost;
    use crate::queue::{ComputeQueue, DirectQueue};
    use enginehook_core::point::QueueId;
    use std::sync::Arc;
    use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;
    let device = test_device_for_cut();
    let (a, b, c) = (100u8, 101u8, 102u8);
    let address = |label: u8| labels::tests::TEST_BASE + 8 * u64::from(label);

    let (list, _allocator) = live_list(device);
    let this = as_this(list);
    // Part 0: state, then the label write.
    let viewport = D3D12_VIEWPORT { Width: 64.0, Height: 32.0, MaxDepth: 1.0, ..Default::default() };
    super::dispatch::rs_set_viewports(this, 1, &viewport);
    super::dispatch::om_set_stencil_ref(this, 3);
    super::dispatch::ia_set_primitive_topology(this, 4);
    assert_eq!(super::timestamps::write_64bit_value_bottom_of_pipe_x(this, address(a), 5, 0x800, 0), S_OK);
    // The late wait on another queue's label: the cut.
    super::waits::wait_value_64(this, address(b), 7, 5, 1);
    // SAFETY: a live box.
    let console = unsafe { &*list };
    assert!(!console.faulted(), "the late wait cut the list instead of stopping");
    assert_eq!(console.part_count(), 2);
    // Part 1: more state and the next write.
    super::dispatch::om_set_stencil_ref(this, 4);
    assert_eq!(super::timestamps::write_64bit_value_bottom_of_pipe_x(this, address(c), 5, 0x800, 0), S_OK);
    assert_eq!(super::dispatch::close(this), S_OK, "the carried state closes cleanly");

    let (producer, _producer_allocator) = live_list(device);
    // SAFETY: a live box.
    let recorded = unsafe { &*producer };
    recorded.record_label(|sync| sync.record_wait(a, 5)).unwrap();
    recorded.record_label(|sync| sync.record_write(b, 5)).unwrap();

    let host = Arc::new(FrameHost::new(device, &Arc::new(DirectQueue::create(device).unwrap())).unwrap());
    let engine = Arc::clone(host.engine());
    let order = QueueOrder::new(host);
    let queue = Arc::new(ComputeQueue::create(device).unwrap());
    let compute = ComputeOrder::create(&queue, device, Arc::clone(order.clocks())).unwrap();
    // The lists hold bind state and labels only: neither is executed, and the
    // labels still go through the queues in order.
    let submit = |queue: QueueId, list: *mut ConsoleList, splits: u128| {
        // SAFETY: a live box, borrowed here only.
        let lists: [&mut dyn Submitted; 1] = [unsafe { &mut *list }];
        assert_eq!(label_segments(&lists).unwrap(), splits);
        let count = lists[0].parts();
        assert!((0..count).all(|part| !lists[0].has_commands(part)));
        let batch = Batch { lists: &lists, units: Units { count, empty: (1 << count) - 1 }, handles: &[], update: 0 };
        let value = engine.submit_on(queue, &Submit::Batch(&batch), &mut |_| {}).unwrap();
        lists[0].clear_labels();
        value
    };
    let produced = submit(QueueId::Compute(0), producer, 0);
    assert!(!engine.held_text().is_empty(), "the producer waits for part 0's write");
    let consumed = submit(QueueId::Direct, list, 0b10);
    assert_eq!(engine.held_text(), "", "both went through");
    assert!(compute.wait_for_test(produced));
    engine.wait_for(consumed, 5_000).unwrap();
    assert!([a, b, c].iter().all(|&label| engine.reached(label, 5)));
    drop_proven(list);
    drop_proven(producer);
}

/// Two devices' orders in one process: a late wait is met by the queues its
/// own recording goes to, and cuts the list when only the other's ran.
#[test]
fn a_late_wait_asks_the_order_of_its_own_recording() {
    use crate::console::allocator::{create, ConsoleAllocator, Natives};
    use crate::console::queue::QueueOrder;
    use crate::fence::{FenceTimeline as _, Submit};
    use crate::frame::FrameHost;
    use crate::queue::DirectQueue;
    use enginehook_core::point::QueueId;
    use std::sync::Arc;
    let device = test_device_for_cut();
    let (written, produced) = (103u8, 104u8);
    let address = |label: u8| labels::tests::TEST_BASE + 8 * u64::from(label);
    let info = crate::device::DeviceInfo::from_device(device).unwrap();
    let memory = Arc::new(crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).unwrap());
    let orders = [(); 2].map(|()| {
        let queue = Arc::new(DirectQueue::create(device).unwrap());
        QueueOrder::new(Arc::new(FrameHost::new(device, &queue).unwrap()))
    });

    // Only the first order's queue ran the producer.
    let engine = orders[0].clocks().engine();
    let (producer, _producer_allocator) = live_list(device);
    // SAFETY: a live box.
    unsafe { &*producer }.record_label(|sync| sync.record_write(produced, 5)).unwrap();
    {
        // SAFETY: a live box, borrowed here only.
        let lists: [&mut dyn Submitted; 1] = [unsafe { &mut *producer }];
        let batch = Batch { lists: &lists, units: Units { count: 1, empty: 1 }, handles: &[], update: 0 };
        let value = engine.submit_on(QueueId::Direct, &Submit::Batch(&batch), &mut |_| {}).unwrap();
        engine.wait_for(value, 5_000).unwrap();
    }

    for (order, parts) in orders.iter().zip([1, 2]) {
        let natives = Natives::new(device, order.clocks());
        let title = create(&natives, &memory, &Arc::default(), 0).unwrap();
        // SAFETY: the box just made.
        let lease = unsafe { &*title }.lease().unwrap();
        let list = try_create(std::ptr::from_ref(device), ListKind::Direct, Some(lease.native())).unwrap();
        // SAFETY: the box just made.
        unsafe { &mut *list }.hold_allocator(lease);
        let this = as_this(list);
        assert_eq!(super::timestamps::write_64bit_value_bottom_of_pipe_x(this, address(written), 5, 0x800, 0), S_OK);
        super::waits::wait_value_64(this, address(produced), 7, 5, 1);
        // SAFETY: a live box.
        let console = unsafe { &*list };
        assert!(!console.faulted());
        assert_eq!(console.part_count(), parts);
        drop_proven(list);
        assert_eq!(object::release_boxed::<ConsoleAllocator>(title.cast_const().cast()), 0);
    }
    drop_proven(producer);
}

/// The slots read the held state before a bind
/// replaces it: the held pipeline and signature answer a repeat, a cleared
/// block holds neither, and a pipeline object's first bind is reported once.
#[test]
fn held_pipeline_and_signature_answer_repeats_and_first_bind_is_once() {
    use crate::pipeline::variant::masked_tests::{masked_parts, plan};
    use crate::pipeline::{Pipeline, PipelineObject, RootSignatureObject, ShaderBytecode, ShaderContainer, ShaderStage};
    let device = super::tests::test_device();
    let (root, index, vs, _ps, plain) = masked_parts(&device);
    let stages = [
        ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &plain, container: ShaderContainer::HostDxil },
    ];
    let object = PipelineObject::new(Pipeline::create_graphics(&device, &plan(&root, &stages, 1)).expect("pipeline"));
    let signature = RootSignatureObject::new(
        crate::pipeline::RootSignature::borrowed(root.raw()),
        index,
        crate::pipeline::NO_WORDS_PARAM,
        crate::pipeline::TableCbvParams::EMPTY,
    );
    let mut bound = Box::new(Bound::EMPTY);
    assert!(!bound.holds_pipeline(object.host()));
    bound.pipeline(object.host());
    assert!(bound.holds_pipeline(object.host()));
    assert!(!bound.holds_signature(false, &signature));
    bound.root_signature(false, &signature);
    assert!(bound.holds_signature(false, &signature));
    assert!(!bound.holds_signature(true, &signature), "the compute bind point is separate");
    bound.clear();
    assert!(!bound.holds_pipeline(object.host()));
    assert!(!bound.holds_signature(false, &signature));
    assert!(object.first_bind());
    assert!(!object.first_bind());
}
