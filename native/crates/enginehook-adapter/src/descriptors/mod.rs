//! Seam `fill/descriptors`: the engine's per-draw descriptor table fill,
//! answered with one native `CopyDescriptors` per table.
//!
//! - Each call is redirected to [`fill_a`] / [`fill_b`].
//! - **Object**: up to 3 x 255 32-byte descriptors of one table in the identity heap's index
//!   space (CPU base + bias is the GPU handle the engine binds next).
//! - **Allocation**: none; the identity heap and the 3128 CPU heaps exist.
//! - **Completion**: the copy is complete when `CopyDescriptors` returns (CPU
//!   timeline); the table slot is reused only after the engine retires the
//!   frame arena block that holds it.
//! - **Failure**: a source or table outside the handle model, or the fill
//!   entries reached other than through the three calls
//!   (`descriptor-raw-write`): named refusal and `STRICT STOP`.
//! - **Shared tables**: one batch a table, where the title makes one `CopyDescriptorsSimple` a
//!   record. The two builders that fill one on first use come through [`shared`]: one writer a
//!   table. The single stores into those tables stay the title's own copies.
//!
//! The node builders stay the engine's own (called exactly where the filler
//! calls them); only the raw 32-byte store becomes the native copy.

pub mod arena_census;
pub mod arena_rows;
pub mod constants;
mod convert;
pub mod frame_pools;
mod install;
pub mod pool;
pub mod pool_census;
pub mod regions;
pub mod shared;
#[cfg(test)]
mod tests_arena;
#[cfg(test)]
mod tests_arena_census;
#[cfg(test)]
mod tests_constants;
#[cfg(test)]
mod tests_convert;
#[cfg(test)]
mod tests_frame_pools;
#[cfg(test)]
mod tests_pool;
#[cfg(test)]
mod tests_pool_census;
#[cfg(test)]
#[path = "tests/shared.rs"]
mod tests_shared;
pub mod walk;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::descriptor::fill::FillBatch;
use enginehook_telemetry::count;

pub use install::{install, install_table};
pub use install::audit;
use walk::{Builders, Layout, Sink, shared_counts, shared_table, table_counts, walk};

/// Seam of the three table fills.
pub const SEAM: &str = "fill/descriptors";

enginehook_telemetry::counters! {
    pub REQUESTS = "fill/descriptors/requests";
    pub APPLIED = "fill/descriptors/applied";
    pub REFUSED = "fill/descriptors/refused";
}

/// A fill entry reached other than through the three redirected calls.
pub const RAW_WRITE: Refusal = Refusal::new("descriptor-raw-write");
/// A fill hook ran before the install recorded its facts.
pub const NOT_INSTALLED: Refusal = Refusal::new("descriptor-fill-not-installed");

/// The verified site facts the hooks read.
pub(crate) struct Facts {
    pub layout: Layout,
    pub a: Builders,
    pub b: Builders,
    pub shared: shared::Shared,
}

pub(crate) static FACTS: OnceLock<Facts> = OnceLock::new();

impl Sink for FillBatch {
    #[inline]
    fn push(&mut self, slot: u32, source: usize) -> Result<(), &'static str> {
        FillBatch::push(self, slot, source)
    }
}

/// One table fill: walk the engine's stream into one batch, one copy.
///
/// # Safety
/// The call site's arguments: a live fill object, its stream, the table base.
unsafe fn fill(layout: &Layout, builders: &Builders, obj: *mut u8, stream: *const u8, table: usize) {
    enginehook_telemetry::count_hot!(REQUESTS);
    let result = FillBatch::new(table).and_then(|mut batch| {
        // SAFETY: by this function's contract.
        unsafe { walk(layout, builders, obj, stream, table_counts(stream), &mut batch) }?;
        batch.submit()
    });
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(APPLIED),
        Err(shape) => {
            count!(REFUSED);
            refuse_fill(shape, table)
        }
    }
}

/// The measuring build's form before: one copy a record, each under its own
/// slot's lock.
struct Singles {
    table: usize,
}

impl Sink for Singles {
    fn push(&mut self, slot: u32, source: usize) -> Result<(), &'static str> {
        use enginehook_d3d12::descriptor::{fill::NO_IDENTITY, identity, resolve::TYPE_VIEWS, write};
        let heap = identity::get().ok_or(NO_IDENTITY)?;
        write::copy_simple(heap.device(), 1, self.table + 32 * slot as usize, source, TYPE_VIEWS)
    }
}

pub extern "system" fn fill_shared(obj: *mut u8, set: *const u8) {
    enginehook_telemetry::count_hot!(REQUESTS);
    let facts = facts();
    // SAFETY: the replaced function's own arguments.
    let (stream, table) = unsafe { shared_table(set) };
    // SAFETY: as above; the stream is the record's own.
    let counts = unsafe { shared_counts(stream) };
    let result = if enginehook_telemetry::ab_on!("shared-table-batch", true) {
        FillBatch::new(table).and_then(|mut batch| {
            // SAFETY: the engine's live object and stream, as above.
            unsafe { walk(&facts.layout, &facts.a, obj, stream, counts, &mut batch) }?;
            batch.submit_shared()
        })
    } else {
        // SAFETY: as above.
        unsafe { walk(&facts.layout, &facts.a, obj, stream, counts, &mut Singles { table }) }
    };
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(APPLIED),
        Err(shape) => {
            count!(REFUSED);
            refuse_fill(shape, table)
        }
    }
}

/// The fill stop, with the table address and the identity heap's range.
#[cold]
#[inline(never)]
fn refuse_fill(shape: &'static str, table: usize) -> ! {
    use enginehook_contract::refusal::{Value, hex, stop_with};
    let (base, count) = enginehook_d3d12::descriptor::identity::get().map_or((0, 0), |heap| heap.plan().range());
    let frames = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        SEAM,
        Refusal::new(shape),
        &[
            ("table", hex(table as u64)),
            ("heap_base", hex(base as u64)),
            ("heap_descriptors", Value::U(u64::from(count))),
            ("offset", Value::I(table as i64 - base as i64)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}

fn facts() -> &'static Facts {
    FACTS.get().unwrap_or_else(|| stop(SEAM, NOT_INSTALLED))
}

pub extern "system" fn fill_a(obj: *mut u8, stream: *const u8, table: usize) {
    let facts = facts();
    // SAFETY: the redirected call's own arguments.
    unsafe { fill(&facts.layout, &facts.a, obj, stream, table) }
}

pub extern "system" fn fill_b(obj: *mut u8, stream: *const u8, table: usize) {
    let facts = facts();
    // SAFETY: as [`fill_a`].
    unsafe { fill(&facts.layout, &facts.b, obj, stream, table) }
}

/// The fill entries' tripwire: the raw filler is never run.
pub extern "system" fn raw_fill_tripwire() -> ! {
    stop(SEAM, RAW_WRITE)
}

