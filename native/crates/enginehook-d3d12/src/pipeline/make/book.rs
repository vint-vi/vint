//! The pipelines of this process, by what the title asked for.
//!
//! Two tables. A [`PipelineKey`] is known from the title's plan alone
//! ([`super::recipe`]), so a repeated create is answered before a stage is
//! read. A [`DriverKey`] is the hash of the finished host description, DXIL
//! included ([`super::driver_key`]): two recipes whose descriptions are the
//! same (programs that translate to one text) are one object, compiled once.
//!
//! Both are a [`Slots`]: the first caller of a key makes the answer; the others
//! run queued work, then wait for it ([`super::super::prepare::scheduler`]). An answer stays for
//! the life of the device. A create
//! that fails for a reason of the moment frees its key; one the device refuses
//! for what it is ([`lasting`]) keeps its error, and the next create of the
//! same recipe answers it without compiling again.
//!
//! The recipe is kept beside its key and compared: two of them under one key
//! stop the product ([`COLLISION`]).
//!
//! The book is made once, for the device the disk tier is opened for
//! ([`install`]). A create before that, or on another device, goes to the
//! driver ([`pipeline`] without a book).

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use enginehook_core::pipelines::{Form, PipelineKey, Recipe};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12PipelineState};
use windows::core::Interface;

use super::driver_key::DriverKey;
use super::super::prepare::scheduler::lane::{self, Held, Lane};
use super::super::prepare::scheduler::{self, Scheduler};
use crate::error::{Error, Result};

counters! {
    // A create answered with the pipeline of its key: no stage read.
    pub PSO_REUSED = "pipeline/pso-reused";
    // A key whose description the process already held an object for.
    pub PSO_SHARED = "pipeline/pso-shared";
    // Distinct driver objects kept.
    pub PSO_KEPT = "pipeline/pso-kept";
    // A create that waited for the same pipeline on another thread.
    pub PSO_INFLIGHT_JOIN = "pipeline/pso-inflight-join";
}

/// The seam and the name of two recipes under one key.
const SEAM: &str = "pipeline/book";
pub(in crate::pipeline) const COLLISION: &str = "pipeline-key-collision";

const SHARDS: usize = 16;

/// One key's making: who waits for it, and the thread that makes it.
struct Making {
    over: Mutex<bool>,
    ended: Condvar,
    maker: Arc<Lane>,
}

impl Making {
    /// Returns once it is over; what `scheduler` has that someone waits for is
    /// run meanwhile.
    fn wait(&self, scheduler: &Scheduler) {
        count!(PSO_INFLIGHT_JOIN);
        while !self.pressed() && scheduler.help() {}
        let _waiting = enginehook_telemetry::hitch::waiting(
            enginehook_telemetry::hitch::On::Thread,
            "pipeline/in-flight",
            std::ptr::from_ref(self) as usize,
        );
        let mut over = lock(&self.over);
        while !*over {
            over = self.ended.wait(over).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Whether it is over; if not, its maker runs at the calling thread's
    /// priority from now on. Under the lock, so that it still makes this.
    fn pressed(&self) -> bool {
        let over = lock(&self.over);
        if !*over {
            self.maker.raise_to_mine();
        }
        *over
    }

    fn end(&self) {
        *lock(&self.over) = true;
        enginehook_telemetry::hitch::released(std::ptr::from_ref(self) as usize);
        self.ended.notify_all();
    }
}

enum Slot<T> {
    Making(Arc<Making>),
    Done(T),
}

/// Keys are hash outputs: a fast hasher loses nothing.
type Shard<T> = HashMap<u128, Slot<T>, foldhash::fast::RandomState>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers by key, each made once. A shard's lock is held for a probe or a
/// state change, never while an answer is made.
pub(in crate::pipeline) struct Slots<T> {
    shards: [Mutex<Shard<T>>; SHARDS],
}

/// What [`Slots::claim`] answers.
pub(in crate::pipeline) enum Claim<'s, T> {
    Done(T),
    /// This caller makes the answer.
    Lead(Lead<'s, T>),
}

/// The right to answer one key. Dropped without [`Lead::finish`] it frees the
/// key, and those who waited claim it again.
pub(in crate::pipeline) struct Lead<'s, T> {
    slots: &'s Slots<T>,
    key: u128,
    making: Arc<Making>,
    /// Goes after those who waited were told.
    _held: Held,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self { shards: std::array::from_fn(|_| Mutex::default()) }
    }
}

