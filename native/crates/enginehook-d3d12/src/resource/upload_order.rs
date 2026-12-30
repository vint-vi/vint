//! The per-resource order of uploads recorded on different lanes.
//!
//! Each lane records into **segments**: open lists with a **ticket** drawn
//! when the segment opens. A submit executes the segments of one value
//! sorted by ticket. A shard remembers, per resource and per open value, the
//! ticket of the last segment that recorded it; a record whose resource was
//! last recorded on a segment with a larger ticket must split (close its
//! segment and open one with a new, larger ticket). Tickets along the records
//! of one resource therefore never decrease, and the ticket sort executes
//! every resource's records in record order.
//!
//! A record holds its resources' shards across its value read, its content
//! decision, its list calls and its mark, so two records of one resource are
//! serialized on that shard only.
//!
//! Segments belong to one [`Engine`]: inside one value every direct segment
//! executes before every copy segment (`super::upload_queues`). Tickets order
//! segments of one engine; a direct record of a resource a copy segment
//! recorded at the same value cannot be ordered and is refused by name
//! ([`DIRECT_AFTER_COPY`]) unless both only read it: two reads of one
//! resource need no order (a GPU chunk read by a constant-buffer copy on the
//! copy queue and by a texture detile on the direct queue, seam
//! `create/streamed-chunks-gpu`). A record states which of its resources it
//! only reads ([`Order::enter_reading`]); every other one is a write.
//!
//! Lists of one `ExecuteCommandLists` call are not ordered among themselves
//! without a barrier, and the copy queue takes none (other projects saw a
//! global barrier there hang the copy engine of AMD cards). Two copy records
//! of one value that touch the same bytes or texels of a resource
//! ([`Region`]), one of them writing, therefore execute in different calls:
//! [`Section::apart_after`] says when, and the segment that starts the later
//! call is a **cut** ([`Order::cut_between`]). One cut serves every pair it
//! lies between.
//!
//! **Two routes.** Across values, two records of one resource on different
//! engines run on different queues. The shard therefore keeps, until both
//! completed, the newest value at which each engine touched and wrote a
//! resource; a record that must follow one of the other engine
//! ([`Section::after`]) books that value as its submit's wait
//! ([`Order::behind`]). A held record does it when it is sent
//! ([`Order::sent`]), by the value it runs at.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use crate::locks::NativeGuard;

use enginehook_contract::proof::DIRECT_ROUTE;
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use super::upload_region::{After, Region, Touched};

counters! {
    // Copy records that ran after every earlier one of their resource only
    // because the value's regions of it had no room for one more.
    pub UPLOAD_REGIONS_FULL = "upload/copy-regions-full";
}

/// A record read an open value below one already marked on its resource:
/// the order section is broken (never expected).
pub const ORDER_LATE: Refusal = Refusal::new("upload-order-late");

/// A direct-queue record of a resource already recorded on the copy queue
/// at the same value, one of the two writing it: the direct lists execute
/// first, so record order would break (never expected: a resource's engine
/// is fixed by its resting layout; two reads are admitted).
pub const DIRECT_AFTER_COPY: Refusal = Refusal::new("upload-direct-after-copy");

/// The route a record's list executes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Engine {
    /// The copy queue (DMA): copies only, no barrier.
    Copy,
    /// The direct queue: any other barrier (layout moves, discards).
    Direct,
}

impl Engine {
    /// The index of the engine's per-value stream in a lane.
    pub(super) const fn index(self) -> usize {
        match self {
            Engine::Copy => 0,
            Engine::Direct => 1,
        }
    }

    pub(super) const fn other(self) -> Engine {
        match self {
            Engine::Copy => Engine::Direct,
            Engine::Direct => Engine::Copy,
        }
    }

    /// The upload value a record at `value` answers: it names its route.
    pub(super) const fn answer(self, value: u64) -> u64 {
        match self {
            Engine::Copy => value,
            Engine::Direct => value | DIRECT_ROUTE,
        }
    }

    /// The route and the value of an answer.
    pub(super) const fn of(answer: u64) -> (Engine, u64) {
        if answer & DIRECT_ROUTE == 0 { (Engine::Copy, answer) } else { (Engine::Direct, answer & !DIRECT_ROUTE) }
    }

