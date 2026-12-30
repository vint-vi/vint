//! The streamed-content body (`super::streamed`) against a recording engine:
//! the request it builds from the asset, the create it chooses (a view over
//! the asset's buffer record, or one copy of the plain pointer), the entry it
//! writes and its two failure paths, in the engine's order.

use std::cell::RefCell;

use super::decode::Entry;
use super::holder::{Engine, View, Alloc};
use super::record::off;
use super::streamed::{
    BIND, FORMAT_R16_UINT, SLOT7, StreamedEngine, asset_off, entry_off, factory_args, request_of, views_build,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Bits(u8),
    RequestAlloc(u32),
    Descriptor { a1: u32, a2: u32, a3: u32, slots: [u32; 4] },
    /// The request words the create saw and the source record (0: copy).
    Create { request: [u64; 4], source: usize, entry: Entry },
    FreeFailed,
    Pair(usize),
    Clear,
    Release(usize),
}

struct Rec {
    calls: RefCell<Vec<Call>>,
    record: *mut u8,
    create_ok: bool,
    /// What the view pair writes into the entry's two view slots.
    views: (u64, u64),
}

impl Rec {
    fn push(&self, c: Call) {
        self.calls.borrow_mut().push(c);
    }
    fn calls(&self) -> Vec<Call> {
        self.calls.borrow().clone()
    }
    fn seen(req: *const u8) -> [u64; 4] {
        // SAFETY: the body's request, 0x28 bytes.
        unsafe { std::array::from_fn(|i| req.cast::<u64>().add(i).read_unaligned()) }
    }
}

impl Engine for Rec {
    unsafe fn pre(&self, _opt: *const u8) {}
    unsafe fn request_alloc(&self, out: *mut *mut u8, flags: u32) {
        self.push(Call::RequestAlloc(flags));
        // SAFETY: the factory's out slot.
        unsafe { out.write(self.record) };
    }
    unsafe fn descriptor_write(&self, _rec: *mut u8, a1: u32, a2: u32, a3: u32, slots: [u32; 4]) {
        self.push(Call::Descriptor { a1, a2, a3, slots });
    }
    unsafe fn create(&self, _rec: *mut u8, req: *const u8, entry: Entry) -> bool {
        self.push(Call::Create { request: Self::seen(req), source: 0, entry });
        self.create_ok
    }
    unsafe fn create_over(&self, _rec: *mut u8, req: *const u8, source: *const u8) -> bool {
        self.push(Call::Create { request: Self::seen(req), source: source as usize, entry: Entry::StreamedContent });
        self.create_ok
    }
    unsafe fn free_failed(&self, _rec: *mut u8) {
        self.push(Call::FreeFailed);
    }
    unsafe fn update_b(&self, _view: *mut u8, _rec: *mut u8, _locals: *mut u32) {}
    unsafe fn alloc(&self, _which: Alloc, _out: *mut *mut u8, _flags: u32) {}
    unsafe fn is_bind_block(&self, _bind: u32) -> bool {
        false
    }
    unsafe fn slot_assign(&self, _rec: *mut u8, _bind: u32) {}
    unsafe fn view(&self, _which: View, _rec: *mut u8, _locals: *mut u32) -> *mut u8 {
        std::ptr::null_mut()
    }
    unsafe fn destroy(&self, _obj: *mut u8) {}
    unsafe fn slot_capacity(&self) -> u16 {
        8
    }
}

impl StreamedEngine for Rec {
    unsafe fn format_bit_size(&self, format: u8) -> u32 {
        self.push(Call::Bits(format));
        16
    }
    unsafe fn view_pair(&self, pair: *mut u8, buffer: *mut u8) {
        self.push(Call::Pair(buffer as usize));
        // SAFETY: the entry's pair slots.
        unsafe {
            pair.cast::<u64>().write_unaligned(self.views.0);
            pair.add(8).cast::<u64>().write_unaligned(self.views.1);
        }
    }
    unsafe fn view_pair_clear(&self, _pair: *mut u8) {
        self.push(Call::Clear);
    }
    unsafe fn buffer_release(&self, buffer: *mut u8) {
        self.push(Call::Release(buffer as usize));
    }
}

/// A buffer record (0x40 bytes, its view record at `+0x28`: bind 0x88 runs
/// the factory's view block), an asset (0x30 bytes) and a cache entry (0x30
/// bytes).
struct Memory {
    record: Vec<u64>,
    view: Vec<u64>,
    source: Vec<u64>,
    asset: Vec<u64>,
    entry: Vec<u64>,
}

