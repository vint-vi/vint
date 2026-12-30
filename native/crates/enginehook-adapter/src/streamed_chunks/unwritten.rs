//! Blocks the engine asks only to place a GPU texture in.
//!
//! `ExternalAllocationsStore` gives the engine memory it asks itself, through
//! an engine function. Five of its callers ask a block for one purpose: its
//! address is the placement of a texture the GPU (or, for the Bink planes,
//! this port's own plane memory) fills. The texture creates make their own
//! native resource and ignore the address, so nothing ever writes or reads the
//! block. It gets a token of the GPU chunks' space ([`super::gpu`]) with no
//! memory at all behind it: the engine's bookkeeping works on the number, any
//! access through it faults at the instruction.
//!
//! - The five calls go to [`unwritten_block_ask`], which states the purpose
//!   for the one slot the engine takes under it.
//! - The slot take (one call, on the path of every ask of the store) goes to
//!   [`external_slot_taken`], which notes the purpose of the slot or clears
//!   what its last holder left. It runs before the record is published, so
//!   before the streaming pass asks the block's memory.
//! - The map ask of a record of that store ([`super::chunk_map_alloc`])
//!   reads the purpose by the record's slot ([`is_unwritten`]).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_telemetry::count;

use super::SEAM;

/// A stated ask whose block kind is not 3 (class B): the engine would give it
/// ordinary object memory.
pub const FLAG: Refusal = Refusal::new("unwritten-block-flag");
/// A stated ask under which the engine took no slot of the store.
pub const NO_SLOT: Refusal = Refusal::new("unwritten-block-no-slot");
/// A stated ask inside another.
pub const NESTED: Refusal = Refusal::new("unwritten-block-nested");
const NOT_INSTALLED: Refusal = Refusal::new("unwritten-block-not-installed");

/// The slot bits of a handle.
const SLOT_MASK: u32 = 0x3F_FFFF;
/// The record id bits.
const ID_MASK: u32 = 0x0FFF_FFFF;
/// The block kind the store answers with class B.
const KIND_GPU: u32 = 3;

/// What the `external-slot` row states about the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    /// The store's vtable, image-relative.
    pub store_vtable: usize,
    /// The dword of the module object its record ids start at.
    pub first_id_offset: usize,
}

/// The facts with the absolute vtable.
static FACTS: OnceLock<Facts> = OnceLock::new();
static ASK: AtomicUsize = AtomicUsize::new(0);
static TAKE_SLOT: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_ask(address: usize) {
    ASK.store(address, Ordering::Release);
}

pub(super) fn set_slot(address: usize, image_base: usize, facts: Facts) {
    let _ = FACTS.set(Facts { store_vtable: image_base + facts.store_vtable, ..facts });
    TAKE_SLOT.store(address, Ordering::Release);
}

/// The slots whose block is a placement only. A block ask is rare (a few a
/// second while clothes or a film load): an ordinary set.
#[derive(Default)]
pub(super) struct Slots(BTreeSet<u32>);

impl Slots {
    /// Notes the purpose of a slot just taken; a slot whose last holder was a
    /// placement and whose new one is not is cleared.
    pub(super) fn taken(&mut self, slot: u32, unwritten: bool) {
        if unwritten {
            self.0.insert(slot);
        } else {
            self.0.remove(&slot);
        }
    }

    pub(super) fn holds(&self, slot: u32) -> bool {
        self.0.contains(&slot)
    }
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots(BTreeSet::new()));

#[derive(Clone, Copy, PartialEq, Eq)]
enum Statement {
    None,
    Stated,
    Taken,
}

