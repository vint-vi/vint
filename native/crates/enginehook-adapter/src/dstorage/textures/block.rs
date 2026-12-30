//! The drain's block completion (seam `content/texture-stream`), answered whole.
//!
//! Per job entry (`residency`): an upgrade books the texture of the new state, copies the mips
//! it keeps from the current one, asks the engine for its own read with its requests held
//! ([`super::capture`]) and loads the stored mips with DirectStorage ([`super::load`]); a
//! downgrade books the shorter chain and copies the mips it keeps; state 0 evicts. `entry[1]`
//! carries the replaced texture's key to the native finalise ([`super::finalise`]), which
//! releases it after the view names the new texture and zeroes the word, so the retire never
//! reaches the engine's phase B. Then the engine's tail: release this job's reservation (R1),
//! move the job to the done list, stamp the batch sequence.
//!
//! The engine addresses come from the site table (`textures::sites`), never
//! from literals here.


use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_telemetry::reload::{self, Event, Op};
use enginehook_telemetry::{count, timed};

use super::capture::engine_reads;
use super::engine::{DEVICE_MISSING, Facts, RING_BOUNDS, SLOT_UNCONSTRUCTED, facts};
use super::given_up::{Change, Place};
use super::load::{Dest, load_mips, name};
use super::sites::SEAM_STREAM;
use super::stream::{self, LayoutRecord, RECORD_BYTES, StreamPlan};
use crate::device;
use crate::texture::record::off;

/// Engine job fields.
mod job {
    pub const NEXT: usize = 0x00;
    pub const SEQ: usize = 0x58;
    pub const RING: usize = 0x60;
    pub const BEGIN: usize = 0x68;
    pub const END: usize = 0x6C;
    /// Large-allocation units, signed (the appender's write-back of its local copy
    /// of `+0x08..+0x23`; a downgrade subtracts).
    pub const LARGE_UNITS: usize = 0x20;
    /// Capacity in 64 KiB units.
    pub const CAPACITY: usize = 0x24;
    /// Entries appended (`+0x70 += 1`).
    pub const COUNT: usize = 0x70;
    /// Pool units of the last appended entry when non-zero.
    pub const POOL_UNITS: usize = 0x78;
    /// Net units: pool units + `LARGE_UNITS`; the flush charges it only when
    /// positive.
    pub const RESERVED: usize = 0x7C;
}

/// The ring entry's page record, `tag` (current) and `state` (wanted).
pub fn entry_parts(entry: u64) -> (usize, u32, u32) {
    ((entry & 0x1FFF_FFFF_FFFF_FFF8) as usize, (entry & 7) as u32, (entry >> 61) as u32)
}

/// What the block does for one entry, decided from the layout record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryWork {
    /// Downgrade or no change: the engine's clamp only; `staged` is the
    /// engine's slot `+0x0C` write (`state != 0 && max >= state`).
    Clamp { staged: Option<u8> },
    /// Upgrade: the read and the mips it fills.
    Read(stream::StreamRead),
}

/// Decides one entry, as the second loop of an engine function branches.
pub fn entry_work(record: &LayoutRecord, tag: u32, state: u32) -> Result<EntryWork, Refusal> {
    if tag >= state {
        let staged = (state != 0 && record.max() >= state).then_some(state as u8);
        return Ok(EntryWork::Clamp { staged });
    }
    let texture = stream::texture(record)?;
    match stream::plan(record, &texture, tag, state)? {
        StreamPlan::Read { read, .. } => Ok(EntryWork::Read(read)),
        StreamPlan::Clamp { .. } => Err(stream::STATE),
    }
}

/// The ring walk `BEGIN..END` (wrapping at `capacity`) ends only when both
/// indices are inside the ring.
pub fn ring_bounds(capacity: u32, begin: u32, end: u32) -> Result<(), Refusal> {
    if begin < capacity && end < capacity { Ok(()) } else { Err(RING_BOUNDS) }
}

/// The bytes the block returns to the streaming budget (R1): what this
/// job's flush charged, `+0x7C << 16` when positive, else nothing.
///
/// Engine: `+0x7C` is the job's net 64 KiB units, pool units (`>= 0`, negative
/// buckets masked) plus the signed `+0x20` that a downgrade decrements
/// (written back to `+0x08..+0x23`). The flush (sole caller of the reserve)
/// charges it only when positive.
///
/// Natively no arena holds streaming memory: the slot texture is booked
/// once at full chain, so this block returns the whole charge of a positive
/// job at once. A negative job was never charged and the earlier charges
/// its credit refers to were already returned by their own blocks: nothing
/// goes back (releasing the credit would take bytes other chargers hold, or
/// trip the release's underflow `int3`).
pub fn reserved_bytes(units: i32) -> u64 {
    u64::try_from(units).map_or(0, |units| units << 16)
}

