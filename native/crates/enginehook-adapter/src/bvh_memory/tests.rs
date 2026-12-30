//! The node book (alloc/free on a fake backend) and the site rows (digests,
//! call targets, the real title image when it is present).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::plan::{AccelKind, Dst, Plan, Published};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Backend, QueueUse, ResourceBook};
use enginehook_seam::sitetable::SiteTable;

use super::install::{LOOP_SITES, NODE_SITES, SCENE_SITES, STRUCTURE_SITES, WRITER_SITES};
use super::instances::{LIST_COUNT, List};
use super::scene::{Layout, SCENE_RECORDS, addresses, stale};
use super::*;

/// Hands out 64 KiB-spaced GPU VAs and records the plans it was given.
#[derive(Default)]
struct Fake {
    next: AtomicU64,
    plans: Mutex<Vec<Plan>>,
    destroyed: Mutex<Vec<u64>>,
    /// The CPU mapping `(address, bytes)` the next created object publishes.
    map_next: Mutex<Option<(usize, u64)>>,
    /// `host -> mapped bytes` of the objects created with a mapping.
    mapped: Mutex<Vec<(u64, u64)>>,
}

impl Backend for Fake {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }

    fn create(&self, plan: &Plan) -> Result<(u64, Published), Refusal> {
        self.plans.lock().unwrap().push(*plan);
        let va = 0x1_0000_0000 + 0x1_0000 * self.next.fetch_add(1, Ordering::SeqCst);
        let mapped = match self.map_next.lock().unwrap().take() {
            Some((at, bytes)) => {
                self.mapped.lock().unwrap().push((va, bytes));
                at
            }
            None => 0,
        };
        // The object pointer is not its GPU address (a lookup tells them apart).
        Ok((va, Published { resource: va as usize + 8, gpu_va: va, mapped }))
    }

    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Err(Refusal::new("fake-no-upload"))
    }

    fn load(&self, _: &u64, _: &Plan, _: &enginehook_core::resources::Load) -> Result<enginehook_core::resources::Proof, Refusal> {
        Err(Refusal::new("fake-no-load"))
    }

    fn completed(&self) -> enginehook_core::resources::Proof {
        enginehook_core::resources::Proof::copy(u64::MAX)
    }

    fn queue_issued(&self) -> QueueUse {
        QueueUse::NONE
    }

    fn queue_completed(&self) -> QueueUse {
        QueueUse([u64::MAX; enginehook_core::resources::QUEUE_CLOCKS])
    }

    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }

    fn measure(&self, host: &u64, _: &Plan) -> enginehook_core::resources::Measure {
        let bytes = self.mapped.lock().unwrap().iter().rfind(|(va, _)| va == host).map_or(0, |(_, bytes)| *bytes);
        enginehook_core::resources::Measure { bytes, mapped_len: bytes, gpu_len: bytes }
    }

    fn destroy(&self, hosts: Vec<u64>) {
        self.destroyed.lock().unwrap().extend(hosts);
    }
}

#[test]
fn a_node_is_one_acceleration_plan_of_the_asked_size_and_its_free_retires_it() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let base = alloc(&book, &nodes, Node::ArenaBase, ARENA_BASE_BYTES).unwrap();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x4000).unwrap();
    assert_ne!(base, tlas);
    assert_eq!(nodes.len(), 2);
    let plans = book.backend().plans.lock().unwrap().clone();
    assert!(matches!(plans[0], Plan::Acceleration(p) if p.kind == AccelKind::BottomLevel && p.size == 256));
    assert!(matches!(plans[1], Plan::Acceleration(p) if p.kind == AccelKind::TopLevel && p.size == 0x4000));
    free(&book, &nodes, tlas).unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(book.collect(), 1);
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![tlas]);
}

#[test]
fn a_zero_size_an_unknown_free_and_a_double_free_refuse_by_name() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    assert_eq!(alloc(&book, &nodes, Node::BottomLevel, 0), Err(ZERO_SIZE));
    assert!(book.backend().plans.lock().unwrap().is_empty(), "nothing booked");
    let va = alloc(&book, &nodes, Node::BottomLevel, 0x100).unwrap();
    assert_eq!(free(&book, &nodes, va + 0x100), Err(UNKNOWN_NODE));
    free(&book, &nodes, va).unwrap();
    assert_eq!(free(&book, &nodes, va), Err(UNKNOWN_NODE));
}

