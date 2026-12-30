//! The give-back lines, over a book whose addresses the test chooses.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

use enginehook_contract::plan::{BufferFlags, BufferPlan};
use enginehook_core::resources::{Dst, Key, Load, Plan, Proof, Published, Purpose, QueueUse, Refusal};

use super::*;

/// Puts each buffer at the address told last; every clock already passed.
#[derive(Default)]
struct Fake {
    at: AtomicU64,
}

impl Backend for Fake {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }
    fn create(&self, plan: &Plan) -> Result<(u64, Published), Refusal> {
        let Plan::Buffer(b) = plan else { return Err(Refusal::new("fake-kind")) };
        Ok((b.size, Published { resource: 0x5000, gpu_va: self.at.load(SeqCst), mapped: 0 }))
    }
    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Ok(1)
    }
    fn load(&self, _: &u64, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Ok(Proof::copy(1))
    }
    fn completed(&self) -> Proof {
        Proof::copy(5)
    }
    fn queue_issued(&self) -> QueueUse {
        QueueUse([7, 0, 3, 0, 0])
    }
    fn queue_completed(&self) -> QueueUse {
        QueueUse([9; 5])
    }
    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }
    fn measure(&self, size: &u64, _: &Plan) -> Measure {
        Measure { bytes: *size, mapped_len: 0, gpu_len: *size }
    }
    fn destroy(&self, _: Vec<u64>) {}
}

fn put(book: &ResourceBook<Fake>, at: u64, size: u64) -> Key {
    book.backend().at.store(at, SeqCst);
    let plan = BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly };
    book.create(Plan::Buffer(plan)).unwrap().0
}

fn give_back(book: &ResourceBook<Fake>, at: u64, size: u64) {
    book.release(put(book, at, size), 0).unwrap();
    assert_eq!(book.collect(), 1);
}

fn told(book: &ResourceBook<Fake>, window_ms: u64) -> Vec<String> {
    let measure = |view: &EntryView<'_, u64>| Measure { bytes: *view.host, mapped_len: 0, gpu_len: *view.host };
    lines(book, measure, enginehook_contract::progress::now_ms(), window_ms)
}

#[test]
fn a_place_taken_again_says_by_what_and_comes_first() {
    let book = ResourceBook::new(Fake::default());
    give_back(&book, 0x10_0000, 0x8_0000);
    give_back(&book, 0x20_0000, 0x1000);
    put(&book, 0x20_0800, 0x100);
    put(&book, 0x20_0900, 0x100);
    // A neighbour takes nothing.
    put(&book, 0x18_0000, 0x100);
    let text = told(&book, 60_000);
    assert!(text[0].starts_with("memory given back in the last 60000 ms (from 2 s before the last frame): 2 pieces, 528384 B"), "{text:?}");
    assert!(text[1].contains("ms ago: 0x200000..0x201000, 4096 B, buffer 0x1000 bytes stride=0 gpu-only, by enginehook-adapter/"), "{text:?}");
    assert!(text[1].contains("create 2; it waited for copy 0 direct 7 compute1 3; there now: 0x200800..0x200900 buffer 0x100 bytes"), "{text:?}");
    assert!(text[1].ends_with("create 3 and 1 more"), "{text:?}");
    assert!(text[2].contains("0x100000..0x180000") && text[2].ends_with("; nothing of the book is there now"), "{text:?}");
    assert_eq!(text.len(), 3);
}

#[test]
fn the_smaller_ones_are_places_by_address_with_neighbours_joined() {
    let book = ResourceBook::new(Fake::default());
    for n in 0..LARGEST_TOLD as u64 {
        give_back(&book, 0x100_0000 + n * 0x10_0000, 0x1_0000);
    }
    give_back(&book, 0x9000, 0x100);
    give_back(&book, 0x1100, 0x100);
    give_back(&book, 0x1000, 0x100);
    let text = told(&book, 60_000);
    assert_eq!(text.len(), 2 + LARGEST_TOLD);
    assert_eq!(text[1 + LARGEST_TOLD], "given back too, places by address: 0x1000+0x200 0x9000+0x100");
}

#[test]
fn what_is_older_than_the_window_is_not_told() {
    let book = ResourceBook::new(Fake::default());
    give_back(&book, 0x10_0000, 0x100);
    std::thread::sleep(std::time::Duration::from_millis(30));
    assert_eq!(told(&book, 5).len(), 1);
    assert_eq!(told(&book, 60_000).len(), 2);
}
