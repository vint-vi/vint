//! Levels the title gave up and the slot's texture still holds.
//!
//! A lowering keeps its texture: most raises that follow find their levels
//! there. What is held for nobody meanwhile stands in the book's one age list
//! beside dropped content, under one bound. Past it the oldest is made shorter:
//!
//! 1. [`list`] (render thread, in the block) files the lowering;
//! 2. the collector's bound chooses the oldest and [`post`]s the worker;
//! 3. [`make_some`] (worker) books the shorter texture and copies the levels
//!    the slot names, GPU to GPU on the copy queue;
//! 4. [`exchange`] (render thread, at the start of the next block) puts it in
//!    the slot's record and view once its copy is proven, and gives the longer
//!    one to the engine's deferred release. It never waits for the GPU.
//!
//! Every change of a slot is a block entry, on the thread and under the lock of
//! the exchange: it takes the filing out first ([`take_back`]), and by that ends
//! a shrink on its way. The slot still names the longer texture then: nothing is
//! read and nobody waits.
//!
//! The one change that is no block entry is the slot's last release, on any
//! thread, under the lock of its page record: the exchange holds that lock too.

use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_contract::plan::{Dimension, TexturePlan};
use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_core::resources::{GivenUp, Key, RETIRING, Replacement, STALE_KEY, Shrink, Taken};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::machine::memory::memory_detail::CacheReading;
use enginehook_d3d12::workers::{self, Job};
use enginehook_telemetry::reload::{self, Event, Op};
use enginehook_telemetry::{count, counters, timed};

use super::engine::Facts;
use super::finalise::slot as field;
use super::residency::{self, Current, card_bytes, host_top, tail_mask};
use super::sites::SEAM_STREAM;
use crate::device::{self, DeviceOwner};
use crate::texture::record::off;

counters! {
    // Changes of a slot after which its texture holds levels nobody wants
    // (units: their bytes).
    pub GIVEN_UP = "given-up/listed-bytes";
    // The same with too little to give back to be worth a copy (units: bytes).
    pub GIVEN_UP_SMALL = "given-up/small-bytes";
    // Shorter textures made and copied (units: their bytes).
    pub SHRINK_MADE = "given-up/made-bytes";
    // Exchanges (units: bytes the longer texture took more than the shorter).
    pub SHRINK_EXCHANGED = "given-up/exchanged-bytes";
    // Shrinks ended before their exchange, by what came between: the slot was
    // raised, lowered again, evicted, or its texture released.
    pub ENDED_RAISED = "given-up/ended-raised";
    pub ENDED_LOWERED = "given-up/ended-lowered-again";
    pub ENDED_EVICTED = "given-up/ended-evicted";
    pub ENDED_RELEASED = "given-up/ended-released";
    // The exchange found the slot released or another texture in its record.
    pub ENDED_SLOT = "given-up/ended-slot-gone";
    // The worker found the longer texture gone.
    pub ENDED_SOURCE = "given-up/ended-texture-gone";
    // Blocks that exchanged something (units: exchanges).
    pub EXCHANGE_BLOCKS = "given-up/blocks-exchanging";
    // Blocks that found shorter textures waiting, timed.
    pub EXCHANGE_TIME = "given-up/exchange-time";
    // Exchanges left for the next block: the copy still runs, or a change of
    // the slot is on its way.
    pub EXCHANGE_COPYING = "given-up/exchange-copying";
    pub EXCHANGE_PENDING = "given-up/exchange-pending";
}

/// The filing stands, slot and record agree, but the key map does not name the
/// filed texture.
pub const SHRINK_KEY: Refusal = Refusal::new("texture-residency-shrink-key");
/// The shorter texture lacks a level the slot's view names.
pub const SHRINK_LEVELS: Refusal = Refusal::new("texture-residency-shrink-levels");
/// The slot record's `+0x10 & 4` is set ([`residency::OWNED`]): the engine's
/// release of its texture would take the console address arm.
pub const SHRINK_OWNED: Refusal = Refusal::new("texture-residency-shrink-owned");

/// Levels of fewer bytes are left out: they would be six shrinks of ten and
/// give back 72 MiB (replay of a recorded city flight).
pub const LEAST: u64 = 64 << 10;