impl<T> Slots<T> {
    fn shard(&self, key: u128) -> MutexGuard<'_, Shard<T>> {
        lock(&self.shards[(key as usize) % SHARDS])
    }
}

impl<T: Clone> Slots<T> {
    /// The answer of `key`, waited for while another thread makes it, or the
    /// right to make it.
    pub(in crate::pipeline) fn claim(&self, key: u128) -> Claim<'_, T> {
        self.claim_with(key, scheduler::shared())
    }

    pub(in crate::pipeline) fn claim_with(&self, key: u128, scheduler: &Scheduler) -> Claim<'_, T> {
        loop {
            let making = {
                let mut shard = self.shard(key);
                match shard.get(&key) {
                    Some(Slot::Done(answer)) => return Claim::Done(answer.clone()),
                    Some(Slot::Making(making)) => Arc::clone(making),
                    None => {
                        let held = lane::hold();
                        let making = Arc::new(Making { over: Mutex::new(false), ended: Condvar::new(), maker: Arc::clone(&held) });
                        shard.insert(key, Slot::Making(Arc::clone(&making)));
                        return Claim::Lead(Lead { slots: self, key, making, _held: held });
                    }
                }
            };
            making.wait(scheduler);
        }
    }

    /// Whether `key` has an answer or a thread that makes it.
    pub(in crate::pipeline) fn taken(&self, key: u128) -> bool {
        self.shard(key).contains_key(&key)
    }

    /// The answer of `key`, if it is there now.
    pub(in crate::pipeline) fn get(&self, key: u128) -> Option<T> {
        match self.shard(key).get(&key) {
            Some(Slot::Done(answer)) => Some(answer.clone()),
            _ => None,
        }
    }

    /// Runs `f` on every answer, one shard's lock at a time.
    pub(in crate::pipeline) fn each(&self, mut f: impl FnMut(&T)) {
        for shard in &self.shards {
            for slot in lock(shard).values() {
                if let Slot::Done(answer) = slot {
                    f(answer);
                }
            }
        }
    }
}

impl<T> Lead<'_, T> {
    /// Answers the key, for good.
    pub(in crate::pipeline) fn finish(self, answer: T) {
        self.slots.shard(self.key).insert(self.key, Slot::Done(answer));
    }
}

impl<T> Drop for Lead<'_, T> {
    fn drop(&mut self) {
        {
            let mut shard = self.slots.shard(self.key);
            if matches!(shard.get(&self.key), Some(Slot::Making(_))) {
                shard.remove(&self.key);
            }
        }
        self.making.end();
    }
}

/// A pipeline named before it is made.
#[derive(Clone, Debug)]
pub(in crate::pipeline) struct Name {
    pub(in crate::pipeline) recipe: Recipe,
    pub(in crate::pipeline) form: Form,
    pub(in crate::pipeline) key: PipelineKey,
}

impl Name {
    pub(in crate::pipeline) fn new(recipe: Recipe, form: Form) -> Self {
        let key = recipe.key(form);
        Self { recipe, form, key }
    }

    /// The same request in another form.
    pub(in crate::pipeline) fn of(&self, form: Form) -> Self {
        Self::new(self.recipe.clone(), form)
    }
}

/// The records of the pre-create list that make a base's variants (their ids),
/// by [`Form`]; none for the base itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Links([Option<u128>; 4]);

impl Links {
    pub(in crate::pipeline) fn get(&self, form: Form) -> Option<u128> {
        self.0[form as usize]
    }

    pub(in crate::pipeline) fn set(&mut self, form: Form, id: u128) {
        self.0[form as usize] = Some(id);
    }
}

/// What a create made: the pipeline, and the records of its variants.
pub(in crate::pipeline) struct Built {
    pub(in crate::pipeline) pso: ID3D12PipelineState,
    pub(in crate::pipeline) links: Links,
}

impl From<ID3D12PipelineState> for Built {
    fn from(pso: ID3D12PipelineState) -> Self {
        Self { pso, links: Links::default() }
    }
}