#[test]
fn a_republished_address_rolls_the_new_entry_back() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let va = alloc(&book, &nodes, Node::BottomLevel, 0x1000).unwrap();
    // The fake hands out a fresh VA each time: force a collision through
    // the index itself.
    let next = 0x1_0000_0000 + 0x1_0000;
    nodes.insert(next, enginehook_core::resources::Key { index: 99, generation: 1 }, Node::BottomLevel, 0x1000).unwrap();
    assert_eq!(alloc(&book, &nodes, Node::TopLevel, 0x1000), Err(PUBLISHED_TWICE));
    assert_eq!(book.collect(), 1, "the colliding entry retired");
    assert_ne!(va, next);
}

#[test]
fn a_rehydrated_destination_reads_its_booked_bytes_until_its_free() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2300).unwrap();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    assert_eq!(bottom_level_bytes(&book, &nodes, blas), Ok(0x2300));
    // Another kind, an unpublished address: named, nothing created.
    assert_eq!(bottom_level_bytes(&book, &nodes, tlas), Err(NOT_BOTTOM));
    assert_eq!(bottom_level_bytes(&book, &nodes, blas + 0x100), Err(UNKNOWN_NODE));
    assert_eq!(book.backend().plans.lock().unwrap().len(), 2);
    // The title's free retires it; it is unknown afterwards.
    free(&book, &nodes, blas).unwrap();
    assert_eq!(bottom_level_bytes(&book, &nodes, blas), Err(UNKNOWN_NODE));
    assert_eq!(book.collect(), 1);
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![blas]);
}

/// An empty list written and not built holds nothing back.
#[test]
fn an_empty_list_holds_no_freed_node() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    write(&nodes, 0x9000, &[]);
    free(&book, &nodes, blas).unwrap();
    assert_eq!((nodes.held(), book.collect()), (0, 1));
}

#[test]
fn a_streamed_structure_keeps_its_prebuild_answer_until_its_free() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2300).unwrap();
    assert_eq!(nodes.answer(blas), None);
    let answer = Answer { needs: Needs { result: 0x2280, scratch: 0x700 }, question: 7 };
    nodes.sized(blas, answer);
    assert_eq!(nodes.answer(blas), Some(answer));
    free(&book, &nodes, blas).unwrap();
    assert_eq!((nodes.answer(blas), book.collect()), (None, 1));
    // The address again: another structure, no answer.
    book.backend().next.fetch_sub(1, Ordering::SeqCst);
    assert_eq!(alloc(&book, &nodes, Node::BottomLevel, 0x100), Ok(blas));
    assert_eq!(nodes.answer(blas), None);
}

/// The title's records as the site row places them.
pub(super) const LIST: instances::Layout = instances::Layout {
    sources: 0,
    entries: 0x10,
    entries_mask: 0x3ff_ffff,
    select: 0x18,
    stride: 0x60,
    member: 0x48,
    member_shift: 24,
    member_bits: 35,
    address: 0x50,
    written: 0x30,
    descs: 0x38,
    result: 0,
    scratch: 8,
};

/// The prebuild's answer in every record of these tests.
const NEEDS: Needs = Needs { result: 0x1000, scratch: 0x200 };

/// What the title's writer reads and answers for the structure of bit 1.
struct TitleList {
    sources: Vec<[u64; 12]>,
    request: [u64; 6],
    record: [u64; 8],
    rows: Vec<[u8; instance_rows::ROW]>,
    named: Vec<u64>,
}

impl TitleList {
    /// One kept source per address of `names`, each followed by one the
    /// title drops: it names `dropped` in another structure (bit 0), with the
    /// instance flags above the 35 tested bits set.
    fn new(descs: u64, names: &[u64], dropped: u64) -> Self {
        let source = |member: u64, address: u64| {
            let mut source = [0u64; 12];
            source[9] = 0x1f << 59 | member << 24 | 0xff_ffff;
            source[10] = address;
            source
        };
        let sources: Vec<_> = names.iter().flat_map(|&name| [source(0b11, name), source(0b01, dropped)]).collect();
        let request = [0, 0, 0x1400_0000 | sources.len() as u64, 0b10, 0, 0];
        let mut record = [0u64; 8];
        record[0] = NEEDS.result;
        record[1] = NEEDS.scratch;
        record[6] = names.len() as u64;
        record[7] = descs;
        Self { sources, request, record, rows: Vec::new(), named: Vec::new() }
    }

