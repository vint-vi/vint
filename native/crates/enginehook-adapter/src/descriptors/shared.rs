//! The title's shared tables have one writer (seam `fill/descriptors`).
//!
//! The title keeps 62 binding sets that every recording thread may use. The first
//! draw that needs one in a frame fills it:
//! `if flag == 0 { set constants; fill; write the constants block; } flag = 1`,
//! with plain loads and stores and nothing between two threads. A second recorder
//! that read the flag before the first one's store fills the table again, and the
//! first one's list, which reads it, may be with the card by then: the title hands
//! a list on as soon as its own recorder is done.
//!
//! The four calls of those two builders are redirected here. A table has one
//! lock, held from before the look at the flag to after its store, across the
//! fill ([`fill_shared_once`]) and, where the table has one, the constants
//! block ([`shared_block`]). Who finds the flag set writes nothing: it only
//! lets the title's node builders run for its own context, as the fill does,
//! and leaves out the block. The title then stores the flag once more and
//! binds the table.
//!
//! The third user keeps the entry replacement, [`super::fill_shared`].

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use enginehook_contract::refusal::{Refusal, stop};
#[cfg(feature = "telemetry")]
use enginehook_d3d12::descriptor::shared_census as census;

use super::walk::{shared_counts, shared_table, walk};

/// Tables of the title, two sets of each.
pub const TABLES: usize = 62;

/// A builder filled a set that is not one of the title's tables.
const UNKNOWN: &str = "shared-table-unknown";
/// A hook ran before the install recorded its facts.
const NOT_INSTALLED: Refusal = Refusal::new("shared-table-not-installed");

/// The constants block's writer: `(context, table's record, 0)`.
pub type Block = unsafe extern "system" fn(*mut u8, *const u8, usize);

/// Addresses read out of the verified instructions of the two builders.
#[derive(Clone, Copy, Debug)]
pub struct Shared {
    /// `[[record; 2]; 62]`.
    pub tables: usize,
    /// A byte a table: bit 0 is set when it is filled for the frame.
    pub flags: usize,
    /// Holds the address of the bitmap of tables with a constants block.
    pub blocks: usize,
    pub block: Block,
}

impl Shared {
    /// The table `set` is one of the two records of.
    ///
    /// # Safety
    /// `tables` is the title's live array.
    pub(super) unsafe fn index(&self, set: *const u8) -> Option<usize> {
        // SAFETY: by this function's contract; the title writes it at start.
        let tables = unsafe { &*(self.tables as *const [[usize; 2]; TABLES]) };
        tables.iter().position(|two| two.contains(&(set as usize)))
    }

    /// # Safety
    /// `flags` is the title's live array and `index` below [`TABLES`].
    pub(super) unsafe fn flag(&self, index: usize) -> &'static AtomicU8 {
        // SAFETY: by this function's contract; a byte has no alignment. The
        // title stores it with plain byte stores.
        unsafe { AtomicU8::from_ptr((self.flags + index) as *mut u8) }
    }

    /// Whether the title writes a constants block into the table after its
    /// fill (`[bitmap + 4 * (i >> 5)]`, bit `i & 31`; made once at start).
    ///
    /// # Safety
    /// `blocks` is the title's live pointer and `index` below [`TABLES`].
    pub(super) unsafe fn has_block(&self, index: usize) -> bool {
        // SAFETY: by this function's contract.
        let bits = unsafe { *(self.blocks as *const *const u32) };
        // SAFETY: as above: a bit a table.
        unsafe { *bits.add(index >> 5) >> (index & 31) & 1 != 0 }
    }
}

static ONE_WRITER: [Mutex<()>; TABLES] = [const { Mutex::new(()) }; TABLES];

/// What this thread's fill left for the call of the constants block.
enum Turn {
    None,
    /// It is the writer of the table `.0` and holds its lock.
    Writing(usize, MutexGuard<'static, ()>),
    /// Another thread wrote the table.
    Written,
}

thread_local! {
    static TURN: Cell<Turn> = const { Cell::new(Turn::None) };
}

fn facts() -> Shared {
    super::FACTS.get().unwrap_or_else(|| stop(super::SEAM, NOT_INSTALLED)).shared
}

fn lock(index: usize) -> MutexGuard<'static, ()> {
    #[cfg(feature = "telemetry")]
    {
        if let Ok(guard) = ONE_WRITER[index].try_lock() {
            return guard;
        }
        census::waited(index);
    }
    ONE_WRITER[index].lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes the records of a walk made for its node builders only.
#[cfg(not(feature = "telemetry"))]
struct Unwritten;

#[cfg(not(feature = "telemetry"))]
impl super::walk::Sink for Unwritten {
    fn push(&mut self, _slot: u32, _source: usize) -> Result<(), &'static str> {
        Ok(())
    }
}

