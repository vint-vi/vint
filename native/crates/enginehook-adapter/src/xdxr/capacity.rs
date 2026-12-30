//! Whether a build or a copy stays inside the memory the title allocated for
//! it: the last check before the native call is recorded.
//!
//! - **Decision**: the sizes are the title's: the prebuild answer stored in
//!   the record the build names, and the bytes its allocator was asked for
//!   (`bvh_memory::structure_bytes`).
//! - **Cost**: a bottom-level build reads four words and one index word. The
//!   scratch and postbuild buffers are looked up in the book once per thread
//!   and buffer; their range is kept while the buffer lives, which is asked
//!   once per batch.
//! - **Failure**: the refusals below.

use enginehook_contract::accel::ACCEL_FLAG_PERFORM_UPDATE;
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Backend, ResourceBook};
use enginehook_telemetry::count;

use super::Planned;
use super::stop_detail::Refused;
pub use crate::bvh_memory::Needs;
use crate::bvh_memory::{Covered, covering, structure_bytes};

/// A build whose native result may be larger than its destination.
pub const DEST_CAPACITY: Refusal = Refusal::new("xdxr-build-dest-capacity");
/// A build destination no allocation starts at (detail: the lookup's name).
pub const DEST_UNKNOWN: Refusal = Refusal::new("xdxr-build-dest-unknown");
/// Bottom-level geometry records that are not the tail of a prebuild record.
pub const RECORD: Refusal = Refusal::new("xdxr-build-record");
/// A build whose scratch leaves the title's scratch buffer.
pub const SCRATCH_RANGE: Refusal = Refusal::new("xdxr-build-scratch-range");
/// An update of a top-level structure: the title's request for one has the
/// update bit clear, so its record holds no update scratch.
pub const TOP_UPDATE: Refusal = Refusal::new("xdxr-build-top-level-update");
/// A compacted size written outside the title's postbuild buffer.
pub const POSTBUILD_RANGE: Refusal = Refusal::new("xdxr-build-postbuild-range");
/// A copy destination no allocation starts at.
pub const COPY_DEST: Refusal = Refusal::new("xdxr-copy-dest-unknown");
/// A copy source no allocation starts at.
pub const COPY_SOURCE: Refusal = Refusal::new("xdxr-copy-source-unknown");

/// Bytes of the prebuild record before its geometry records, and the word that
/// holds their address.
const RECORD_HEAD: u64 = 0x40;
const RECORD_SELF: usize = 7;

/// The needs in the prebuild record head `head`, whose geometry records are
/// at `records`: result, scratch, update scratch as our prebuild answered.
pub fn record_needs(head: &[u64; 8], records: u64, update: bool) -> Result<Needs, Refusal> {
    if head[RECORD_SELF] != records || head[0] == 0 {
        return Err(RECORD);
    }
    Ok(Needs { result: head[0], scratch: head[1 + usize::from(update)] })
}

/// [`record_needs`] of the title's record.
///
/// # Safety
/// `records` is the geometry array of a prebuild record, the only source of
/// the build export's bottom-level entries.
pub(super) unsafe fn bottom_needs(records: u64, flags: u32) -> Result<Needs, Refusal> {
    let head = records.checked_sub(RECORD_HEAD).filter(|at| at.is_multiple_of(8) && *at != 0).ok_or(RECORD)?;
    // SAFETY: by this function's contract; read once.
    let head = unsafe { &*(head as usize as *const [u64; 8]) };
    record_needs(head, records, flags & ACCEL_FLAG_PERFORM_UPDATE != 0)
}

/// Whether a destination of `capacity` bytes holds a result of at most
/// `result` bytes. An update keeps its source's size: a compacted structure
/// is updated in its compacted bytes, below the full prebuild answer.
pub fn dest_fits(capacity: u64, result: u64, update_source: Option<u64>) -> Result<(), Refusal> {
    let needs = update_source.map_or(result, |source| source.min(result));
    if needs <= capacity { Ok(()) } else { Err(DEST_CAPACITY) }
}

