//! The title's instance list writer: which bottom-level structures a
//! top-level build will name, taken where the title writes them.
//!
//! - **Result**: the hold of a freed structure ([`super::held`]) knows what a
//!   top-level build names without reading a descriptor back from the video
//!   memory they are written to.
//! - The record's descriptor address is the one the build reads, and its first
//!   words are the device's prebuild answer for that list, which the build is
//!   checked against.
//! - **Object**: the title's source records, in normal memory ([`Layout`]).
//! - **Allocation**: the thread's list of the addresses written, kept.
//! - **Completion**; no title code runs between that and the use here, on the same
//!   thread.
//! - **Retirement**: the build of the list takes its order number.
//! - **Failure**: [`WRITER_UNRESOLVED`], [`SOURCES_NULL`], [`LIST_COUNT`];
//!   `STRICT STOP`.

use std::cell::RefCell;
use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, hex, stop_with};

use super::{NODES, Needs, SEAM, instance_rows, instances_written};

/// The writer's call ran before the title's own function was resolved.
pub const WRITER_UNRESOLVED: Refusal = Refusal::new("bvh-instance-writer-unresolved");
/// The title's writer was resolved twice, to different places.
pub const WRITER_TWICE: Refusal = Refusal::new("bvh-instance-writer-twice");
/// Descriptors were written from no source records.
pub const SOURCES_NULL: Refusal = Refusal::new("bvh-instance-sources-null");
/// The build record does not count the descriptors that were written.
pub const LIST_COUNT: Refusal = Refusal::new("bvh-instance-list-count");

/// Where the title keeps an instance list: byte offsets and bit fields of the
/// request the engine takes, of its source records and of the build record it
/// answers; fields of the site row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Request: pointer to the source records.
    pub sources: usize,
    /// Request: `u32`, the source count under [`Layout::entries_mask`].
    pub entries: usize,
    pub entries_mask: u32,
    /// Request: `u64`, the bits of the top-level structure being written.
    pub select: usize,
    /// Bytes of one source record.
    pub stride: usize,
    /// Source: `u64` holding the structures it goes in, `member_bits` wide
    /// from bit `member_shift`.
    pub member: usize,
    pub member_shift: u32,
    pub member_bits: u32,
    /// Source: `u64`, the bottom-level structure's address.
    pub address: usize,
    /// Build record: `u32`, descriptors written.
    pub written: usize,
    /// Build record: `u64`, GPU address of the first descriptor.
    pub descs: usize,
    /// Build record: `u64` each, the prebuild's result and scratch bytes.
    pub result: usize,
    pub scratch: usize,
}

impl Layout {
    /// Whether every field lies inside its record and the bits in a `u64`.
    pub fn is_sound(&self) -> bool {
        let last = self.stride.checked_sub(8);
        last.is_some_and(|last| self.member <= last && self.address <= last)
            && self.member_bits > 0
            && self.member_shift.checked_add(self.member_bits).is_some_and(|end| end <= 64)
    }
}

/// One instance list the title has just written.
pub struct List<'a> {
    /// GPU address of its first descriptor.
    pub descs: u64,
    /// Descriptors written.
    pub count: u32,
    /// What a build of it needs, by the prebuild the title just asked.
    pub needs: Needs,
    /// The bottom-level address of each descriptor, in their order.
    pub addresses: &'a [u64],
}

impl<'a> List<'a> {
    /// The list the title answered as `record`, of the descriptors just
    /// written with `addresses`.
    ///
    /// # Safety
    /// `record` is laid out as `layout` says.
    pub unsafe fn read(record: *const u8, layout: &Layout, addresses: &'a [u64]) -> Result<Self, Refusal> {
        let word = |at: usize| {
            // SAFETY: a field of the build record, by this function's contract.
            unsafe { record.add(at).cast::<u64>().read_unaligned() }
        };
        // SAFETY: the same.
        let count = unsafe { record.add(layout.written).cast::<u32>().read_unaligned() };
        if count as usize != addresses.len() {
            return Err(LIST_COUNT);
        }
        let needs = Needs { result: word(layout.result), scratch: word(layout.scratch) };
        Ok(Self { descs: word(layout.descs), count, needs, addresses })
    }
}

thread_local! {
    /// What the last list written on this thread names. Its memory stays: a
    /// frame writes a few lists of about the same length.
    static NAMED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// The title's writer and the layout, set before the call is redirected.
static TITLE: OnceLock<(usize, Layout)> = OnceLock::new();

pub(super) fn set_title(writer: usize, layout: Layout) -> Result<(), Refusal> {
    if *TITLE.get_or_init(|| (writer, layout)) == (writer, layout) { Ok(()) } else { Err(WRITER_TWICE) }
}

/// The title's loop, in its place: `request` and the first descriptor to
/// write; the answer is how many were written.
pub extern "system" fn write_rows(request: *const u8, to: *mut u8) -> u32 {
    let Some((_, layout)) = TITLE.get() else {
        stop_with(SEAM, WRITER_UNRESOLVED, &[("request", hex(request as u64))]);
    };
    // SAFETY: the request the title's writer was called with and the buffer it
    // has just made for a descriptor of each source.
    match NAMED.with_borrow_mut(|named| unsafe { instance_rows::write(request, to, layout, named) }) {
        Ok(count) => count,
        Err(refusal) => stop_with(SEAM, refusal, &[("request", hex(request as u64))]),
    }
}

/// The top-level call of the title's prebuild (`record* (request*)`): the
/// title's own function, whose loop is [`write_rows`], then the list goes to
/// the hold.
pub extern "system" fn write_instances(request: *const u8) -> *const u8 {
    let Some(&(writer, layout)) = TITLE.get() else {
        stop_with(SEAM, WRITER_UNRESOLVED, &[("request", hex(request as u64))]);
    };
    // SAFETY: `record* (request*)`, the function the verified call row named,
    // with the title's own argument.
    let writer = unsafe { std::mem::transmute::<usize, extern "system" fn(*const u8) -> *const u8>(writer) };
    #[cfg(feature = "telemetry")]
    // SAFETY: the request the title built for this call.
    unsafe {
        super::gather::ends(request, layout)
    };
    // A request of no sources never comes to the loop.
    NAMED.with_borrow_mut(Vec::clear);
    let record = enginehook_telemetry::timed!(super::INSTANCES_WRITE, writer(request));
    // The title skips the build of a null record itself.
    if !record.is_null() {
        // SAFETY: the record the title was just answered.
        let noted = NAMED.with_borrow(|named| instances_written(&NODES, &unsafe { List::read(record, &layout, named) }?));
        if let Err(refusal) = noted {
            stop_with(SEAM, refusal, &[("request", hex(request as u64)), ("record", hex(record as u64))]);
        }
    }
    record
}