    /// Both engines, by index.
    pub(crate) const ALL: [Engine; 2] = [Engine::Copy, Engine::Direct];
}

pub(super) const SHARDS: usize = 64;

/// The resources one record names (0: none), at most two.
pub(super) type Keys = [usize; 2];

#[derive(Default)]
pub(super) struct Shard {
    /// The newest value a record named here ran at.
    value: u64,
    /// Resource identity -> what the records on their way do with it.
    last: HashMap<usize, Mark>,
}

/// The newest values at which one engine touched and wrote a resource.
#[derive(Clone, Copy, Default)]
struct Ran {
    any: u64,
    wrote: u64,
}

/// One resource's records: those at `value`, and the newest of each engine.
#[derive(Clone, Copy, Default)]
struct Mark {
    /// Per engine ([`Engine::index`]).
    ran: [Ran; 2],
    /// The value the rest belongs to.
    value: u64,
    /// Per engine ([`Engine::index`]) the largest ticket of a segment that
    /// recorded it; 0: none.
    tickets: [u64; 2],
    /// A copy segment recorded it (`Some`), writing it (`Some(true)`) or
    /// only reading it (`Some(false)`).
    copy_wrote: Option<bool>,
    /// The parts the copy segments touched.
    touched: Touched,
}

/// What a record's resources ask of the segment it would record into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Every resource was last recorded on a segment ordered no later.
    Admit,
    /// A resource was last recorded on a segment ordered later: open a new
    /// segment (a larger ticket) before recording.
    Split,
    /// A resource was marked at a later value than the record's.
    Late,
    /// A direct record of a resource recorded on a copy segment at this
    /// value ([`DIRECT_AFTER_COPY`]).
    DirectAfterCopy,
}

pub(super) struct Order {
    shards: Box<[crate::locks::NativeMutex<Shard>]>,
    tickets: AtomicU64,
    /// The newest cut as `(value, ticket)`: a copy segment that starts an
    /// `ExecuteCommandLists` call of its own. Taken only by a record that
    /// must run apart from an earlier one.
    cut: std::sync::Mutex<(u64, u64)>,
    /// Per engine the value it completed, as the last submit read it: what is
    /// at or below orders nothing any more.
    done: [AtomicU64; 2],
    /// `(value, engine, value of the other engine)`: the waits of the values
    /// not submitted yet. Rare: one resource on both routes.
    behind: std::sync::Mutex<Vec<(u64, Engine, u64)>>,
}

impl Default for Order {
    fn default() -> Self {
        let shards = (0..SHARDS)
            .map(|_| crate::locks::NativeMutex::new(&crate::locks::UPLOAD_ORDER, Shard::default()))
            .collect();
        Self {
            shards,
            tickets: AtomicU64::new(0),
            cut: std::sync::Mutex::new((0, 0)),
            done: Default::default(),
            behind: std::sync::Mutex::default(),
        }
    }
}

/// The shard of a resource identity (an interface address: low bits are
/// alignment).
const fn shard_of(key: usize) -> usize {
    ((key >> 6) ^ (key >> 14)) % SHARDS
}

/// The shards one record holds, with the guard index of each key.
pub(super) struct Section<'a> {
    guards: [Option<NativeGuard<'a, Shard>>; 2],
    keys: [(usize, usize); 2],
    /// Per key: the record only reads it.
    reads: [bool; 2],
    /// Per key: what the record touches of it.
    regions: [Region; 2],
    used: usize,
    /// The copy segment a cut separates the record from ([`Self::apart_after`]);
    /// 0: none.
    apart: u64,
    /// [`Order::done`].
    done: [u64; 2],
}

impl Order {
    /// A new segment's ticket: above every ticket drawn before.
    pub fn ticket(&self) -> u64 {
        self.tickets.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Books the copy segment `ticket` of `value` as a cut.
    pub fn cut(&self, value: u64, ticket: u64) {
        let mut cut = self.cut.lock().unwrap_or_else(|p| p.into_inner());
        *cut = (*cut).max((value, ticket));
    }

    /// Whether the newest cut lies after the segment `after` and no later
    /// than the segment `upto` of `value`: the two then execute in different
    /// calls. An older cut between them is not remembered (the record then
    /// opens a segment it could have done without, never the reverse).
    pub fn cut_between(&self, value: u64, after: u64, upto: u64) -> bool {
        let cut = *self.cut.lock().unwrap_or_else(|p| p.into_inner());
        cut.0 == value && after < cut.1 && cut.1 <= upto
    }

    /// Takes the shards of `keys` (zeros and duplicates ignored), in shard
    /// order, for a record that writes all of every one. No key: an empty section,
    /// no lock.
    #[cfg(test)]
    pub(crate) fn enter(&self, keys: Keys) -> Section<'_> {
        self.enter_reading(keys, [false; 2], [Region::WHOLE; 2])
    }