/// The block's job, read for a stop line only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JobView {
    pub reserved: i32,
    pub pool_units: i32,
    pub large_units: i32,
    pub capacity: i32,
    pub count: u32,
    pub seq: u64,
    pub begin: u32,
    pub end: u32,
    pub table_capacity: u32,
}

impl JobView {
    /// # Safety
    /// `job` is a live drain job with a readable entry table header.
    pub(super) unsafe fn read(job: *const u8) -> Self {
        // SAFETY: by this function's contract `job` is live, every offset is a
        // field of the drain job, and a non-null table has a readable header.
        unsafe {
            let at = |o: usize| job.add(o);
            let table = at(job::RING).cast::<*const u8>().read();
            Self {
                reserved: at(job::RESERVED).cast::<i32>().read(),
                pool_units: at(job::POOL_UNITS).cast::<i32>().read(),
                large_units: at(job::LARGE_UNITS).cast::<i32>().read(),
                capacity: at(job::CAPACITY).cast::<i32>().read(),
                count: at(job::COUNT).cast::<u32>().read(),
                seq: at(job::SEQ).cast::<u64>().read(),
                begin: at(job::BEGIN).cast::<u32>().read(),
                end: at(job::END).cast::<u32>().read(),
                table_capacity: if table.is_null() { 0 } else { table.add(16).cast::<u32>().read() },
            }
        }
    }
}

/// A block stop with the job (sole builder) and the entry being decided
/// (`index`, raw word; `u32::MAX` / 0 outside the walk). Cold: the failure
/// path only.
#[cold]
#[inline(never)]
pub(super) fn refuse_block(job: *const u8, index: u32, entry: u64, refusal: Refusal) -> ! {
    count!(super::STREAM_REFUSED);
    // SAFETY: the redirect's job, read again only on the failure path.
    let v = unsafe { JobView::read(job) };
    let (page, tag, state) = entry_parts(entry);
    stop_with(
        SEAM_STREAM,
        refusal,
        &[
            ("job", Value::Hex(job as u64)),
            ("reserved_units", Value::I(i64::from(v.reserved))),
            ("pool_units", Value::I(i64::from(v.pool_units))),
            ("large_units", Value::I(i64::from(v.large_units))),
            ("capacity_units", Value::I(i64::from(v.capacity))),
            ("entries", Value::U(u64::from(v.count))),
            ("batch_seq", Value::Hex(v.seq)),
            ("walk_begin", Value::U(u64::from(v.begin))),
            ("walk_end", Value::U(u64::from(v.end))),
            ("table_capacity", Value::U(u64::from(v.table_capacity))),
            ("entry_index", Value::I(if index == u32::MAX { -1 } else { i64::from(index) })),
            ("page", Value::Hex(page as u64)),
            ("tag", Value::U(u64::from(tag))),
            ("state", Value::U(u64::from(state))),
        ],
    )
}