/// The bytes a texture of `held` bytes with `plan`'s chain from `from` gives
/// back when only the chain from `to` stays: by the share of its blocks, the
/// rest placed as it is. Pure.
pub fn given_bytes(plan: &TexturePlan, block: u32, from: u32, to: u32, held: u64) -> u64 {
    let mips = u32::from(plan.shape.mips);
    if to <= from || to >= mips {
        return 0;
    }
    let block = block.max(1);
    let blocks = |first: u32| -> u64 {
        let of = |mip: u32| {
            let side = |extent: u32| u64::from((extent >> mip).max(1).div_ceil(block));
            let depth = if plan.shape.dimension == Dimension::Texture3D { (plan.shape.depth_or_array >> mip).max(1) } else { 1 };
            side(plan.shape.width) * side(plan.shape.height) * u64::from(depth)
        };
        (first..mips).map(of).sum()
    };
    let place = if held.is_multiple_of(64 << 10) { 64 << 10 } else { 4 << 10 };
    let stays = (u128::from(held) * u128::from(blocks(to)) / u128::from(blocks(from))) as u64;
    held.saturating_sub(stays.next_multiple_of(place))
}

/// Exchanges in one block at most: about 0.1 ms. After a cut several hundred
/// textures are made shorter at once.
pub const EXCHANGES: usize = 32;

/// Textures made shorter between two submits.
const BATCH: usize = 32;

/// The slot a filing is of.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// Index in the slot table, texture record, address of the page record.
    pub slot: u16,
    pub record: usize,
    pub page: usize,
    pub streams: u32,
}

/// The slot of the texture `now` names `plan`'s chain from `want` on: the
/// levels above are given up from this moment.
pub(super) fn list(owner: &DeviceOwner, place: Place, now: Current, plan: &TexturePlan, block: u32, want: u32) {
    let held = card_bytes(owner, now.key);
    let top = host_top(plan, block, want);
    let bytes = given_bytes(plan, block, now.top, top, held);
    if bytes < LEAST {
        take_back(owner, now.key, Change::Lowered);
        if bytes != 0 {
            count!(GIVEN_UP_SMALL, bytes);
        }
        return;
    }
    let Place { slot, record, page, streams } = place;
    let up = GivenUp { slot, record, page, raw: now.raw, plan: *plan, from: now.top, top, want, streams, bytes, leaves: held - bytes };
    ended(owner, owner.book().give_up(now.key, up), Change::Lowered);
    count!(GIVEN_UP, bytes);
}

/// What takes a filing out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Raised,
    Lowered,
    Evicted,
    Released,
}

/// The slot changes, or lets go of the texture `key`: nothing of it is given up
/// any more, and a shrink on its way ends.
pub(super) fn take_back(owner: &DeviceOwner, key: Key, change: Change) {
    ended(owner, owner.book().take_back(key), change);
}

fn ended(owner: &DeviceOwner, taken: Option<Taken>, change: Change) {
    match taken {
        None | Some(Taken::Listed) => return,
        Some(Taken::Started) => {}
        Some(Taken::Made(new)) => residency::unbook(owner, new.key, new.raw),
    }
    match change {
        Change::Raised => count!(ENDED_RAISED),
        Change::Lowered => count!(ENDED_LOWERED),
        Change::Evicted => count!(ENDED_EVICTED),
        Change::Released => count!(ENDED_RELEASED),
    }
}

/// The worker's job is queued or running.
static POSTED: AtomicBool = AtomicBool::new(false);

struct ShrinkJob;

impl Job for ShrinkJob {
    fn run(self) {
        let Some(owner) = device::owner() else {
            POSTED.store(false, Ordering::SeqCst);
            return;
        };
        loop {
            while make_some(owner) {}
            POSTED.store(false, Ordering::SeqCst);
            // A choice that saw the job still posted is served here.
            if !owner.book().shrinks_waiting() || POSTED.swap(true, Ordering::SeqCst) {
                return;
            }
        }
    }
}

/// Has the chosen textures made shorter. The collector thread, after each bound.
pub(in crate::dstorage) fn post(owner: &DeviceOwner) {
    if owner.book().shrinks_waiting()
        && !POSTED.swap(true, Ordering::SeqCst)
        && !workers::shared().is_ok_and(|pool| pool.post_background(ShrinkJob).is_ok())
    {
        // The pool's queue is full: the next collect posts again.
        POSTED.store(false, Ordering::SeqCst);
    }
}