    /// Takes the shards of `keys` (zeros and duplicates ignored), in shard
    /// order; the record touches `regions[i]` of `keys[i]` and only reads it
    /// where `reads[i]` (a key named twice is a write if either names it one,
    /// of the region that covers both).
    pub fn enter_reading(&self, keys: Keys, reads: [bool; 2], regions: [Region; 2]) -> Section<'_> {
        let mut named: [(usize, usize, bool, Region); 2] = [(0, 0, false, Region::WHOLE); 2];
        let mut used = 0;
        for ((key, read), region) in keys.into_iter().zip(reads).zip(regions) {
            if key == 0 {
                continue;
            }
            match named[..used].iter_mut().find(|n| n.0 == key) {
                Some(n) => {
                    n.2 &= read;
                    n.3 = n.3.cover(&region);
                }
                None => {
                    named[used] = (key, shard_of(key), read, region);
                    used += 1;
                }
            }
        }
        named[..used].sort_unstable_by_key(|&(_, s, ..)| s);
        let mut guards: [Option<NativeGuard<'_, Shard>>; 2] = [None, None];
        let mut keys = [(0usize, 0usize); 2];
        let mut taken: [usize; 2] = [usize::MAX; 2];
        let mut held = 0;
        let mut reads = [false; 2];
        let mut regions = [Region::WHOLE; 2];
        for (i, &(key, shard, read, region)) in named[..used].iter().enumerate() {
            reads[i] = read;
            regions[i] = region;
            let at = match taken[..held].iter().position(|&s| s == shard) {
                Some(at) => at,
                None => {
                    guards[held] = Some(self.shards[shard].lock().unwrap_or_else(|p| p.into_inner()));
                    taken[held] = shard;
                    held += 1;
                    held - 1
                }
            };
            keys[i] = (key, at);
        }
        let done = self.done.each_ref().map(|done| done.load(Ordering::Relaxed));
        Section { guards, keys, reads, regions, used, apart: 0, done }
    }

    /// What each engine ([`Engine::index`]) completed.
    pub fn completed(&self, done: [u64; 2]) {
        for (mine, done) in self.done.iter().zip(done) {
            mine.fetch_max(done, Ordering::Relaxed);
        }
    }

    /// The lists of `engine` at `value` run after the other engine's at `after`
    /// ([`Section::after`]; 0: after none).
    pub fn behind(&self, value: u64, engine: Engine, after: u64) {
        if after != 0 {
            self.behind.lock().unwrap_or_else(|p| p.into_inner()).push((value, engine, after));
        }
    }

    /// Per engine the value of the other one the lists at `value` run after,
    /// for the submit of `value`, which comes once.
    pub fn take_behind(&self, value: u64) -> [u64; 2] {
        let mut out = [0; 2];
        self.behind.lock().unwrap_or_else(|p| p.into_inner()).retain(|&(at, engine, after)| {
            if at == value {
                out[engine.index()] = after.max(out[engine.index()]);
            }
            at != value
        });
        out
    }

    /// A held record of these resources runs at `value`: what it runs after,
    /// and whoever follows it from now on finds it.
    pub fn sent(&self, keys: Keys, reads: [bool; 2], regions: [Region; 2], engine: Engine, value: u64) {
        let after = self.enter_reading(keys, reads, regions).after(value, engine);
        self.behind(value, engine, after);
    }
}