impl Memory {
    fn new(with_record: bool, pointer: u64, len: u32) -> Self {
        let mut m =
            Memory { record: vec![0; 8], view: vec![0; 4], source: vec![0; 8], asset: vec![0; 6], entry: vec![0x55; 6] };
        m.record[5] = m.view.as_mut_ptr() as u64;
        m.source[off::BACKING / 8] = 0x7000_0000;
        m.source[off::RESOURCE / 8] = 0x1234;
        let source = m.source.as_ptr() as u64;
        m.asset[asset_off::RECORD / 8] = if with_record { source } else { 0 };
        m.asset[asset_off::POINTER / 8] = pointer;
        m.asset[asset_off::LENGTH / 8] = u64::from(len);
        m
    }
    fn rec(&mut self) -> *mut u8 {
        self.record.as_mut_ptr().cast()
    }
    fn run(&mut self, engine: &Rec) -> bool {
        let entry = self.entry.as_mut_ptr().cast::<u8>();
        // SAFETY: plain memory of the sizes the body reads and writes.
        unsafe { views_build(engine, entry, 0xE1E, self.asset.as_ptr().cast()) }
    }
    fn entry(&self, at: usize) -> u64 {
        self.entry[at / 8]
    }
}

fn engine(record: *mut u8) -> Rec {
    Rec { calls: RefCell::default(), record, create_ok: true, views: (0xA1, 0xA2) }
}

#[test]
fn with_a_buffer_record_the_create_is_a_view_over_it_with_the_engines_request() {
    let mut m = Memory::new(true, 0x9999, 0x101);
    let e = engine(m.rec());
    assert!(m.run(&e));
    let source = m.source.as_ptr() as usize;
    assert_eq!(
        e.calls(),
        vec![
            Call::Bits(FORMAT_R16_UINT),
            Call::RequestAlloc(BIND | 0x80),
            // ecx = len >> 1, edx = bits >> 3, r8d = 0; slots 0x88|0x80, 0, 0xFF, 57.
            Call::Descriptor { a1: 0x80, a2: 2, a3: 0, slots: [BIND | 0x80, 0, SLOT7, 57] },
            // `{0, 0, [record+0x18], len}`: the plain pointer is not used.
            Call::Create { request: [0, 0, 0x7000_0000, 0x101], source, entry: Entry::StreamedContent },
            Call::Pair(m.record.as_ptr() as usize),
        ]
    );
    assert_eq!(m.entry(entry_off::KEY), 0xE1E);
    assert_eq!(m.entry(entry_off::READY) as u32, 1);
    assert_eq!(m.entry(entry_off::BUFFER), m.record.as_ptr() as u64);
}

#[test]
fn without_a_record_the_plain_pointer_is_copied_once() {
    let mut m = Memory::new(false, 0x9999, 0x40);
    let e = engine(m.rec());
    assert!(m.run(&e));
    assert!(e.calls().contains(&Call::Create { request: [0x9999, 0x40, 0, 0], source: 0, entry: Entry::StreamedContent }));
}

#[test]
fn neither_record_nor_pointer_returns_without_writing() {
    let mut m = Memory::new(false, 0, 0x40);
    let e = engine(m.rec());
    assert!(!m.run(&e));
    assert!(e.calls().is_empty());
    assert!(m.entry.iter().all(|w| *w == 0x55));
    // SAFETY: the asset of plain memory.
    assert!(unsafe { request_of(m.asset.as_ptr().cast()) }.is_none());
}

#[test]
fn a_refused_create_clears_the_entry_in_the_engines_order() {
    let mut m = Memory::new(true, 0, 0x10);
    let mut e = engine(m.rec());
    e.create_ok = false;
    assert!(!m.run(&e));
    let calls = e.calls();
    assert_eq!(&calls[calls.len() - 2..], &[Call::FreeFailed, Call::Clear]);
    assert_eq!((m.entry(entry_off::KEY), m.entry(entry_off::READY) as u32, m.entry(entry_off::BUFFER)), (0, 0, 0));
}

#[test]
fn a_missing_view_releases_the_buffer_and_clears_the_entry() {
    let mut m = Memory::new(true, 0, 0x10);
    let mut e = engine(m.rec());
    e.views = (0xA1, 0);
    assert!(!m.run(&e));
    let record = m.record.as_ptr() as usize;
    let calls = e.calls();
    assert_eq!(&calls[calls.len() - 3..], &[Call::Pair(record), Call::Clear, Call::Release(record)]);
    assert_eq!((m.entry(entry_off::KEY), m.entry(entry_off::READY) as u32, m.entry(entry_off::BUFFER)), (0, 0, 0));
}

#[test]
fn the_factory_arguments_follow_the_call_bytes() {
    let a = factory_args(0x101, 16, 0x5000 as *const u8);
    assert_eq!((a.a1, a.a2, a.a3, a.flags, a.s6, a.s7, a.s8), (0x80, 2, 0, 0x88, 0, 0xFF, 57));
    assert!(a.opt.is_null());
}