/// One host pipeline, kept for the device's life.
#[derive(Clone)]
struct Object(ID3D12PipelineState);

// SAFETY: `ID3D12PipelineState` is a free-threaded D3D12 object; the book only
// clones (AddRef) and drops (Release) it.
unsafe impl Send for Object {}
// SAFETY: as above.
unsafe impl Sync for Object {}

/// What the book keeps of one key.
#[derive(Clone)]
struct Entry {
    recipe: Recipe,
    form: Form,
    links: Links,
    made: std::result::Result<Object, Error>,
}

/// Whether the same create would fail in the same way again: a shape the
/// backend refuses by name, or a description the device calls invalid.
fn lasting(error: &Error) -> bool {
    match error {
        Error::Unsupported { .. } => true,
        Error::Hr { code, .. } => *code == windows::Win32::Foundation::E_INVALIDARG,
        _ => false,
    }
}

/// What the book holds ([`PipelineBook::census`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Census {
    /// Pipelines named by the title and their variants.
    pub(in crate::pipeline) keys: u64,
    /// Driver objects behind them.
    pub(in crate::pipeline) objects: u64,
    /// Objects only the book still references.
    pub(in crate::pipeline) only_here: u64,
}

/// The pipelines of one device (see the module text).
pub(in crate::pipeline) struct PipelineBook {
    /// The device's address: it lives as long as the process.
    device: usize,
    keys: Slots<Entry>,
    objects: Slots<Object>,
}

impl PipelineBook {
    pub(in crate::pipeline) fn new(device: &ID3D12Device) -> Self {
        Self { device: device.as_raw() as usize, keys: Slots::default(), objects: Slots::default() }
    }

    /// The pipeline `name`: held, or `make`'s, kept.
    pub(in crate::pipeline) fn pipeline(&self, name: &Name, make: impl FnOnce() -> Result<Built>) -> Result<ID3D12PipelineState> {
        let lead = match self.keys.claim(name.key.0) {
            Claim::Done(entry) => {
                same(&entry, name);
                count!(PSO_REUSED);
                enginehook_contract::progress::note(enginehook_contract::progress::Signal::Pso);
                // Immediate samplers a stage of it booked before the sampler
                // heap existed are written before it is returned.
                crate::descriptor::immediate::sync();
                return entry.made.map(|object| object.0);
            }
            Claim::Lead(lead) => lead,
        };
        let entry = |links, made| Entry { recipe: name.recipe.clone(), form: name.form, links, made };
        match make() {
            Ok(built) => {
                if name.form == Form::Base
                    && let Some(record) = built.links.get(Form::Base)
                {
                    super::super::prepare::sessions::asked(name.key, record);
                }
                lead.finish(entry(built.links, Ok(Object(built.pso.clone()))));
                KEYS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(built.pso)
            }
            Err(error) => {
                if lasting(&error) {
                    lead.finish(entry(Links::default(), Err(error.clone())));
                }
                Err(error)
            }
        }
    }

    /// The object of the finished description `key`: held, or `make`'s, kept.
    /// Called inside a [`Self::pipeline`] of any key: whoever makes an object
    /// waits for no key.
    pub(in crate::pipeline) fn object(&self, key: DriverKey, make: impl FnOnce() -> Result<ID3D12PipelineState>) -> Result<ID3D12PipelineState> {
        match self.objects.claim(key.0) {
            Claim::Done(object) => {
                count!(PSO_SHARED);
                Ok(object.0)
            }
            Claim::Lead(lead) => {
                let pso = make()?;
                lead.finish(Object(pso.clone()));
                count!(PSO_KEPT);
                crate::machine::memory::shared_ledger::made(crate::machine::memory::shared_ledger::Item::Pipelines, 0);
                OBJECTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(pso)
            }
        }
    }

    /// Whether the object of the description `key` is held or being made.
    pub(in crate::pipeline) fn has(&self, key: DriverKey) -> bool {
        self.objects.taken(key.0)
    }

    /// Whether the pipeline `key` is held or being made.
    pub(in crate::pipeline) fn taken(&self, key: PipelineKey) -> bool {
        self.keys.taken(key.0)
    }