/// Makes the next chosen textures shorter, at most [`BATCH`]; false when none is left.
fn make_some(owner: &DeviceOwner) -> bool {
    let mut made = Vec::with_capacity(BATCH);
    while made.len() < BATCH
        && let Some(shrink) = owner.book().next_shrink()
    {
        match make(owner, &shrink) {
            Ok(new) => made.push((shrink, new)),
            Err(refusal) => refuse("make", refusal, Some(&shrink)),
        }
    }
    if made.is_empty() {
        return false;
    }
    // Submitted before anyone hears of them: the exchange looks at their
    // proofs on the render thread, and a proof nobody submitted would make it
    // submit.
    if let Err(refusal) = owner.book().backend().uploader().submit_open() {
        refuse("submit", refusal, None);
    }
    for (shrink, new) in made {
        let stands = owner.book().shrunk(&shrink, new);
        match new {
            Some(_) if stands => count!(SHRINK_MADE, shrink.up.leaves),
            // Its slot changed meanwhile, and counted that.
            Some(new) => residency::unbook(owner, new.key, new.raw),
            None => count!(ENDED_SOURCE),
        }
    }
    true
}

/// The shorter texture with its levels' copy recorded, under the name of the
/// same content; `None` when the longer one was released meanwhile.
fn make(owner: &DeviceOwner, shrink: &Shrink) -> Result<Option<Replacement>, Refusal> {
    let up = &shrink.up;
    let (key, raw) = residency::book_chain(owner, &up.plan, up.top)?;
    let from = Current { raw: up.raw, key: shrink.key, top: up.from };
    let copied = residency::retain(owner, from, key, up.top, up.want, u32::from(up.plan.shape.mips)).and_then(|_| {
        let content = owner.book().with(shrink.key, |host, _| match host {
            HostResource::Texture(t) => t.resident().content(),
            _ => None,
        })?;
        owner.book().with(key, |host, _| {
            if let (HostResource::Texture(t), Some(content)) = (host, content) {
                t.resident().name(content);
            }
        })
    });
    match copied {
        Ok(()) => Ok(Some(Replacement { key, raw })),
        Err(why) => {
            residency::unbook(owner, key, raw);
            // The engine let go of it while the worker came: by design.
            if why == STALE_KEY || why == RETIRING { Ok(None) } else { Err(why) }
        }
    }
}

/// What the exchange found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// The slot names the shorter texture now.
    Exchanged,
    /// The slot was released, or its record holds another texture.
    Gone,
    /// A change of the slot is flushed and its block not run: that decides.
    Pending,
    /// The copy is not proven yet.
    Copying,
    /// Somebody took the filing out meanwhile, and the shorter texture with it.
    Taken,
}

/// Exchanges the shorter textures whose copies are proven, at most
/// [`EXCHANGES`]. The start of every block.
///
/// # Safety
/// The facts name the engine's tables and functions; the caller holds the
/// drain lock.
pub(super) unsafe fn exchange(f: &Facts, owner: &DeviceOwner) {
    if owner.book().made_len() == 0 {
        return;
    }
    timed!(EXCHANGE_TIME);
    // SAFETY: by this function's contract.
    if let Err((shrink, refusal)) = unsafe { exchange_made(f, owner) } {
        refuse("exchange", refusal, Some(&shrink));
    }
}

/// # Safety
/// As [`exchange`].
unsafe fn exchange_made(f: &Facts, owner: &DeviceOwner) -> Result<usize, (Shrink, Refusal)> {
    let mut exchanged = 0;
    for (shrink, new) in owner.book().made_shrinks(EXCHANGES) {
        // SAFETY: by this function's contract.
        match unsafe { exchange_one(f, owner, &shrink, new) }.map_err(|refusal| (shrink, refusal))? {
            Found::Exchanged => exchanged += 1,
            Found::Gone => {
                residency::unbook(owner, new.key, new.raw);
                count!(ENDED_SLOT);
            }
            Found::Pending => count!(EXCHANGE_PENDING),
            Found::Copying => count!(EXCHANGE_COPYING),
            Found::Taken => {}
        }
    }
    if exchanged != 0 {
        count!(EXCHANGE_BLOCKS, exchanged);
    }
    Ok(exchanged)
}