impl Section<'_> {
    fn shard(&mut self, at: usize, value: u64) -> Option<&mut Shard> {
        let shard = self.guards[at].as_deref_mut().expect("a held shard");
        if shard.value > value {
            return None;
        }
        if shard.value < value {
            // Every entry belongs to a submitted value: once both engines
            // are past it, it orders nothing.
            let done = self.done;
            shard.last.retain(|_, mark| mark.ran.iter().zip(done).any(|(ran, done)| ran.any > done));
            shard.value = value;
        }
        Some(shard)
    }

    /// What the records at `value` did with `key`.
    fn mark_of(&mut self, at: usize, key: usize, value: u64) -> Option<&Mark> {
        self.shard(at, value)?.last.get(&key).filter(|mark| mark.value == value)
    }

    /// Books the record on `engine` at `value`; answers the newest value of the
    /// other engine it must run after (one of the two writes a resource both
    /// name), 0 when that one completed. It was handed before `value`, or goes
    /// with it.
    pub fn after(&mut self, value: u64, engine: Engine) -> u64 {
        let done = self.done[engine.other().index()];
        let mut after = 0;
        for i in 0..self.used {
            let ((key, at), read) = (self.keys[i], self.reads[i]);
            let Some(shard) = self.shard(at, value) else { continue };
            let mark = shard.last.entry(key).or_default();
            let other = mark.ran[engine.other().index()];
            after = after.max(if read { other.wrote } else { other.any });
            let mine = &mut mark.ran[engine.index()];
            mine.any = value;
            if !read {
                mine.wrote = value;
            }
        }
        debug_assert!(after <= value, "a value handed later");
        if after > done { after } else { 0 }
    }

    /// The verdict for a record at `value` into the segment `ticket` of
    /// `engine`: a direct segment of the value runs before every copy one
    /// (so a direct record after a copy one of a resource either writes is
    /// refused), a segment of the same engine in ticket order.
    pub fn check(&mut self, value: u64, ticket: u64, engine: Engine) -> Verdict {
        let mut verdict = Verdict::Admit;
        for i in 0..self.used {
            let ((key, at), read) = (self.keys[i], self.reads[i]);
            if self.shard(at, value).is_none() {
                return Verdict::Late;
            }
            let Some(mark) = self.mark_of(at, key, value) else { continue };
            if engine == Engine::Direct && mark.copy_wrote.is_some_and(|wrote| wrote || !read) {
                return Verdict::DirectAfterCopy;
            }
            if mark.tickets[engine.index()] > ticket {
                verdict = Verdict::Split;
            }
        }
        verdict
    }

    /// The copy segment a copy record at `value` must execute in a later
    /// `ExecuteCommandLists` call than: the last one that touched the same
    /// part of a resource of this record at this value, one of the two
    /// writing it, or the last one of the resource when no more parts fit
    /// ([`After`]). `None`: no such segment. Call after [`Self::check`]; the
    /// caller puts a cut between the answer and the segment it then marks.
    pub fn apart_after(&mut self, value: u64) -> Option<u64> {
        let mut apart = 0;
        for i in 0..self.used {
            let ((key, at), read) = (self.keys[i], self.reads[i]);
            let region = self.regions[i];
            let Some(mark) = self.mark_of(at, key, value) else { continue };
            match mark.touched.after(&region, read) {
                After::Nothing => {}
                After::Conflict(ticket) => apart = apart.max(ticket),
                After::Full(ticket) => {
                    count!(UPLOAD_REGIONS_FULL);
                    apart = apart.max(ticket);
                }
            }
        }
        self.apart = apart;
        (apart != 0).then_some(apart)
    }

    /// Marks the record's resources as last recorded on segment `ticket`
    /// of `engine` at `value` (after [`Self::check`] admitted it and, for a
    /// copy, [`Self::apart_after`] was answered).
    pub fn mark(&mut self, value: u64, ticket: u64, engine: Engine) {
        for i in 0..self.used {
            let ((key, at), read) = (self.keys[i], self.reads[i]);
            let (region, apart) = (self.regions[i], self.apart);
            if let Some(shard) = self.shard(at, value) {
                let mark = shard.last.entry(key).or_default();
                if mark.value != value {
                    *mark = Mark { ran: mark.ran, value, ..Mark::default() };
                }
                let e = engine.index();
                mark.tickets[e] = mark.tickets[e].max(ticket);
                if engine == Engine::Copy {
                    mark.copy_wrote = Some(mark.copy_wrote.unwrap_or(false) || !read);
                    mark.touched.add(region, read, ticket, apart);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "tests_upload_order.rs"]
mod tests;