    fn read(&mut self) -> Result<List<'_>, Refusal> {
        self.request[0] = if self.sources.is_empty() { 0 } else { self.sources.as_ptr() as u64 };
        self.rows.resize(self.sources.len(), [0; instance_rows::ROW]);
        // SAFETY: the records above, laid out as `LIST`, and a row for each source.
        unsafe {
            instance_rows::write(self.request.as_ptr().cast(), self.rows.as_mut_ptr().cast(), &LIST, &mut self.named)?;
            List::read(self.record.as_ptr().cast(), &LIST, &self.named)
        }
    }
}

/// The title writes the list `names` at `descs`.
pub(super) fn write(nodes: &Nodes, descs: u64, names: &[u64]) {
    let mut list = TitleList::new(descs, names, 0);
    instances_written(nodes, &list.read().unwrap()).unwrap();
}

/// An instance buffer of `count` descriptors.
fn ring(book: &ResourceBook<Fake>, count: u64) -> u64 {
    unmapped(book, count * INSTANCE_BYTES)
}

/// The title writes the list `names` at `descs` and builds `tlas` from it.
fn build(book: &ResourceBook<Fake>, nodes: &Nodes, tlas: u64, descs: u64, names: &[u64]) {
    write(nodes, descs, names);
    top_level_built(book, nodes, tlas, descs, names.len() as u32).unwrap();
}

/// A booked buffer of `bytes` with no CPU mapping: nothing here can read it.
fn unmapped(book: &ResourceBook<Fake>, bytes: u64) -> u64 {
    *book.backend().map_next.lock().unwrap() = Some((0, bytes));
    book.create(Plan::Acceleration(enginehook_contract::plan::AccelPlan { kind: AccelKind::BottomLevel, size: 64 })).unwrap().1.gpu_va
}

#[test]
fn a_list_is_the_sources_the_title_kept_for_the_structure_it_wrote() {
    let mut list = TitleList::new(0x9000, &[0x10, 0x20, 0x30], 0x77);
    let read = list.read().unwrap();
    assert_eq!((read.descs, read.count, read.needs), (0x9000, 3, NEEDS));
    assert_eq!(read.addresses, [0x10, 0x20, 0x30]);
    // The last tested bit, and the first past it (an instance flag).
    let mut list = TitleList::new(0x9000, &[0x10], 0x77);
    list.request[3] = 1 << 34;
    list.sources[1][9] = 1 << 58;
    assert_eq!(list.read().unwrap().addresses, [0x77]);
    list.request[3] = 1 << 35;
    list.sources[1][9] = 1 << 59;
    list.record[6] = 0;
    assert!(list.read().unwrap().addresses.is_empty());
    assert!(TitleList::new(0, &[], 0).read().unwrap().addresses.is_empty());
}

#[test]
fn a_layout_with_a_field_past_its_record_is_not_sound() {
    assert!(LIST.is_sound());
    assert!(!instances::Layout { address: 0x59, ..LIST }.is_sound());
    assert!(!instances::Layout { member: 0x59, ..LIST }.is_sound());
    assert!(!instances::Layout { stride: 7, ..LIST }.is_sound());
    assert!(!instances::Layout { member_bits: 0, ..LIST }.is_sound());
    assert!(!instances::Layout { member_bits: 41, ..LIST }.is_sound());
}

/// The list is written, then a node is freed, then the list is built: nothing
/// searched the list for that node, so it waits for the next content.
#[test]
fn a_node_freed_between_a_list_and_its_build_waits_for_the_next_content() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let descs = ring(&book, 1);
    // Also when no structure was ever built: the list alone may name it.
    write(&nodes, descs, &[blas]);
    free(&book, &nodes, blas).unwrap();
    assert_eq!((nodes.held(), book.collect()), (1, 0));
    top_level_built(&book, &nodes, tlas, descs, 1).unwrap();
    assert_eq!((nodes.held(), book.collect()), (1, 0));
    assert_eq!(nodes.content(tlas), Some(Content::Instances(1)), "as old as its list");
    build(&book, &nodes, tlas, descs, &[0]);
    assert_eq!((nodes.held(), book.collect()), (0, 1));
}