/// Builds the dirty nodes of `obj` that `set` names, as a fill does, and
/// writes nothing into the table. In the measuring build it answers how many
/// records differ from the table's, and the last such slot.
///
/// # Safety
/// The redirected call's own arguments.
unsafe fn build_only(obj: *mut u8, set: *const u8) -> Result<(u32, u32), &'static str> {
    let facts = super::facts();
    // SAFETY: by this function's contract.
    let (stream, _table) = unsafe { shared_table(set) };
    // SAFETY: as above; the stream is the record's own.
    let counts = unsafe { shared_counts(stream) };
    #[cfg(not(feature = "telemetry"))]
    let mut sink = Unwritten;
    #[cfg(feature = "telemetry")]
    let mut sink = enginehook_d3d12::descriptor::fill::FillBatch::new(_table)?;
    // SAFETY: the engine's live object and stream, as above.
    unsafe { walk(&facts.layout, &facts.a, obj, stream, counts, &mut sink) }?;
    #[cfg(not(feature = "telemetry"))]
    let differing = (0, 0);
    #[cfg(feature = "telemetry")]
    let differing = sink.differing();
    Ok(differing)
}

/// Replaces the fill call of the two builders.
pub extern "system" fn fill_shared_once(obj: *mut u8, set: *const u8) {
    let shared = facts();
    // SAFETY: the title's arrays (verified rows).
    let Some(index) = (unsafe { shared.index(set) }) else {
        super::refuse_fill(UNKNOWN, set as usize);
    };
    #[cfg(feature = "telemetry")]
    if !enginehook_telemetry::ab_on!("shared-table-once", true) {
        return fill_as_the_title(obj, set, index);
    }
    // A turn is ended by the block's call; none is open here.
    TURN.set(Turn::None);
    let turn = lock(index);
    // SAFETY: the title's array, `index` below TABLES.
    let flag = unsafe { shared.flag(index) };
    if flag.load(Ordering::Acquire) & 1 != 0 {
        drop(turn);
        // SAFETY: the redirected call's own arguments.
        let _differing = unsafe { build_only(obj, set) }.unwrap_or_else(|shape| super::refuse_fill(shape, set as usize));
        #[cfg(feature = "telemetry")]
        census::second(index, false, _differing);
        TURN.set(Turn::Written);
        return;
    }
    super::fill_shared(obj, set);
    #[cfg(feature = "telemetry")]
    note_first(index, set);
    // SAFETY: as above.
    if unsafe { shared.has_block(index) } {
        TURN.set(Turn::Writing(index, turn));
    } else {
        // The fill's last unlock put its stores out before this one.
        flag.store(1, Ordering::Release);
        drop(turn);
    }
}

/// Replaces the call of the constants block's writer.
pub extern "system" fn shared_block(context: *mut u8, set: *const u8, zero: usize) {
    let shared = facts();
    let turn = TURN.replace(Turn::None);
    if matches!(turn, Turn::Written) {
        return;
    }
    // SAFETY: the redirected call's own function and arguments.
    unsafe { (shared.block)(context, set, zero) };
    if let Turn::Writing(index, _turn) = turn {
        // SAFETY: the title's array, `index` below TABLES.
        unsafe { shared.flag(index) }.store(1, Ordering::Release);
    }
}

#[cfg(feature = "telemetry")]
fn table_index(set: *const u8) -> Option<u32> {
    // SAFETY: the redirected call's own record.
    let (_, table) = unsafe { shared_table(set) };
    enginehook_d3d12::descriptor::identity::get()?.plan().index_of(table)
}

#[cfg(feature = "telemetry")]
fn note_first(index: usize, set: *const u8) {
    if let Some(at) = table_index(set) {
        census::first(index, at, enginehook_telemetry::frame_times::frame_index());
    }
}

/// The trial's other side: the title's own order, every fill written.
#[cfg(feature = "telemetry")]
fn fill_as_the_title(obj: *mut u8, set: *const u8, index: usize) {
    TURN.set(Turn::None);
    let frame = enginehook_telemetry::frame_times::frame_index();
    let second = table_index(set).is_some_and(|at| census::seen(index, at, frame));
    if second {
        // SAFETY: the redirected call's own arguments; the fill below finds
        // the nodes built.
        let differing = unsafe { build_only(obj, set) }.unwrap_or_else(|shape| super::refuse_fill(shape, set as usize));
        census::second(index, true, differing);
    } else {
        note_first(index, set);
    }
    super::fill_shared(obj, set);
}
