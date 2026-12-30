//! The holder entries against a recording engine.

use std::cell::RefCell;

use super::decode::Entry;
use super::holder::{
    Alloc, BufferArgs, CompactArgs, Engine, View, buffer_factory, compact_create, compact_factory,
};
use super::fill_end::{Fill, completed};

/// One recorded engine call.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Pre(usize),
    RequestAlloc(u32),
    DescriptorWrite {
        a1: u32,
        a2: u32,
        a3: u32,
        slots: [u32; 4],
    },
    Create {
        req: usize,
        entry: Entry,
    },
    FreeFailed,
    UpdateB {
        locals: [u32; 3],
    },
    Alloc(Alloc, u32),
    IsBindBlock(u32),
    SlotAssign(u32),
    View(View),
    Destroy,
}

struct Recorder {
    calls: RefCell<Vec<Call>>,
    /// The record `request_alloc` / `alloc` hand out.
    record: *mut u8,
    /// The view record the post-create block writes through `rec+0x28`.
    create_ok: bool,
    block_bind: bool,
    capacity: u16,
    view_result: *mut u8,
}

impl Recorder {
    fn new(record: *mut u8) -> Self {
        Recorder {
            calls: RefCell::default(),
            record,
            create_ok: true,
            block_bind: false,
            capacity: 8,
            view_result: 0x7777 as *mut u8,
        }
    }

    fn push(&self, call: Call) {
        self.calls.borrow_mut().push(call);
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.borrow().clone()
    }
}

impl Engine for Recorder {
    unsafe fn pre(&self, opt: *const u8) {
        self.push(Call::Pre(opt as usize));
    }

    unsafe fn request_alloc(&self, out: *mut *mut u8, flags: u32) {
        self.push(Call::RequestAlloc(flags));
        // SAFETY: the factory's out slot.
        unsafe { out.write(self.record) };
    }

    unsafe fn descriptor_write(&self, _rec: *mut u8, a1: u32, a2: u32, a3: u32, slots: [u32; 4]) {
        self.push(Call::DescriptorWrite { a1, a2, a3, slots });
    }

    unsafe fn create(&self, _rec: *mut u8, req: *const u8, entry: Entry) -> bool {
        self.push(Call::Create { req: req as usize, entry });
        self.create_ok
    }

    unsafe fn create_over(&self, _rec: *mut u8, req: *const u8, _source_record: *const u8) -> bool {
        self.push(Call::Create { req: req as usize, entry: Entry::StreamedContent });
        self.create_ok
    }

    unsafe fn free_failed(&self, _rec: *mut u8) {
        self.push(Call::FreeFailed);
    }

    unsafe fn update_b(&self, _view: *mut u8, _rec: *mut u8, locals: *mut u32) {
        // SAFETY: the three locals the factory passes.
        let locals = unsafe { std::slice::from_raw_parts(locals, 3) };
        self.push(Call::UpdateB {
            locals: [locals[0], locals[1], locals[2]],
        });
    }

    unsafe fn alloc(&self, which: Alloc, out: *mut *mut u8, flags: u32) {
        self.push(Call::Alloc(which, flags));
        // SAFETY: the factory's out slot.
        unsafe { out.write(self.record) };
    }

    unsafe fn is_bind_block(&self, bind: u32) -> bool {
        self.push(Call::IsBindBlock(bind));
        self.block_bind
    }

    unsafe fn slot_assign(&self, _rec: *mut u8, bind: u32) {
        self.push(Call::SlotAssign(bind));
    }

    unsafe fn view(&self, which: View, _rec: *mut u8, _locals: *mut u32) -> *mut u8 {
        self.push(Call::View(which));
        self.view_result
    }

    unsafe fn destroy(&self, _obj: *mut u8) {
        self.push(Call::Destroy);
    }

    unsafe fn slot_capacity(&self) -> u16 {
        self.capacity
    }
}

/// A fake engine record (0x40 bytes) and its view record (0x20 bytes).
struct Records {
    rec: Vec<u64>,
    view: Vec<u64>,
}

