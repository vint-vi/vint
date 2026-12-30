//! The hold over the real allocator (software device): the address of a freed
//! structure is no other structure's until no top-level structure can name it
//! and every queue has passed.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

use enginehook_contract::plan::{AccelKind, AccelPlan, Dst, Plan, Published};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Backend, Load, Measure, Proof, QUEUE_CLOCKS, QueueUse, ResourceBook};
use enginehook_d3d12::acceleration::Acceleration;
use enginehook_d3d12::device::DeviceInfo;
use enginehook_d3d12::resource::alloc::Allocator;

use super::tests::write;
use super::*;

/// Structures from the product's allocator, and queues the test moves.
struct Store {
    memory: Arc<Allocator>,
    info: DeviceInfo,
    /// The value of the newest submission, and the newest one finished on
    /// every queue but the last, which `slow` holds back.
    issued: AtomicU64,
    done: AtomicU64,
    slow: AtomicU64,
}

impl Backend for Store {
    type Host = Acceleration;

    fn create_view(&self, _: &Acceleration, _: &Plan, _: u64) -> Result<(Acceleration, Published), Refusal> {
        Err(Refusal::new("store-view"))
    }

    fn create(&self, plan: &Plan) -> Result<(Acceleration, Published), Refusal> {
        let Plan::Acceleration(plan) = plan else { return Err(Refusal::new("store-plan")) };
        let made = Acceleration::create_destination(&self.memory, &self.info, plan.size, Default::default()).expect("the structure");
        let gpu_va = made.gpu_va();
        // Distinct per structure, as the book's index wants it.
        Ok((made, Published { resource: gpu_va as usize | 1, gpu_va, mapped: 0 }))
    }

    fn upload(&self, _: &Acceleration, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Err(Refusal::new("store-upload"))
    }

    fn load(&self, _: &Acceleration, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Err(Refusal::new("store-load"))
    }

    fn completed(&self) -> Proof {
        Proof::copy(u64::MAX)
    }

    /// As the console queues answer: the value of the next submission.
    fn queue_issued(&self) -> QueueUse {
        QueueUse([self.issued.load(SeqCst) + 1; QUEUE_CLOCKS])
    }

    fn queue_completed(&self) -> QueueUse {
        let mut done = [self.done.load(SeqCst); QUEUE_CLOCKS];
        done[QUEUE_CLOCKS - 1] = self.slow.load(SeqCst);
        QueueUse(done)
    }

    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }

    fn measure(&self, host: &Acceleration, _: &Plan) -> Measure {
        Measure { bytes: host.size(), mapped_len: 0, gpu_len: host.size() }
    }

    fn destroy(&self, hosts: Vec<Acceleration>) {
        drop(hosts);
    }
}

#[test]
fn a_freed_range_is_no_other_structures_until_nothing_names_it_and_every_queue_passed() {
    const BYTES: u64 = 0x4_0000;
    let device = enginehook_contract::test_card::warp().device();
    let info = DeviceInfo::from_device(&device).expect("the device reports its facts");
    let memory = Arc::new(Allocator::new(device, &info, Default::default()).expect("the allocator"));
    let store = Store { memory, info, issued: AtomicU64::new(5), done: AtomicU64::new(5), slow: AtomicU64::new(5) };
    let (book, nodes) = (ResourceBook::new(store), Nodes::new());
    let bottom = || alloc(&book, &nodes, Node::BottomLevel, BYTES).unwrap();
    let lists = [(); 2].map(|()| {
        book.create(Plan::Acceleration(AccelPlan { kind: AccelKind::BottomLevel, size: 0x1000 })).unwrap().1.gpu_va
    });
    let build = |top: u64, list: u64, names: &[u64]| {
        write(&nodes, list, names);
        top_level_built(&book, &nodes, top, list, names.len() as u32).unwrap();
    };
    let [near, far] = [(); 2].map(|()| alloc(&book, &nodes, Node::TopLevel, 0x1000).unwrap());
    let (kept, freed) = (bottom(), bottom());
    build(near, lists[0], &[kept, freed]);
    build(far, lists[0], &[freed]);
    free(&book, &nodes, freed).unwrap();
    // Every structure made from here on, until the range is free, is apart.
    let apart = |when: &str| {
        assert_eq!(book.collect(), 0, "{when}");
        let other = bottom();
        assert!(other + BYTES <= freed || other >= freed + BYTES, "{when}: {other:#x} in {freed:#x}");
    };
    // Everything submitted so far ends on every queue: only the hold is left.
    let passed = |value: u64| {
        let store = book.backend();
        for clock in [&store.issued, &store.done, &store.slow] {
            clock.store(value, SeqCst);
        }
    };
    passed(10);
    apart("both name it");
    build(near, lists[1], &[kept]);
    passed(20);
    apart("the far one names it");
    build(far, lists[1], &[kept]);
    assert_eq!(nodes.held(), 0, "no content names it");
    apart("the list that built the far one is not submitted");
    book.backend().issued.store(21, SeqCst);
    book.backend().done.store(21, SeqCst);
    apart("one queue is behind");
    book.backend().slow.store(21, SeqCst);
    assert_eq!(book.collect(), 1);
    assert_eq!(bottom(), freed, "given again");
}