    /// The name of the base pipeline `key` and the records of its variants.
    pub(in crate::pipeline) fn base(&self, key: PipelineKey) -> Option<(Name, Links)> {
        let entry = self.keys.get(key.0)?;
        Some((Name { recipe: entry.recipe, form: entry.form, key }, entry.links))
    }

    /// What it holds now. The measuring build's memory report asks: one AddRef
    /// and one Release per object under its shard's lock.
    pub(in crate::pipeline) fn census(&self) -> Census {
        let mut census = Census::default();
        self.keys.each(|entry| census.keys += u64::from(entry.made.is_ok()));
        // Each key holds a reference of its own.
        let mut keys: HashMap<usize, u32, foldhash::fast::RandomState> = HashMap::default();
        self.keys.each(|entry| {
            if let Ok(object) = &entry.made {
                *keys.entry(object.0.as_raw() as usize).or_default() += 1;
            }
        });
        self.objects.each(|object| {
            census.objects += 1;
            let ours = 1 + keys.get(&(object.0.as_raw() as usize)).copied().unwrap_or_default();
            census.only_here += u64::from(references(&object.0) <= ours);
        });
        census
    }
}

fn is_of(entry: &Entry, name: &Name) -> bool {
    entry.recipe == name.recipe && entry.form == name.form
}

/// Stops when `entry`, found under the key of `name`, is another request's.
fn same(entry: &Entry, name: &Name) {
    if !is_of(entry, name) {
        use enginehook_contract::refusal::{Refusal, Value, stop_with};
        stop_with(SEAM, Refusal::new(COLLISION), &[("key", Value::Show(&name.key))]);
    }
}

/// The COM reference count of `pso`, the caller's own reference included.
fn references(pso: &ID3D12PipelineState) -> u32 {
    use windows::core::IUnknown_Vtbl;
    let raw = pso.as_raw();
    // SAFETY: `raw` is a live COM object (the book holds a reference); every
    // COM vtable starts with IUnknown's. AddRef then Release leaves the count
    // as it was; Release answers the count after it.
    unsafe {
        let vtable = &**(raw as *const *const IUnknown_Vtbl);
        (vtable.AddRef)(raw);
        (vtable.Release)(raw)
    }
}

/// Keys answered with a pipeline and objects kept, since the start.
static KEYS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static OBJECTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many pipelines the process holds: named, and driver objects.
pub(in crate::pipeline) fn held() -> (u64, u64) {
    let read = |n: &std::sync::atomic::AtomicU64| n.load(std::sync::atomic::Ordering::Relaxed);
    (read(&KEYS), read(&OBJECTS))
}

static BOOK: OnceLock<PipelineBook> = OnceLock::new();

/// Makes the process's book, for `device`. The first one stays.
pub(in crate::pipeline) fn install(device: &ID3D12Device) {
    BOOK.get_or_init(|| PipelineBook::new(device));
    if cfg!(feature = "telemetry") {
        crate::machine::memory::memory_detail::register_cache(report);
    }
}

/// The book in the memory report.
fn report() -> Vec<crate::machine::memory::memory_detail::CacheReading> {
    let Some(book) = installed() else { return Vec::new() };
    let Census { keys, objects, only_here } = book.census();
    vec![crate::machine::memory::memory_detail::CacheReading { name: "pso.live", count: objects, bytes: 0, note: format!("keys={keys} only-here={only_here}") }]
}

/// The process's book, when `device` is the one it was made for.
pub(in crate::pipeline) fn of(device: &ID3D12Device) -> Option<&'static PipelineBook> {
    BOOK.get().filter(|book| book.device == device.as_raw() as usize)
}

/// The process's book, once made.
pub(in crate::pipeline) fn installed() -> Option<&'static PipelineBook> {
    BOOK.get()
}

/// The pipeline `name` on `device`, through its book; without a book or a name
/// it is `make`'s.
pub(in crate::pipeline) fn pipeline(device: &ID3D12Device, name: Option<&Name>, make: impl FnOnce() -> Result<Built>) -> Result<ID3D12PipelineState> {
    match of(device).zip(name) {
        Some((book, name)) => book.pipeline(name, make),
        None => make().map(|built| built.pso),
    }
}

#[cfg(test)]
#[path = "tests/book.rs"]
mod tests;
