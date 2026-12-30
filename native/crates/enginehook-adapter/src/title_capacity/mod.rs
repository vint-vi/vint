//! Seams `capacity/record-pool`, `capacity/instance-list`,
//! `capacity/persistent-descriptors` and `capacity/job-contexts`: four fixed
//! capacities of the title that dense scenes or a busy processor fill, raised
//! at the engine decisions that size them; and `capacity/node-arena`, one that
//! a flavour with a shorter view heap lowers.
//!
//! - **Record pool** (48-byte draw-resource records): the arena layout sizes
//!   it from the title configuration (`cfg+0x18` records x 48) and carves it
//!   at the end of R4. The count row doubles that read (checked against the
//!   title's count, else [`CONFIG`]); the R4 row grows R4 by the same bytes
//!   rounded to granules, so the layout's own R4 check keeps the title's
//!   slack. The allocator's null hand-back (no record left: the title writes
//!   48 bytes at address 0x10) stops by name ([`POOL_FULL`]).
//! - **Instance list**: a static object of the image. Every rip-relative
//!   reference into it is aimed at one host block of the same layout with the
//!   larger array; the list descriptor's capacity field gets the new count;
//!   the cursor stays in the image. The append stops by name ([`LIST_FULL`])
//!   on a slot at or past the array's end, before the title writes it.
//! - **Persistent descriptors** (32-byte slots of the placed heap's first
//!   region): two reads of the configured count size the region and thread its
//!   free list; both rows scale the count by the same factor. The allocator's
//!   null hand-back (no slot left: its title callers write through it) stops
//!   by name (`slots`).
//! - **Node arena** (128 KiB blocks of tables and per-draw data; each takes
//!   4,096 slots of the placed heap): the three reads of the configured block
//!   count become the count that fits, only in a flavour whose heap does not
//!   hold the title's (`blocks`).
//! - **Job batch contexts** (38,496 bytes each, one for every batch of a
//!   parallel loop in flight): the pool maker asks the title configuration for
//!   their number, once at boot. The row turns that call into a constant. With
//!   no context free the title itself breaks, as before.
//!
//! No switch: the table is installed whole or refused.

pub mod blocks;
mod install;
pub mod plan;
pub mod slots;
pub mod stubs;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};

pub use install::{audit, install, install_table};

/// The record pool's seam.
pub const SEAM_RECORDS: &str = "capacity/record-pool";
/// The instance list's seam.
pub const SEAM_LIST: &str = "capacity/instance-list";
/// The persistent descriptor slots' seam.
pub const SEAM_DESCRIPTORS: &str = "capacity/persistent-descriptors";
/// The job batch contexts' seam.
pub const SEAM_JOBS: &str = "capacity/job-contexts";

/// The node arena blocks' seam.
pub const SEAM_ARENA: &str = "capacity/node-arena";

pub const BAD_TABLE: Refusal = Refusal::new("title-capacity-site-table");
pub const BAD_IMAGE: Refusal = Refusal::new("title-capacity-image-mismatch");
pub const BAD_ROW: Refusal = Refusal::new("title-capacity-site-row");
pub const BAD_BYTES: Refusal = Refusal::new("title-capacity-site-bytes");
pub const NO_ROOM: Refusal = Refusal::new("title-capacity-no-near-block");
pub const REACH: Refusal = Refusal::new("title-capacity-reference-reach");
pub const PATCH_FAILED: Refusal = Refusal::new("title-capacity-patch-failed");
/// The configured record count is not the one the R4 grow was sized for.
pub const CONFIG: Refusal = Refusal::new("record-pool-config");
/// The record pool has no record left.
pub const POOL_FULL: Refusal = Refusal::new("record-pool-exhausted");
/// The instance list has no slot left.
pub const LIST_FULL: Refusal = Refusal::new("instance-list-full");

/// What the stops report, set by `install` before any byte is patched.
static RECORDS: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicU64 = AtomicU64::new(0);
static ARRAY: AtomicU64 = AtomicU64::new(0);
static STRIDE: AtomicU64 = AtomicU64::new(1);

pub(super) fn set_facts(records: u32, entries: u32, entry_bytes: u32, array: usize) {
    STRIDE.store(u64::from(entry_bytes.max(1)), Ordering::Release);
    RECORDS.store(u64::from(records), Ordering::Release);
    ENTRIES.store(u64::from(entries), Ordering::Release);
    ARRAY.store(array as u64, Ordering::Release);
}

/// Reached from the layout's count stub: the configured count differs from
/// the row's.
pub extern "system" fn record_config(records: u64, expected: u64) -> ! {
    stop_with(
        SEAM_RECORDS,
        CONFIG,
        &[("records", Value::U(records & 0xFFFF_FFFF)), ("expected", Value::U(expected & 0xFFFF_FFFF))],
    )
}

/// Reached from the allocator's stub with no record left.
pub extern "system" fn record_pool_full() -> ! {
    let frames = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        SEAM_RECORDS,
        POOL_FULL,
        &[("records", Value::U(RECORDS.load(Ordering::Acquire))), ("title_frames", Value::Show(&frames))],
    )
}

/// Reached from the append's stub with the slot it was handed.
pub extern "system" fn instance_list_full(slot: u64) -> ! {
    let array = ARRAY.load(Ordering::Acquire);
    let frames = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        SEAM_LIST,
        LIST_FULL,
        &[
            ("entries", Value::U(ENTRIES.load(Ordering::Acquire))),
            ("slot_index", Value::U(slot.wrapping_sub(array) / STRIDE.load(Ordering::Acquire))),
            ("slot", hex(slot)),
            ("array", hex(array)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}