/// Redirect of a call.
pub extern "system" fn block(job: *mut u8) -> u64 {
    count!(super::STREAM_BLOCKS);
    enginehook_telemetry::by_role!(StreamBlock);
    enginehook_contract::progress::note(enginehook_contract::progress::Signal::Load);
    let f = facts();
    // SAFETY: the drain's job; the globals are the verified site facts. The drain
    // holds its locks.
    unsafe {
        let field = |at: usize| job.add(at);
        let ring = field(job::RING).cast::<*const u8>().read();
        let entries = ring.cast::<*mut u64>().read();
        let capacity = ring.add(16).cast::<u32>().read();
        let mut i = field(job::BEGIN).cast::<u32>().read();
        let end = field(job::END).cast::<u32>().read();
        if let Err(refusal) = ring_bounds(capacity, i, end) {
            refuse_block(job, u32::MAX, 0, refusal);
        }
        // Before the entries: a slot one of them changes is still the one its
        // shorter texture was made for, and is skipped by its pending count.
        if let Some(owner) = device::owner() {
            super::given_up::exchange(f, owner);
        }
        let mut owed = Proof::NONE;
        while i != end {
            let entry = entries.add(2 * i as usize);
            let word = entry.read();
            run_entry(f, entry, &mut owed).unwrap_or_else(|refusal| refuse_block(job, i, word, refusal));
            i += 1;
            if i == capacity {
                i = 0;
            }
        }
        // The drain call's stored loads form one DirectStorage batch: one
        // status write, one signal and one submit; never a blocking enqueue. The copies of
        // the mips its new textures keep leave with them.
        if let Some(owner) = device::owner()
            && let Err(refusal) = owner.book().backend().proofs().start(&owed)
        {
            refuse_block(job, u32::MAX, 0, refusal);
        }
        let release = std::mem::transmute::<usize, extern "system" fn(u64)>(f.release);
        let bytes = reserved_bytes(field(job::RESERVED).cast::<i32>().read());
        if bytes != 0 {
            release(bytes);
        }
        // The engine's tail: off the pending list, onto the done list.
        field(job::SEQ).cast::<u64>().write(u64::MAX);
        let pending = f.pending_head as *mut *mut u8;
        pending.write((*pending).cast::<*mut u8>().read());
        field(job::NEXT).cast::<usize>().write(0);
        let done_head = f.done_head as *mut *mut u8;
        let done_tail = f.done_tail as *mut *mut u8;
        let link = if (*done_head).is_null() { done_head } else { (*done_tail).cast::<*mut u8>() };
        link.write(job);
        done_tail.write(job);
        let seq = std::mem::transmute::<usize, extern "system" fn() -> u64>(f.batch_seq)();
        field(job::SEQ).cast::<u64>().write(seq);
        seq
    }
}

/// One job entry (`[0]` record|state|tag, `[1]` the engine's "new backing
/// of this transition" word: natively the replaced texture's key, handed to
/// the engine's deferred release by the native finalise, `residency::pack`).
/// Adds what the entry's content waits for to `owed`.
///
/// # Safety
/// `entry` is a live ring entry; the facts name the engine's tables.
pub(super) unsafe fn run_entry(f: &Facts, entry: *mut u64, owed: &mut Proof) -> Result<(), Refusal> {
    // SAFETY: by this function's contract `entry` is a live ring entry.
    let (page, tag, state) = entry_parts(unsafe { entry.read() });
    // SAFETY: the entry is two words; the second is writable.
    unsafe { entry.add(1).write(0) };
    // SAFETY: the entry's first word points at the engine's page record, which names its slot
    // at +6.
    let slot_index = unsafe { (page as *const u8).add(6).cast::<u16>().read() };
    // SAFETY: as above.
    let index = unsafe { (page as *const u32).read() } & 0xFFF;
    // SAFETY: the fact `layout_table` is the engine's record table, and `index` is the page
    // record's 12-bit slot in it.
    let raw = unsafe { &*((f.layout_table + RECORD_BYTES * index as usize) as *const [u8; RECORD_BYTES]) };
    let record = LayoutRecord::from_bytes(raw);
    // SAFETY: the fact `slot_table` holds the slot table pointer.
    let slot = unsafe { (f.slot_table as *const usize).read() } + 16 * usize::from(slot_index);
    match entry_work(&record, tag, state)? {
        EntryWork::Clamp { staged } => {
            if let Some(state) = staged {
                // SAFETY: `slot` is a live 16-byte slot; +12 is its staged state byte.
                unsafe { (slot as *mut u8).add(12).write(state) };
            }
            if state >= tag && state != 0 {
                return Ok(());
            }
            // A slot without a record holds no texture: nothing to give back.
            // SAFETY: `slot` is a live slot whose first word is its record pointer.
            let rec = unsafe { (slot as *const *mut u8).read() };
            if rec.is_null() {
                return Ok(());
            }
            let owner = device::owner().ok_or(DEVICE_MISSING)?;
            if state == 0 {
                // SAFETY: `slot` is the live slot of this entry; its record was just checked non-
                // null and `replace` is the engine function.
                return unsafe { super::residency::evict(owner, f.replace(), slot as *mut u8) };
            }
            let place = Place { slot: slot_index, record: rec as usize, page, streams: record.streams() };
            // SAFETY: `rec` is the non-null record of the live slot, written only under the drain
            // lock.
            unsafe { super::residency::lower(owner, place, &record, state) }
        }
        EntryWork::Read(read) => {
            // SAFETY: `page` and `slot` are those of this live entry, read above.
            let word = unsafe { issue(f, page, slot, &record, read, (tag, state), owed) }?;
            // SAFETY: as above, the second word of the live entry.
            unsafe { entry.add(1).write(word) };
            Ok(())
        }
    }
}