thread_local! {
    static STATEMENT: Cell<Statement> = const { Cell::new(Statement::None) };
    /// The map being asked on this thread is of an unwritten block.
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `body` (the engine's ask) with the purpose stated for the one slot
/// taken under it.
pub(super) fn stated<R>(kind: u32, body: impl FnOnce() -> R) -> Result<R, Refusal> {
    if kind & 0xFF != KIND_GPU {
        return Err(FLAG);
    }
    if STATEMENT.with(|s| s.replace(Statement::Stated)) != Statement::None {
        return Err(NESTED);
    }
    let out = body();
    if STATEMENT.with(|s| s.replace(Statement::None)) == Statement::Taken { Ok(out) } else { Err(NO_SLOT) }
}

/// Whether the slot being taken on this thread is a stated ask's (once).
pub(super) fn take_statement() -> bool {
    STATEMENT.with(|s| {
        let stated = s.get() == Statement::Stated;
        if stated {
            s.set(Statement::Taken);
        }
        stated
    })
}

/// The store slot of a record id, given the store's first id.
pub(super) const fn slot_of(id: u32, first: u32) -> u32 {
    id.wrapping_sub(first) & ID_MASK & SLOT_MASK
}

/// Whether the record whose map is at `map` (its id is the dword before the
/// map) is an unwritten block of the store with `vtable`, module `module`.
///
/// # Safety
/// `map` is the live map of a streamer record, `module` its module object.
pub(super) unsafe fn is_unwritten(map: usize, vtable: usize, module: usize) -> bool {
    let Some(facts) = FACTS.get().filter(|facts| facts.store_vtable == vtable) else { return false };
    // SAFETY: by this function's contract; the offset is the row's.
    let (id, first) = unsafe { (((map - 8) as *const u32).read_unaligned(), ((module + facts.first_id_offset) as *const u32).read_unaligned()) };
    SLOTS.lock().unwrap_or_else(|p| p.into_inner()).holds(slot_of(id, first))
}

/// Runs `body` with every class-B chunk ask of this thread answered without
/// memory when `unwritten`.
pub(super) fn asking<R>(unwritten: bool, body: impl FnOnce() -> R) -> R {
    let before = ASKED.with(|a| a.replace(unwritten));
    let out = body();
    ASKED.with(|a| a.set(before));
    out
}

/// Whether the chunk asked now belongs to an unwritten block.
pub(super) fn asked() -> bool {
    ASKED.with(Cell::get)
}

type AskFn = extern "system" fn(u64, u64, u64, u64, u64) -> u64;
type TakeSlotFn = extern "system" fn(*mut u32, u64, u64) -> u8;

#[cold]
#[inline(never)]
fn stop(refusal: Refusal, size: u64, kind: u64) -> ! {
    stop_with(SEAM, refusal, &[("size", Value::U(size)), ("kind", Value::U(kind & 0xFF))])
}

/// The hook of the five calls of an engine function whose block is a texture
/// placement only. What the engine leaves in `rax` is handed on: a function
/// that fills its first argument may return it.
pub extern "system" fn unwritten_block_ask(handle: u64, size: u64, kind: u64, tag: u64, ttl: u64) -> u64 {
    count!(super::UNWRITTEN_ASKS, size as usize);
    let engine = ASK.load(Ordering::Acquire);
    if engine == 0 {
        stop(NOT_INSTALLED, size, kind);
    }
    // SAFETY: the engine function the verified rows call; same arguments.
    let engine = unsafe { std::mem::transmute::<usize, AskFn>(engine) };
    stated(kind as u32, || engine(handle, size, kind, tag, ttl)).unwrap_or_else(|refusal| stop(refusal, size, kind))
}

/// The engine's own slot take, then the slot's purpose.
pub extern "system" fn external_slot_taken(slot: *mut u32, size: u64, kind: u64) -> u8 {
    let engine = TAKE_SLOT.load(Ordering::Acquire);
    if engine == 0 {
        stop(NOT_INSTALLED, size, kind);
    }
    // SAFETY: the engine function the verified row calls; same arguments.
    let engine = unsafe { std::mem::transmute::<usize, TakeSlotFn>(engine) };
    let out = engine(slot, size, kind);
    // SAFETY: the caller's local the engine just wrote (a full pool traps
    // inside the engine's function).
    let taken = unsafe { slot.read_unaligned() } & SLOT_MASK;
    let unwritten = take_statement();
    SLOTS.lock().unwrap_or_else(|p| p.into_inner()).taken(taken, unwritten);
    out
}