/// The destination of a bottom-level build. The title's build pass sends a
/// full build only to the original range (slot `+0x18`, allocated with the
/// prebuild result) and an update to the compacted range (`+0x20`) once there
/// is one, in place.
pub(super) fn bottom_dest(planned: &Planned, needs: Needs) -> Result<(), Refused> {
    let entry = &planned.entry;
    let update = planned.flags & ACCEL_FLAG_PERFORM_UPDATE != 0;
    range_fits(entry.dest, update.then_some(entry.source), needs.result, structure_bytes).map_err(
        |(refusal, detail)| match detail {
            Some(detail) => Refused::named(refusal, detail),
            None => Refused::plain(refusal),
        },
    )
}

/// [`dest_fits`] over the ranges `bytes` answers: `source` is an update's.
pub fn range_fits(
    dest: u64,
    source: Option<u64>,
    result: u64,
    bytes: impl Fn(u64) -> Result<u64, Refusal>,
) -> Result<(), (Refusal, Option<&'static str>)> {
    let bytes = |va| bytes(va).map_err(|refusal| (DEST_UNKNOWN, Some(refusal.name())));
    let capacity = bytes(dest)?;
    let source = match source {
        None => None,
        Some(source) if source == dest => Some(capacity),
        Some(source) => Some(bytes(source)?),
    };
    dest_fits(capacity, result, source).map_err(|refusal| (refusal, None))
}

/// The booked ranges this thread's last builds used.
#[derive(Default)]
pub(super) struct Buffers {
    scratch: Option<Covered>,
    postbuild: Option<Covered>,
    /// Scratch the title's present batch of builds uses, in the measuring build.
    #[cfg(feature = "telemetry")]
    batch: u64,
}

impl Buffers {
    /// Counts a checked bottom-level build into its batch.
    #[cfg(feature = "telemetry")]
    pub(super) fn count_batch(&mut self, at: u64, bytes: u64) {
        let Some((start, end)) = self.scratch.map(|kept| kept.range()) else { return };
        if let Some((ended, split)) = batch_step(&mut self.batch, at - start, bytes, end - start) {
            crate::title_counts::budgets::scratch_batch(ended, end - start, split);
        }
    }

    /// Forgets the range of a buffer released since the last batch: its
    /// addresses may be a shorter buffer's now. Asked once per batch.
    pub(super) fn renew<B: Backend>(&mut self, book: &ResourceBook<B>) {
        for kept in [&mut self.scratch, &mut self.postbuild] {
            if kept.is_some_and(|range| !range.is_live(book)) {
                *kept = None;
                count!(super::KEPT_RANGE_GONE);
            }
        }
    }

    /// The scratch and the compacted-size word of one build.
    pub(super) fn check<B: Backend>(&mut self, book: &ResourceBook<B>, planned: &Planned, scratch: u64) -> Result<(), Refusal> {
        within(book, &mut self.scratch, planned.entry.scratch, scratch, SCRATCH_RANGE)?;
        match planned.compacted_size {
            Some(at) => within(book, &mut self.postbuild, at, 8, POSTBUILD_RANGE),
            None => Ok(()),
        }
    }
}

/// A build of `bytes` at `offset` of a scratch buffer of `limit`: the bytes of
/// the batch it ended, and whether it did not fit behind that batch.
#[cfg(feature = "telemetry")]
pub fn batch_step(batch: &mut u64, offset: u64, bytes: u64, limit: u64) -> Option<(u64, bool)> {
    let bytes = bytes.next_multiple_of(256);
    let ended = (offset == 0 && *batch != 0).then_some((*batch, *batch + bytes > limit));
    *batch = offset + bytes;
    ended
}

fn within<B: Backend>(book: &ResourceBook<B>, kept: &mut Option<Covered>, at: u64, len: u64, refusal: Refusal) -> Result<(), Refusal> {
    if !kept.is_some_and(|range| range.holds(at, len)) {
        *kept = Some(covering(book, at, len).ok_or(refusal)?);
    }
    Ok(())
}

/// Both ends of a compaction copy start an allocation of the title. The
/// destination was allocated with the compacted size the GPU reported; that
/// size is not checked again (the structure's real size is GPU-only).
pub(super) fn copy(dest: u64, source: u64) -> Result<(), (Refusal, &'static str)> {
    structure_bytes(dest).map_err(|refusal| (COPY_DEST, refusal.name()))?;
    structure_bytes(source).map_err(|refusal| (COPY_SOURCE, refusal.name()))?;
    Ok(())
}