/// The title writes every list of a frame, then builds them all.
#[test]
fn a_node_one_list_of_a_frame_names_waits_although_the_others_do_not() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let tops = [(); 3].map(|()| alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap());
    let rings = [(); 3].map(|()| ring(&book, 1));
    let frame = |names: [u64; 3]| {
        for (descs, name) in rings.into_iter().zip(names) {
            write(&nodes, descs, &[name]);
        }
        for (tlas, descs) in tops.into_iter().zip(rings) {
            top_level_built(&book, &nodes, tlas, descs, 1).unwrap();
        }
    };
    frame([blas; 3]);
    free(&book, &nodes, blas).unwrap();
    for named in 0..3 {
        let mut names = [0; 3];
        names[named] = blas;
        frame(names);
        assert_eq!((nodes.held(), book.collect()), (1, 0), "list {named} names it");
    }
    frame([0; 3]);
    assert_eq!((nodes.held(), book.collect()), (0, 1));
}

#[test]
fn a_top_level_build_past_its_node_or_its_instance_buffer_is_refused() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let ring = [unmapped(&book, 4 * INSTANCE_BYTES), unmapped(&book, 4 * INSTANCE_BYTES)];
    let mut list = TitleList::new(ring[0], &[0; 4], 0);
    list.record[0] = 0x1001;
    instances_written(&nodes, &list.read().unwrap()).unwrap();
    assert_eq!(top_level_built(&book, &nodes, tlas, ring[0], 4), Err(TOP_CAPACITY));
    // The kept range of a buffer decides as the lookup did: twice each.
    for _ in 0..2 {
        for descs in ring {
            build(&book, &nodes, tlas, descs, &[0; 4]);
            assert_eq!(top_level_built(&book, &nodes, tlas, descs, 5), Err(INSTANCES_RANGE));
            assert_eq!(top_level_built(&book, &nodes, tlas, descs + INSTANCE_BYTES, 4), Err(INSTANCES_RANGE));
        }
    }
    assert_eq!(nodes.bytes(tlas), Some(0x1000));
    assert_eq!(nodes.bytes(tlas + 0x100), None);
}

/// The kept range of an instance buffer ends with the buffer: its address may
/// be a shorter one's.
#[test]
fn a_kept_instance_range_ends_with_its_buffer() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let descs = ring(&book, 4);
    build(&book, &nodes, tlas, descs, &[0; 4]);
    let kept = covering(&book, descs, 4 * INSTANCE_BYTES).unwrap();
    assert!(kept.is_live(&book) && kept.holds(descs, 4 * INSTANCE_BYTES) && !kept.holds(descs + 1, 4 * INSTANCE_BYTES));
    let mut key = None;
    book.gpu_hits(descs, |_, view| key = Some(view.key));
    book.release(key.unwrap(), QueueUse::NONE).unwrap();
    assert!(!kept.is_live(&book), "released, not destroyed yet");
    assert_eq!(book.collect(), 1);
    // The address goes to a buffer of two descriptors.
    book.backend().next.fetch_sub(1, Ordering::SeqCst);
    assert_eq!(ring(&book, 2), descs);
    assert!(!kept.is_live(&book));
    write(&nodes, descs, &[0; 4]);
    assert_eq!(top_level_built(&book, &nodes, tlas, descs, 4), Err(INSTANCES_RANGE));
    build(&book, &nodes, tlas, descs, &[0; 2]);
}