impl Records {
    fn new(elem: u32, count: u16, slot: u16) -> Self {
        let mut r = Records {
            rec: vec![0; 8],
            view: vec![0; 4],
        };
        let base = r.rec.as_mut_ptr().cast::<u8>();
        // SAFETY: inside the 0x40-byte record.
        unsafe {
            base.add(0x08).cast::<u32>().write_unaligned(elem);
            base.add(0x0C).cast::<u16>().write_unaligned(count);
            base.add(0x12).cast::<u16>().write_unaligned(slot);
            base.add(0x28)
                .cast::<u64>()
                .write_unaligned(r.view.as_mut_ptr() as u64);
        }
        r
    }

    fn ptr(&mut self) -> *mut u8 {
        self.rec.as_mut_ptr().cast::<u8>()
    }

    fn u64_at(&self, at: usize) -> u64 {
        // SAFETY: inside the 0x40-byte record.
        unsafe {
            self.rec
                .as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<u64>()
                .read_unaligned()
        }
    }
}

fn args(flags: u32, opt: usize) -> BufferArgs {
    BufferArgs {
        a1: 0x11,
        a2: 0x22,
        a3: 0xFFFF_FF33,
        req: 0x5000 as *const u8,
        flags,
        // The engine stores single bytes; the slots read back with garbage.
        s6: 0xAA01,
        s7: 0xBB02,
        s8: 0xCC03,
        opt: opt as *const u8,
    }
}

#[test]
fn the_buffer_factory_runs_the_engine_steps_with_the_holder_create() {
    let mut records = Records::new(16, 4, 0);
    let engine = Recorder::new(records.ptr());
    // 0x80 is ORed into the flags used by the alloc and the descriptor. SAFETY:
    // the recorder never dereferences the fake pointers.
    let rec = unsafe { buffer_factory(&engine, &args(0x100, 0x6000), 0x80, Entry::Holder) };
    assert_eq!(rec, records.ptr());
    assert_eq!(
        engine.calls(),
        vec![
            Call::Pre(0x6000),
            Call::RequestAlloc(0x180),
            Call::DescriptorWrite {
                a1: 0x11,
                a2: 0x22,
                a3: 0xFFFF_FF33,
                slots: [0x180, 0x01, 0x02, 0x03],
            },
            Call::Create { req: 0x5000, entry: Entry::Holder },
        ]
    );
}

#[test]
fn the_other_buffer_factory_keeps_its_flags_and_skips_an_absent_pre_step() {
    let mut records = Records::new(16, 4, 0);
    let engine = Recorder::new(records.ptr());
    // SAFETY: as above.
    unsafe { buffer_factory(&engine, &args(0x100, 0), 0, Entry::Holder) };
    let calls = engine.calls();
    assert_eq!(calls[0], Call::RequestAlloc(0x100));
    assert!(matches!(&calls[1], Call::DescriptorWrite { slots, .. } if slots[0] == 0x100));
    assert_eq!(calls.len(), 3);
}

#[test]
fn a_refused_create_frees_the_record_and_answers_null() {
    let mut records = Records::new(16, 4, 0);
    let mut engine = Recorder::new(records.ptr());
    engine.create_ok = false;
    // SAFETY: as above.
    let rec = unsafe { buffer_factory(&engine, &args(8, 0), 0, Entry::Holder) };
    assert!(rec.is_null());
    assert_eq!(engine.calls().last(), Some(&Call::FreeFailed));
    assert!(
        !engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::UpdateB { .. })),
        "no view for a failed create"
    );
}

#[test]
fn the_post_create_view_writes_its_record_and_the_initial_locals() {
    let mut records = Records::new(16, 4, 0);
    let engine = Recorder::new(records.ptr());
    // SAFETY: as above; `+0x28` points at the 0x20-byte view record.
    unsafe { buffer_factory(&engine, &args(8, 0), 0, Entry::Holder) };
    assert_eq!(
        engine.calls().last(),
        Some(&Call::UpdateB { locals: [0, 16, 0] })
    );
    let view = records.view.as_ptr().cast::<u8>();
    // SAFETY: inside the 0x20-byte view record.
    unsafe {
        assert_eq!(
            view.add(8).cast::<u64>().read_unaligned(),
            records.ptr() as u64
        );
        assert_eq!(view.add(0x10).read(), 0x14);
        assert_eq!(view.add(0x12).cast::<u32>().read_unaligned(), u32::MAX);
        assert_eq!(view.add(0x16).cast::<u16>().read_unaligned(), u16::MAX);
    }
}

