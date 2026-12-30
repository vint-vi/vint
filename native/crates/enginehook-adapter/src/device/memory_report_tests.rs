//! The freed-hit line of the stop report.

use enginehook_contract::plan::{BufferFlags, BufferPlan};
use enginehook_core::resources::{Backend, Dst, Load, Measure, Plan, Published, Purpose, QueueUse, Refusal, ResourceBook};

use super::*;

/// One mapped buffer at fixed addresses; every clock already passed.
struct Fake;

impl Backend for Fake {
    type Host = ();

    fn create_view(&self, _: &(), _: &Plan, _: u64) -> Result<((), Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }
    fn create(&self, _: &Plan) -> Result<((), Published), Refusal> {
        Ok(((), Published { resource: 0x5000, gpu_va: 0x2_0000_0000, mapped: 0x25c_9017_0000 }))
    }
    fn upload(&self, _: &(), _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Ok(1)
    }
    fn load(&self, _: &(), _: &Plan, _: &Load) -> Result<enginehook_core::resources::Proof, Refusal> {
        Ok(enginehook_core::resources::Proof::copy(1))
    }
    fn completed(&self) -> enginehook_core::resources::Proof {
        enginehook_core::resources::Proof::copy(5)
    }
    fn queue_issued(&self) -> QueueUse {
        QueueUse::direct(2)
    }
    fn queue_completed(&self) -> QueueUse {
        QueueUse::direct(2)
    }
    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }
    fn measure(&self, _: &(), _: &Plan) -> Measure {
        Measure { bytes: 0x2_0000, mapped_len: 0x2_0000, gpu_len: 0x2_0000 }
    }
    fn destroy(&self, _: Vec<()>) {}
}

#[test]
fn a_cpu_pointer_into_a_freed_mapping_names_the_freed_entry() {
    let book = ResourceBook::new(Fake);
    let plan = BufferPlan {
        size: 0x2_0000,
        stride: 0,
        flags: BufferFlags::default(),
        purpose: Purpose::Upload { persistent_map: true },
    };
    let (key, _) = book.create(Plan::Buffer(plan)).unwrap();
    book.release(key, 0).unwrap();
    assert_eq!(book.collect(), 1);

    let addresses = [("dred-page-fault", 0x25c_9017_d000u64), ("other", 0x10)];
    let hits = freed_hits(&book, &addresses, &[Vec::new(), Vec::new()]);
    assert!(hits[1].is_empty());
    let [line] = &hits[0][..] else { panic!("one freed hit: {hits:?}") };
    // The key's index names its shard, which depends on the creating thread.
    let want = format!("inside the CPU mapping at +0xd000 of FREED #{}.{} buffer 0x20000 bytes", key.index, key.generation);
    assert!(line.starts_with(&want), "{line}");
    assert!(line.contains("upload-mapped resource=0x5000"), "{line}");
    assert!(line.contains("released at copy 0 direct 2, destroyed at copy clock 5 direct 2 (destroy 1 of 1, 0 destroys ago, at frame 0)"), "{line}");

    let mut freed = None;
    book.freed().read(|f| freed = Some(*f));
    assert_eq!(freed.unwrap().hit(0x2_0000_0000), Some(Hit::Gpu { offset: 0 }));
}