#[test]
fn a_top_level_structure_holds_a_freed_bottom_level_until_its_newer_content() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let other = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let slots = [ring(&book, 2), ring(&book, 2)];
    build(&book, &nodes, tlas, slots[0], &[other, blas]);
    // The title frees the node while the structure on the GPU names it.
    free(&book, &nodes, blas).unwrap();
    assert_eq!(nodes.held(), 1);
    assert_eq!(bottom_level_bytes(&book, &nodes, blas), Err(UNKNOWN_NODE), "freed for the title");
    assert_eq!(free(&book, &nodes, blas), Err(UNKNOWN_NODE));
    assert_eq!(book.collect(), 0, "the buffer outlives the structure that names it");
    // A build recorded after the free still names it: the wait restarts.
    build(&book, &nodes, tlas, slots[1], &[other, blas + 0x100]);
    assert_eq!((nodes.held(), book.collect()), (1, 0));
    // The next content does not: the structure that named it is replaced.
    build(&book, &nodes, tlas, slots[0], &[other, 0]);
    assert_eq!(nodes.held(), 0);
    assert_eq!(book.collect(), 1);
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![blas]);
}

#[test]
fn a_freed_bottom_level_waits_for_every_top_level_structure_or_its_free() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let first = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let second = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let unbuilt = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let slot = ring(&book, 1);
    build(&book, &nodes, first, slot, &[0]);
    build(&book, &nodes, second, slot, &[0]);
    free(&book, &nodes, blas).unwrap();
    let clean = ring(&book, 1);
    build(&book, &nodes, first, clean, &[0]);
    assert_eq!((nodes.held(), book.collect()), (1, 0), "the second structure is older than the free");
    // The second structure is freed, not rebuilt: nothing older remains (a
    // node never built has no content).
    free(&book, &nodes, second).unwrap();
    assert_eq!(nodes.held(), 0);
    assert_eq!(book.collect(), 2);
    let mut destroyed = book.backend().destroyed.lock().unwrap().clone();
    destroyed.sort_unstable();
    assert_eq!(destroyed, vec![blas, second]);
    let _ = unbuilt;
}

#[test]
fn a_free_with_no_top_level_content_retires_at_once_and_the_arena_base_waits_like_a_node() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let base = alloc(&book, &nodes, Node::ArenaBase, ARENA_BASE_BYTES).unwrap();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    free(&book, &nodes, blas).unwrap();
    assert_eq!((nodes.held(), book.collect()), (0, 1));
    let slot = ring(&book, 1);
    build(&book, &nodes, tlas, slot, &[0]);
    free(&book, &nodes, base).unwrap();
    assert_eq!((nodes.held(), book.collect()), (1, 0));
    free(&book, &nodes, tlas).unwrap();
    assert_eq!((nodes.held(), book.collect()), (0, 2));
}

/// What the title's compaction does to each of its structures: a build into a
/// range of the full size, a compacting copy into a smaller one, the free of
/// the first some frames later. The first range is no one's until every
/// top-level structure that named it was built again, and the bytes waiting
/// are counted.
#[test]
fn a_compacted_structures_first_range_waits_for_the_structures_that_name_it() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let near = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let far = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let full = alloc(&book, &nodes, Node::BottomLevel, 0x4000).unwrap();
    let slots = [ring(&book, 1), ring(&book, 1)];
    build(&book, &nodes, near, slots[0], &[full]);
    build(&book, &nodes, far, slots[0], &[full]);
    let small = alloc(&book, &nodes, Node::BottomLevel, 0x1800).unwrap();
    structure_copied(&book, &nodes, small, full).unwrap();
    free(&book, &nodes, full).unwrap();
    let waiting = |count, bytes| enginehook_d3d12::machine::memory::memory_detail::Waiting { count, bytes, peak: 0x4000 };
    assert_eq!((nodes.waiting(), book.collect()), (waiting(1, 0x4000), 0));
    build(&book, &nodes, near, slots[1], &[small]);
    assert_eq!((nodes.waiting(), book.collect()), (waiting(1, 0x4000), 0), "the far one still names it");
    build(&book, &nodes, far, slots[1], &[small]);
    assert_eq!((nodes.waiting(), book.collect()), (waiting(0, 0), 1));
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![full]);
    // An update of the compacted structure in place asks its own size.
    assert_eq!(nodes.bytes(small), Some(0x1800));
}