#[test]
fn an_empty_buffer_view_uses_the_minus_one_locals() {
    let mut records = Records::new(0, 4, 0);
    let engine = Recorder::new(records.ptr());
    // SAFETY: as above.
    unsafe { buffer_factory(&engine, &args(8, 0), 0, Entry::Holder) };
    // size 0: r8 = -1, locals[0] = -1; (-2 * 4) > 0 so locals[1] = 0 - (-1) = 1.
    assert_eq!(
        engine.calls().last(),
        Some(&Call::UpdateB {
            locals: [u32::MAX, 1, 0]
        })
    );
}

fn compact_args(flags: u32) -> CompactArgs {
    CompactArgs {
        a1: 1,
        a2: 2,
        a3: 3,
        req: 0x5000 as *const u8,
        flags,
        s6: 0xFF09,
    }
}

#[test]
fn the_compact_factory_selects_the_allocator_then_creates_with_the_holder_create() {
    for (flags, which) in [
        (1, Alloc::A),
        (2, Alloc::A),
        (3, Alloc::A),
        (4, Alloc::B),
        (8, Alloc::C),
        (0, Alloc::C),
    ] {
        let mut records = Records::new(0, 0, 0);
        let engine = Recorder::new(records.ptr());
        // SAFETY: as above.
        let rec = unsafe { compact_factory(&engine, &compact_args(flags)) };
        assert_eq!(rec, records.ptr());
        assert_eq!(
            engine.calls()[0],
            Call::Alloc(which, flags),
            "flags {flags:#x}"
        );
    }
}

#[test]
fn the_compact_create_writes_the_descriptor_then_the_view() {
    let mut records = Records::new(0, 0, 0);
    let mut engine = Recorder::new(records.ptr());
    engine.block_bind = true; // is_bind_block true and slot 0 -> assign
    // bind 9: bit 3 (post-create view), bit 0 (view builder B), allocator A (flags & 3).
    // SAFETY: as above.
    let rec = unsafe { compact_factory(&engine, &compact_args(9)) };
    assert_eq!(rec, records.ptr());
    assert_eq!(
        engine.calls(),
        vec![
            Call::Alloc(Alloc::A, 9),
            Call::IsBindBlock(9),
            Call::SlotAssign(9),
            // (9 & 0xb) = 9 != 8 -> 0x2c
            Call::DescriptorWrite {
                a1: 1,
                a2: 2,
                a3: 3,
                slots: [9, 9, 0x2C, 0]
            },
            Call::Create { req: 0x5000, entry: Entry::Holder },
            Call::View(View::B),
        ]
    );
    assert_eq!(
        records.u64_at(0x28),
        0x7777,
        "the view record is stored at +0x28"
    );
}

#[test]
fn the_compact_create_skips_the_slot_when_it_is_valid_and_a_built_record() {
    // Slot 3 <= capacity 8: no assignment.
    let mut records = Records::new(0, 0, 3);
    let mut engine = Recorder::new(records.ptr());
    engine.block_bind = true;
    // SAFETY: as above.
    unsafe { compact_factory(&engine, &compact_args(0x100)) };
    assert!(
        !engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::SlotAssign(_)))
    );
    // bind 0x100 & 0xb == 0 != 8 -> tag byte 0x2c; no view (bit 3 clear).
    assert!(
        engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::DescriptorWrite { slots, .. } if slots[2] == 0x2C))
    );
    assert!(!engine.calls().iter().any(|c| matches!(c, Call::View(_))));
    // An already-built record (elem size != 0) is complete: nothing else runs.
    let mut built = Records::new(16, 4, 0);
    let engine = Recorder::new(built.ptr());
    // SAFETY: as above.
    let rec = unsafe { compact_factory(&engine, &compact_args(9)) };
    assert_eq!(rec, built.ptr());
    assert_eq!(engine.calls(), vec![Call::Alloc(Alloc::A, 9)]);
}