/// # Safety
/// As [`exchange`].
unsafe fn exchange_one(f: &Facts, owner: &DeviceOwner, shrink: &Shrink, new: Replacement) -> Result<Found, Refusal> {
    let up = &shrink.up;
    let mips = u32::from(up.plan.shape.mips);
    let proof = match residency::resident(owner, new.key, tail_mask(up.want, mips)) {
        Ok(proof) => proof.ok_or(SHRINK_LEVELS)?,
        Err(why) if why == STALE_KEY || why == RETIRING => return Ok(Found::Taken),
        Err(why) => return Err(why),
    };
    if !owner.book().backend().proofs().reached(&proof)? {
        return Ok(Found::Copying);
    }
    // SAFETY: by this function's contract; the slot table lives as long as the
    // engine drains.
    let slot = unsafe { ((f.slot_table as *const usize).read() + 16 * usize::from(up.slot)) as *const u8 };
    let old = Current { raw: up.raw, key: shrink.key, top: up.from };
    let word = {
        // SAFETY: by this function's contract, inside the drain lock.
        let _page = unsafe { f.lock_page(up.page) };
        // SAFETY: a slot of the live table.
        let named = unsafe { slot.add(field::RECORD).cast::<usize>().read() } == up.record;
        // SAFETY: as above.
        if named && unsafe { slot.add(field::PENDING_UP).cast::<u16>().read() } != 0 {
            return Ok(Found::Pending);
        }
        // Taken after the record was read: the engine releases a record's
        // texture (which takes the filing out) before it frees the record, so
        // a filing that still stood means the record is the one it was of,
        // and only a holder of this lock can take it from the slot.
        if !owner.book().take_made(shrink) {
            return Ok(Found::Taken);
        }
        let rec = up.record as *mut u8;
        // SAFETY: the slot's live record, by the lines above.
        if !named || unsafe { rec.add(off::RESOURCE).cast::<usize>().read_unaligned() } != up.raw {
            return Ok(Found::Gone);
        }
        if owner.keys().get(up.raw) != Some(shrink.key) {
            return Err(SHRINK_KEY);
        }
        // SAFETY: as above.
        unsafe { residency::unowned(rec) }.map_err(|_| SHRINK_OWNED)?;
        // SAFETY: a slot of the live table.
        let state = unsafe { slot.add(field::STAGED).read().min(slot.add(field::CLAMP).read()) };
        let mip = match state {
            0 => mips - 1,
            state => up.streams.checked_sub(u32::from(state)).ok_or(SHRINK_LEVELS)?,
        };
        if mip < up.want {
            return Err(SHRINK_LEVELS);
        }
        // SAFETY: the slot's live record, writable under both locks.
        unsafe {
            let word = residency::swap(owner, rec, Some(old), new.raw)?;
            super::slot_view::write(owner, rec, mip)?;
            word
        }
    };
    let before = card_bytes(owner, shrink.key);
    let after = card_bytes(owner, new.key);
    // SAFETY: the engine function; the view names the shorter texture now.
    unsafe { residency::release_replaced(owner, f.replace(), word) }?;
    count!(SHRINK_EXCHANGED, before.saturating_sub(after));
    if reload::on() {
        reload::record(Event {
            to: up.streams.saturating_sub(up.want) as u8,
            who: slot as u64,
            what: new.raw as u64,
            a: before,
            b: after,
            d: up.raw as u64,
            ..Event::new(Op::Shrunk)
        });
    }
    Ok(Found::Exchanged)
}

/// A shrink's stop, with the slot and the texture it was of. Cold.
#[cold]
#[inline(never)]
fn refuse(step: &'static str, refusal: Refusal, shrink: Option<&Shrink>) -> ! {
    count!(super::STREAM_REFUSED);
    let up = shrink.map(|s| s.up);
    let of = |read: fn(&GivenUp) -> u64| up.as_ref().map_or(0, read);
    stop_with(
        SEAM_STREAM,
        refusal,
        &[
            ("shrink", Value::Name(step)),
            ("slot_index", Value::U(of(|u| u64::from(u.slot)))),
            ("record", Value::Hex(of(|u| u.record as u64))),
            ("page", Value::Hex(of(|u| u.page as u64))),
            ("texture", Value::Hex(of(|u| u.raw as u64))),
            ("starts_at", Value::U(of(|u| u64::from(u.from)))),
            ("shorter_at", Value::U(of(|u| u64::from(u.top)))),
            ("slot_names_from", Value::U(of(|u| u64::from(u.want)))),
            ("streams", Value::U(of(|u| u64::from(u.streams)))),
        ],
    )
}

/// The rows of the memory breakdown: dropped content kept for its next ask,
/// and levels held for nobody.
pub(crate) fn rows() -> Vec<CacheReading> {
    let Some(owner) = device::owner() else { return Vec::new() };
    let book = owner.book();
    let (textures, in_flight) = book.given_up_len();
    let note = format!("replacements={in_flight} waiting={}", book.made_len());
    vec![
        CacheReading { name: "retained", count: book.retained_len() as u64, bytes: book.retained_bytes(), note: String::new() },
        CacheReading { name: "given-up", count: textures as u64, bytes: book.given_up_bytes(), note },
    ]
}

#[cfg(test)]
#[path = "tests_given_up.rs"]
mod tests;
#[cfg(test)]
#[path = "tests_shrink.rs"]
mod tests_shrink;