/// The failure: a scene went empty, the title stopped building its structure,
/// and the structure kept naming what the title then freed.
#[test]
fn an_empty_scene_is_built_once_more_and_its_structure_then_holds_no_freed_node() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let proxies = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let near = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    // Never built: undefined memory a ray could reach.
    assert!(stale(&nodes, [proxies]));
    // No node allocated yet (address 0), or no structures at all.
    assert!(!stale(&nodes, [0]) && !stale(&nodes, []));
    let slot = ring(&book, 1);
    build(&book, &nodes, proxies, slot, &[0]);
    build(&book, &nodes, near, slot, &[0]);
    assert_eq!(nodes.content(proxies), Some(Content::Instances(1)));
    // The scene is empty now, and the title frees what it named.
    free(&book, &nodes, blas).unwrap();
    let clean = ring(&book, 1);
    build(&book, &nodes, near, clean, &[0]);
    assert_eq!((nodes.held(), book.collect()), (1, 0), "the empty scene's structure still names it");
    assert!(stale(&nodes, [proxies]), "so the empty scene is built");
    assert_eq!(top_level_built(&book, &nodes, proxies, clean, 0), Err(INSTANCES_UNWRITTEN));
    // Two empty lists at one address are two builds.
    write(&nodes, clean, &[]);
    write(&nodes, clean, &[]);
    assert_eq!(top_level_built(&book, &nodes, proxies, clean, 0), Ok(NEEDS.scratch));
    assert_eq!(top_level_built(&book, &nodes, proxies, clean, 0), Ok(NEEDS.scratch));
    assert_eq!((nodes.held(), book.collect()), (0, 1));
    assert!(!stale(&nodes, [proxies]), "once");
    // A structure of no instances names nothing: it holds no later free.
    let later = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    free(&book, &nodes, later).unwrap();
    build(&book, &nodes, near, clean, &[0]);
    assert_eq!((nodes.held(), book.collect()), (0, 1));
}

#[test]
fn a_scenes_structures_are_read_where_the_site_row_places_them() {
    let layout = Layout { count: 0x10c, records: 0x18, stride: 0x70, node: 0x18, entities: [0x9c, 0xac] };
    let mut records = [0u64; 3 * 14];
    for (i, va) in [0x10_0000u64, 0, 0x30_0000].into_iter().enumerate() {
        records[i * 14 + 3] = va;
    }
    let mut scene = [0u64; 0x460 / 8];
    let read = |scene: &[u64]| {
        // SAFETY: the scene and its records above, laid out as `layout`.
        unsafe { addresses(scene.as_ptr().cast(), layout) }.map(|all| all.collect::<Vec<_>>())
    };
    assert_eq!(read(&scene), Ok(vec![]));
    scene[0x108 / 8] = 3 << 32;
    assert_eq!(read(&scene), Err(SCENE_RECORDS));
    scene[0x18 / 8] = records.as_ptr() as u64;
    assert_eq!(read(&scene), Ok(vec![0x10_0000, 0, 0x30_0000]));
}

#[test]
fn a_copy_gives_a_top_level_destination_its_sources_content() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let source = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let dest = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let slot = ring(&book, 1);
    build(&book, &nodes, source, slot, &[0]);
    free(&book, &nodes, blas).unwrap();
    // The destination now holds content older than the free.
    structure_copied(&book, &nodes, dest, source).unwrap();
    let clean = ring(&book, 1);
    build(&book, &nodes, source, clean, &[0]);
    assert_eq!((nodes.held(), book.collect()), (1, 0), "the copy still names it");
    build(&book, &nodes, dest, clean, &[0]);
    assert_eq!((nodes.held(), book.collect()), (0, 1));
    // Bottom-level copies are none of this index's.
    structure_copied(&book, &nodes, 0x7000_0000, 0x7100_0000).unwrap();
    assert_eq!(structure_copied(&book, &nodes, dest, 0x7100_0000), Err(COPY_LEVELS));
    assert_eq!(structure_copied(&book, &nodes, 0x7000_0000, source), Err(COPY_LEVELS));
    assert_eq!(structure_copied(&book, &nodes, dest + 0x100, source), Err(TOP_OFFSET));
}