#[test]
fn bind_8_takes_the_other_descriptor_tag() {
    let mut records = Records::new(0, 0, 3);
    let engine = Recorder::new(records.ptr());
    // SAFETY: as above.
    unsafe { compact_factory(&engine, &compact_args(8)) };
    // (8 & 0xb) == 8 -> 0x27, and no bit 0/1 chooses view C.
    assert!(
        engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::DescriptorWrite { slots, .. } if slots[2] == 0x27))
    );
    assert!(engine.calls().contains(&Call::View(View::C)));
}

#[test]
fn a_refused_compact_create_runs_the_destructor_and_answers_null() {
    let mut records = Records::new(0, 0, 3);
    let mut engine = Recorder::new(records.ptr());
    engine.create_ok = false;
    // SAFETY: as above.
    let rec = unsafe { compact_factory(&engine, &compact_args(9)) };
    assert!(rec.is_null());
    assert_eq!(engine.calls().last(), Some(&Call::Destroy));
}

#[test]
fn caller_content_factory_states_its_entry() {
    let mut records = Records::new(16, 4, 0);
    let engine = Recorder::new(records.ptr());
    // SAFETY: the recorder never dereferences the fake pointers.
    unsafe { buffer_factory(&engine, &args(0x100, 0), 0, Entry::CallerContent) };
    assert_eq!(
        engine.calls()[2],
        Call::Create {
            req: 0x5000,
            entry: Entry::CallerContent
        }
    );
}

#[test]
fn resource_content_factory_states_its_entry() {
    let mut records = Records::new(16, 4, 0);
    let engine = Recorder::new(records.ptr());
    // SAFETY: the recorder never dereferences the fake pointers.
    unsafe { buffer_factory(&engine, &args(0x100, 0), 0, Entry::ResourceContent) };
    assert_eq!(
        engine.calls()[2],
        Call::Create {
            req: 0x5000,
            entry: Entry::ResourceContent
        }
    );
}

#[test]
fn streamed_content_factory_ors_the_slot_flag_and_states_its_entry() {
    let mut records = Records::new(16, 4, 0);
    let engine = Recorder::new(records.ptr());
    // SAFETY: the recorder never dereferences the fake pointers.
    unsafe { buffer_factory(&engine, &args(0x100, 0), 0x80, Entry::StreamedContent) };
    assert_eq!(engine.calls()[0], Call::RequestAlloc(0x180));
    assert_eq!(
        engine.calls()[2],
        Call::Create {
            req: 0x5000,
            entry: Entry::StreamedContent
        }
    );
}

#[test]
fn a_redirected_compact_call_creates_its_own_record_at_the_site_entry() {
    for entry in [Entry::FilledContent, Entry::CallerContent] {
        let mut records = Records::new(0, 0, 0);
        let engine = Recorder::new(records.ptr());
        // SAFETY: the recorder never dereferences the fake pointers.
        let done = unsafe { compact_create(&engine, records.ptr(), &compact_args(9), entry) };
        assert!(done);
        // No allocator: the caller's record is the one created.
        assert!(!engine.calls().iter().any(|c| matches!(c, Call::Alloc(..))));
        assert!(engine.calls().contains(&Call::Create { req: 0x5000, entry }));
    }
}

#[test]
fn a_fill_ends_only_when_the_pending_batch_became_current() {
    // Published: the pending batch is the current one after the filler.
    assert_eq!(completed(0x1000, 0x1000), Some(0x1000));
    // The filler failed or kept the old one.
    assert_eq!(completed(0x1000, 0), None);
    assert_eq!(completed(0x1000, 0x2000), None);
    // Nothing was pending.
    assert_eq!(completed(0, 0), None);
    for name in ["batch-create", "batch-rebuild", "batch-refill"] {
        assert!(Fill::parse(name).is_some(), "{name}");
    }
    assert_eq!(Fill::parse("batch"), None);
}