/// The upgrade: the texture of the new state (`residency::target`: the
/// current one when it already holds that chain, else a new one with the
/// kept mips copied in and published in the record), then the engine's own
/// read call, its requests held; then either a DirectStorage load of the
/// stored mips (the held reads are dropped unread). The conversion before
/// play stored every unit; one without an entry stops by name
/// (`stored-texture-missing`). Answers the job entry word (the replaced
/// texture's key).
pub(super) unsafe fn issue(f: &Facts, page: usize, slot: usize, record: &LayoutRecord, read: stream::StreamRead, (tag, state): (u32, u32), owed: &mut Proof) -> Result<u64, Refusal> {
    use super::residency::{self, Target};
    let began = enginehook_telemetry::stamp();
    let owner = device::owner().ok_or(DEVICE_MISSING)?;
    // SAFETY: by the caller, `slot` is the live slot of the entry; its first word is the record.
    let rec = unsafe { (slot as *const *mut u8).read() };
    if rec.is_null() {
        return Err(SLOT_UNCONSTRUCTED);
    }
    let shape = stream::texture(record)?;
    // SAFETY: `rec` is the slot's live record, checked non-null above.
    let plan = unsafe { residency::full_plan(rec, record) }?;
    // SAFETY: `rec` is the slot's live record.
    let current = timed!(super::STREAM_KEYS_WAIT, unsafe { residency::current(owner, rec, plan.shape.mips) })?;
    let chain = u32::from(plan.shape.mips);
    if let Some(now) = current {
        super::given_up::take_back(owner, now.key, Change::Raised);
    }
    // SAFETY: `page` is the entry's page record and the facts are the verified site rows.
    let asked = unsafe { engine_reads(f, page, record, &shape, read) }?;
    let content = residency::content(asked.archive()?, asked.chain, record);
    let (dest, word, new) = match timed!(super::STREAM_TARGET_TIME, residency::target(owner, current, &plan, shape.desc.block, read.first_mip, Some(content)))? {
        Target::Keep(c) => (Dest { key: c.key, plan, host_top: c.top }, 0, false),
        Target::Back { key, raw, top } => {
            // It holds every mip the slot will name: none comes from the current one.
            // SAFETY: `rec` is the slot's live record, writable under the drain lock.
            let word = unsafe { residency::publish_new(owner, rec, current, (key, raw, top), chain, chain) }?;
            (Dest { key, plan, host_top: top }, word, false)
        }
        Target::New { key, raw, top } => {
            // SAFETY: `rec` is the slot's live record, writable under the drain lock.
            let word = unsafe { residency::publish_new(owner, rec, current, (key, raw, top), read.last_mip + 1, chain) }?;
            (Dest { key, plan, host_top: top }, word, true)
        }
    };
    name(owner, dest.key, content)?;
    // The texture may start above what the slot names from now on.
    // SAFETY: as above; the record names its texture since the lines above.
    if let Some(now) = unsafe { residency::current(owner, rec, plan.shape.mips) }? {
        // SAFETY: `page` is the entry's page record, which names its slot at +6.
        let index = unsafe { (page as *const u8).add(6).cast::<u16>().read() };
        let place = Place { slot: index, record: rec as usize, page, streams: record.streams() };
        super::given_up::list(owner, place, now, &plan, shape.desc.block, read.first_mip);
    }
    let loads = load_mips(slot, owner, record, &shape, read, asked, dest, owed)?;
    if reload::on() {
        reload::record(Event {
            op: Op::Asked,
            from: tag as u8,
            to: state as u8,
            extra: u8::from(new),
            who: slot as u64,
            // SAFETY: the slot's live record, checked non-null above.
            what: unsafe { rec.add(off::RESOURCE).cast::<u64>().read_unaligned() },
            a: residency::card_bytes(owner, dest.key),
            b: loads,
            d: enginehook_telemetry::stamp().wrapping_sub(began),
        });
    }
    Ok(word)
}

#[cfg(test)]
#[path = "tests_block.rs"]
pub(crate) mod tests;