/// Diagnostics build: the node's own entry says how far its first build is.
#[cfg(feature = "diagnostics")]
#[test]
fn a_top_level_nodes_first_build_is_told_from_its_entry() {
    use enginehook_d3d12::measure::first_trace::{FRAMES, FirstBuild, Sent, Structures};
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    let at = Sent { queue: 0, value: 1, frame: 3 };
    assert_eq!((nodes.first_build(blas), nodes.first_build(tlas)), (None, Some(FirstBuild::NotRecorded)));
    assert!(nodes.traced(tlas, Default::default(), at), "before the build: named");
    build(&book, &nodes, tlas, ring(&book, 1), &[blas]);
    assert_eq!(nodes.first_build(tlas), Some(FirstBuild::Recorded));
    assert!(nodes.built(tlas, at) && !nodes.built(tlas, at), "one first build");
    assert_eq!(nodes.first_build(tlas), Some(FirstBuild::Submitted));
    assert!(!nodes.traced(tlas, Default::default(), at));
    assert_eq!((nodes.ended(3).0.len(), nodes.ended(3).1), (0, true));
    let (ended, open) = nodes.ended(3 + FRAMES);
    assert_eq!((ended.len(), ended[0].0, open), (1, tlas, false));
    free(&book, &nodes, tlas).unwrap();
    assert_eq!(nodes.first_build(tlas), None);
    let again = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    assert_eq!((nodes.first_build(again), nodes.ended(0).1), (Some(FirstBuild::NotRecorded), true));
}

#[test]
fn a_top_level_build_outside_a_node_or_of_no_written_list_refuses_by_name() {
    let book = ResourceBook::new(Fake::default());
    let nodes = Nodes::new();
    let blas = alloc(&book, &nodes, Node::BottomLevel, 0x2000).unwrap();
    let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
    assert_eq!(top_level_built(&book, &nodes, blas, 0, 0), Err(TOP_NOT_A_NODE));
    assert_eq!(top_level_built(&book, &nodes, tlas + 0x100, 0, 0), Err(TOP_OFFSET));
    let descs = ring(&book, 2);
    let built = |descs, count| top_level_built(&book, &nodes, tlas, descs, count);
    assert_eq!(built(descs, 1), Err(INSTANCES_UNWRITTEN), "never written");
    write(&nodes, descs, &[0]);
    assert_eq!(built(descs, 2), Err(INSTANCES_UNWRITTEN), "another count");
    assert_eq!(built(descs + INSTANCE_BYTES, 1), Err(INSTANCES_UNWRITTEN), "another address");
    assert_eq!(built(0xdead_0000, 1), Err(INSTANCES_RANGE));
    assert_eq!(built(descs, 1), Ok(NEEDS.scratch));
    assert_eq!(built(descs, 1), Err(INSTANCES_UNWRITTEN), "one build a list");
    // A record that does not count the descriptors written.
    free(&book, &nodes, blas).unwrap();
    let mut list = TitleList::new(descs, &[0, 0], blas);
    list.record[6] = 1;
    assert_eq!(list.read().err(), Some(LIST_COUNT));
    assert_eq!((nodes.held(), book.collect()), (1, 0), "a refused list retires nothing");
    // A source the title dropped names the node: the list does not.
    list.record[6] = 2;
    instances_written(&nodes, &list.read().unwrap()).unwrap();
    assert_eq!(built(descs, 2), Ok(NEEDS.scratch));
    assert_eq!((nodes.held(), book.collect()), (0, 1));
}

/// The scan names exactly the held nodes the reference model names (the
/// last held start at or below an address, and the address inside its
/// bytes): a build retires the others at once. Addresses at, inside and
/// just past each node, in the gaps, below all and above all.
#[test]
fn the_instance_scan_names_the_held_nodes_the_reference_model_names() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let (mut kept, mut retired) = (0, 0);
    for round in 0..8 {
        let book = ResourceBook::new(Fake::default());
        let nodes = Nodes::new();
        let blases: Vec<(u64, u64)> = (0..24)
            .map(|i| {
                let size = 0x100 * (1 + (i as u64 * 7 + round) % 0x40);
                (alloc(&book, &nodes, Node::BottomLevel, size).unwrap(), size)
            })
            .collect();
        let tlas = alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap();
        let slot = ring(&book, 1);
        build(&book, &nodes, tlas, slot, &[0]);
        for &(va, _) in &blases {
            free(&book, &nodes, va).unwrap();
        }
        assert_eq!(nodes.held(), blases.len());
        let count = 1 + (next() % 2000) as usize;
        let mut names = Vec::with_capacity(count);
        for _ in 0..count {
            let (va, size) = blases[(next() % blases.len() as u64) as usize];
            let address = match next() % 8 {
                0 => va,
                1 => va + size - 1,
                2 => va + size,
                3 => va - 1,
                4 => va + next() % size,
                5 => 0,
                6 => u64::MAX,
                _ => va + size + next() % 0x1_0000,
            };
            // Later rounds name fewer nodes, so some retire.
            if round == 0 || next() % (round + 1) == 0 {
                names.push(address);
            }
        }
        let named = |va: u64, size: u64| names.iter().any(|&a| a >= va && a - va < size);
        let mut want: Vec<u64> = blases.iter().filter(|&&(va, size)| !named(va, size)).map(|&(va, _)| va).collect();
        if names.is_empty() {
            names.push(0);
        }
        let descs = ring(&book, names.len() as u64);
        build(&book, &nodes, tlas, descs, &names);
        assert_eq!(nodes.held(), blases.len() - want.len(), "round {round}");
        assert_eq!(book.collect(), want.len());
        let mut destroyed = book.backend().destroyed.lock().unwrap().clone();
        destroyed.sort_unstable();
        want.sort_unstable();
        assert_eq!(destroyed, want, "round {round}");
        kept += blases.len() - want.len();
        retired += want.len();
    }
    assert!(kept > 0 && retired > 0, "both outcomes were exercised: {kept} kept, {retired} retired");
}

#[test]
fn node_names_round_trip() {
    for node in [Node::ArenaBase, Node::TopLevel, Node::BottomLevel] {
        assert_eq!(Node::from_name(node.name()), Some(node));
    }
    assert_eq!(Node::from_name("other"), None);
}

const ROWS: &str = include_str!("../../sites/bvh-memory.toml");

#[test]
fn the_rows_parse_and_name_the_engine_functions_the_contract_lists() {
    let table = SiteTable::parse(ROWS).unwrap();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), NODE_SITES + STRUCTURE_SITES + SCENE_SITES + WRITER_SITES + LOOP_SITES + 1);
    for row in &table.sites {
        assert_eq!(row.blake3, blake3::hash(&row.bytes).to_hex().to_string(), "{}", row.name);
        let form = row.fields.get("form").and_then(|f| f.as_str()).unwrap();
        if form == "free-entry" {
            // The function's own first bytes (`push rsi; sub rsp, 20h`).
            assert_eq!((row.rva.unwrap(), row.bytes.as_slice()), (0xbf_afb0, [0x56, 0x48, 0x83, 0xec, 0x20].as_slice()));
            continue;
        }
        if form.starts_with("instance-loop") {
            continue; // `tests/rows.rs`
        }
        let disp = i32::from_le_bytes(row.bytes[1..5].try_into().unwrap());
        let target = (row.rva.unwrap() as i64 + 5 + i64::from(disp)) as u64;
        match form {
            "node-alloc-call" => assert_eq!(target, 0x56abf90, "{}", row.name),
            // the thunk of the node-alloc core
            "structure-alloc-call" => assert_eq!(target, 0x75230, "{}", row.name),
            // the title's scene test
            "scene-build-call" => assert_eq!(target, 0x4fd8590, "{}", row.name),
            "instance-writer-call" => {
                assert_eq!(target, 0x4ee1860, "{}", row.name);
                let field = |key: &str| row.fields.get(key).and_then(|f| f.as_int()).unwrap() as usize;
                let placed = instances::Layout {
                    sources: field("sources_at"),
                    entries: field("entries_at"),
                    entries_mask: field("entries_mask") as u32,
                    select: field("select_at"),
                    stride: field("source_stride"),
                    member: field("source_member_at"),
                    member_shift: field("source_member_shift") as u32,
                    member_bits: field("source_member_bits") as u32,
                    address: field("source_address_at"),
                    written: field("record_count_at"),
                    descs: field("record_descs_at"),
                    result: field("record_result_at"),
                    scratch: field("record_scratch_at"),
                };
                assert_eq!(placed, LIST, "the layout these tests use");
            }
            other => panic!("unexpected form {other}"),
        }
    }
}

// The real-image check is `tests/site_audit.rs` (every table, `audit_all`).
