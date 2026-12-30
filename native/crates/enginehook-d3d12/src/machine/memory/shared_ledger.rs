//! What holds the system memory the card reads, item by item.
//!
//! The system tells one total for the process (DXGI's shared usage) and one
//! figure per card window. The largest part of it is not ours by name: the
//! driver keeps command memory, pipelines and heaps of its own and no call
//! reports their size. This ledger puts beside the total what can be known:
//!
//! - **exact**: memory we ask for ourselves (pools, the staging ring, the
//!   descriptor arena, video planes), counted where it is made and when the
//!   object is destroyed;
//! - **derived**: a size we asked another library for, or the size of a
//!   description; the holder may take more or less;
//! - **count only**: driver objects. Their cost shows as a rise of the
//!   unexplained part, booked under what was made in that second
//!   ([`Rise`]).
//!
//! What is left is "the driver's command memory and the rest"; the memory
//! build measures the command memory by whose lists it is, and what is left
//! then is "without a name". A line is written at three steps of the
//! start and then only when an item or the unexplained part passed what the
//! last line said by [`NEWS`]; a removal report and every stop carry the last
//! figures. The measuring build adds every item to the line and the change of
//! the total around the creations it can bracket ([`around`]).
//!
//! Creations add to atomics and register one callback on the object; the
//! reader runs on the heap reserve thread, once a second. Nothing per draw,
//! bind, submit or frame.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D::ID3DDestructionNotifier;
use windows::Win32::Graphics::Direct3D12::{D3D12_DESCRIPTOR_HEAP_TYPE, ID3D12DescriptorHeap, ID3D12Device};
use windows::core::Interface;

use crate::resource::alloc::{Allocator, HeapKind};
use crate::residency::{Budget, VideoMemory};

/// A line in play needs this much more than the last line said.
pub const NEWS: u64 = 64 << 20;
/// The world is settled this long after the loading screens ended.
const SETTLED_MS: u64 = 30_000;

/// How a figure is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    Exact,
    Derived,
    /// The driver's cost is its own secret.
    CountOnly,
}

/// Where the bytes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// System memory the card reads: part of the total.
    Shared,
    /// Card memory, or placed by the driver as it likes: not in the sum.
    Elsewhere,
}

macro_rules! items {
    ($($item:ident, $name:literal, $known:ident, $place:ident;)*) => {
        /// One holder of memory.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(usize)]
        pub enum Item { $($item,)* }

        const ITEMS: &[(Item, &str, Known, Place)] = &[$((Item::$item, $name, Known::$known, Place::$place),)*];
    };
}

items! {
    Arena, "descriptor arena", Exact, Shared;
    UploadPools, "upload pools", Exact, Shared;
    ReadbackPools, "readback pools", Exact, Shared;
    Staging, "staging ring", Exact, Shared;
    OtherUpload, "other upload buffers", Exact, Shared;
    OtherReadback, "other readback buffers", Exact, Shared;
    Planes, "video planes", Exact, Shared;
    Storage, "DirectStorage staging", Derived, Shared;
    MovedOut, "card memory moved out", Derived, Shared;
    CommandTitle, "command memory: title lists", Derived, Shared;
    CommandUpload, "command memory: upload lists", Derived, Shared;
    CommandTimers, "command memory: timers", Derived, Shared;
    CommandOther, "command memory: other lists", Derived, Shared;
    TitleDirect, "title direct allocators", CountOnly, Shared;
    TitleCompute, "title compute allocators", CountOnly, Shared;
    UploadCopy, "upload copy allocators", CountOnly, Shared;
    UploadDirect, "upload direct allocators", CountOnly, Shared;
    OtherAllocators, "other allocators", CountOnly, Shared;
    Resets, "allocator resets", CountOnly, Elsewhere;
    Pipelines, "pipelines", CountOnly, Shared;
    Upscaler, "FSR contexts", CountOnly, Elsewhere;
    VisibleHeaps, "shader-visible descriptor heaps", Derived, Elsewhere;
    CpuHeaps, "CPU descriptor heaps", Derived, Elsewhere;
    QueryHeaps, "query heaps", Derived, Elsewhere;
    SwapChain, "swap chain", Derived, Elsewhere;
    GpuUpload, "CPU-written card memory", Exact, Elsewhere;
    ArenaCard, "descriptor arena on the card", Exact, Elsewhere;
}

const COUNT: usize = ITEMS.len();

struct Tally {
    made: AtomicU64,
    freed: AtomicU64,
    bytes: AtomicU64,
    /// Change of the total around the bracketed calls, and how many.
    moved: AtomicI64,
    bracketed: AtomicU64,
}

static TALLIES: [Tally; COUNT] = [const {
    Tally {
        made: AtomicU64::new(0),
        freed: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        moved: AtomicI64::new(0),
        bracketed: AtomicU64::new(0),
    }
}; COUNT];

/// `item` grew by one object of `bytes`.
#[inline]
pub fn made(item: Item, bytes: u64) {
    let t = &TALLIES[item as usize];
    t.made.fetch_add(1, Ordering::Relaxed);
    t.bytes.fetch_add(bytes, Ordering::Relaxed);
}

/// One object of `item` and `bytes` was destroyed.
#[inline]
pub fn freed(item: Item, bytes: u64) {
    let t = &TALLIES[item as usize];
    t.freed.fetch_add(1, Ordering::Relaxed);
    t.bytes.fetch_sub(bytes, Ordering::Relaxed);
}

/// The callback's one word: the item in the low byte, the bytes above it.
fn pack(item: Item, bytes: u64) -> *const c_void {
    ((bytes << 8) | item as u64) as usize as *const c_void
}

/// The runtime destroys an object [`object`] counted.
unsafe extern "system" fn destroyed(word: *mut c_void) {
    let word = word as u64;
    if let Some(&(item, ..)) = ITEMS.get((word & 0xFF) as usize) {
        freed(item, word >> 8);
    }
}

/// Counts the D3D12 `object` of `bytes` under `item` until the runtime
/// destroys it, whoever holds its last reference.
pub fn object(item: Item, object: &impl Interface, bytes: u64) {
    made(item, bytes);
    let watched = object.cast::<ID3DDestructionNotifier>().and_then(|notifier| {
        // SAFETY: a live object; the callback only adds to atomics and its
        // word is a value, not a pointer.
        unsafe { notifier.RegisterDestructionCallback(Some(destroyed), pack(item, bytes)) }
    });
    if watched.is_err() {
        UNWATCHED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts a descriptor heap of `count` descriptors. The size is what its
/// handles span; the driver chooses where it lies.
pub fn descriptors(device: &ID3D12Device, heap: &ID3D12DescriptorHeap, kind: D3D12_DESCRIPTOR_HEAP_TYPE, count: u32, visible: bool) {
    // SAFETY: a live device; reads a constant of it.
    let increment = unsafe { device.GetDescriptorHandleIncrementSize(kind) };
    object(if visible { Item::VisibleHeaps } else { Item::CpuHeaps }, heap, u64::from(count) * u64::from(increment));
}

/// Objects whose end the runtime will not tell: they stay in the figures.
static UNWATCHED: AtomicU64 = AtomicU64::new(0);

/// The adapter the total is read from, once the backend exists.
static READER: OnceLock<Budget> = OnceLock::new();

/// Runs `make` and books the change of the total around it under `item`. For
/// the few creations of a session in every build; other threads' creations of
/// that moment are in it too.
pub fn around<R>(item: Item, make: impl FnOnce() -> R) -> R {
    let total = || READER.get().and_then(|budget| budget.read().ok()).map(|v| v.shared.usage);
    let before = total();
    let out = make();
    if let (Some(before), Some(after)) = (before, total()) {
        let t = &TALLIES[item as usize];
        t.moved.fetch_add(after as i64 - before as i64, Ordering::Relaxed);
        t.bracketed.fetch_add(1, Ordering::Relaxed);
    }
    out
}

/// [`around`] in a measuring build, for creations made during play.
#[inline]
pub fn measured<R>(item: Item, make: impl FnOnce() -> R) -> R {
    if enginehook_telemetry::enabled() { around(item, make) } else { make() }
}

/// [`measured`] for one call in `every`: calls too frequent to bracket each.
#[inline]
pub fn sampled<R>(item: Item, every: u64, call: impl FnOnce() -> R) -> R {
    if enginehook_telemetry::enabled() {
        static CALLS: AtomicU64 = AtomicU64::new(0);
        if CALLS.fetch_add(1, Ordering::Relaxed) % every == 0 {
            return around(item, call);
        }
    }
    call()
}

/// A moment of the start a line is written at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The title's load burst is over: the pipelines it asked for are loaded.
    Pipelines = 1,
    /// The loading screens ended: the first world frame follows.
    World = 2,
}

/// The steps reached, one bit each, and the ones a line was written for.
static REACHED: AtomicU64 = AtomicU64::new(0);

/// `step` was reached; the reader writes its line within a second.
#[inline]
pub fn reached(step: Step) {
    REACHED.fetch_or(step as u64, Ordering::Relaxed);
}

/// Whether a loading screen was ever up.
static LOADED: AtomicU64 = AtomicU64::new(0);

/// The title's loading screens are up or not (each change).
pub fn loading(active: bool) {
    if world_follows(&LOADED, active) {
        reached(Step::World);
    }
}

/// Whether the world follows this change: the screens ended after one was up
/// (`loaded` remembers it).
fn world_follows(loaded: &AtomicU64, active: bool) -> bool {
    if active {
        loaded.store(1, Ordering::Relaxed);
    }
    !active && loaded.load(Ordering::Relaxed) != 0
}

/// One item as read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Row {
    live: u64,
    made: u64,
    bytes: u64,
    moved: i64,
    bracketed: u64,
}

fn rows() -> [Row; COUNT] {
    std::array::from_fn(|i| {
        let t = &TALLIES[i];
        let made = t.made.load(Ordering::Relaxed);
        Row {
            live: made.saturating_sub(t.freed.load(Ordering::Relaxed)),
            made,
            bytes: t.bytes.load(Ordering::Relaxed),
            moved: t.moved.load(Ordering::Relaxed),
            bracketed: t.bracketed.load(Ordering::Relaxed),
        }
    })
}

/// What the known items hold of the total.
fn known(rows: &[Row; COUNT]) -> u64 {
    ITEMS.iter().zip(rows).filter(|((.., place), _)| *place == Place::Shared).map(|(_, row)| row.bytes).sum()
}

/// Pipelines the driver holds.
pub(crate) fn pipelines() -> u64 {
    rows()[Item::Pipelines as usize].live
}

fn made_of(rows: &[Row; COUNT], items: &[Item]) -> u64 {
    items.iter().map(|&item| rows[item as usize].made).sum()
}

const ALLOCATORS: [Item; 5] = [Item::TitleDirect, Item::TitleCompute, Item::UploadCopy, Item::UploadDirect, Item::OtherAllocators];

/// What was made in the second the unexplained part changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rise {
    Pipelines,
    Allocators,
    Both,
    /// Neither: allocators that already exist recorded more, or the driver.
    Neither,
}

const RISES: [(Rise, &str); 4] = [
    (Rise::Pipelines, "only pipelines were made"),
    (Rise::Allocators, "only command allocators were made"),
    (Rise::Both, "both were made"),
    (Rise::Neither, "neither was made"),
];

impl Rise {
    fn of(before: &[Row; COUNT], now: &[Row; COUNT]) -> Self {
        let more = |items: &[Item]| made_of(now, items) != made_of(before, items);
        match (more(&[Item::Pipelines]), more(&ALLOCATORS)) {
            (true, true) => Rise::Both,
            (true, false) => Rise::Pipelines,
            (false, true) => Rise::Allocators,
            (false, false) => Rise::Neither,
        }
    }
}

/// The unexplained part's change under each [`Rise`].
static ROSE: [AtomicI64; RISES.len()] = [const { AtomicI64::new(0) }; RISES.len()];
/// The same for the card's own memory outside our heaps: what the driver
/// keeps there, less the items of [`card_items`]. Measuring build only.
static CARD_ROSE: [AtomicI64; RISES.len()] = [const { AtomicI64::new(0) }; RISES.len()];
/// Items that lie in the card's memory outside our allocator's heaps.
const CARD: [Item; 3] = [Item::SwapChain, Item::VisibleHeaps, Item::QueryHeaps];

/// The named items of the card's memory outside our heaps, in bytes.
pub(crate) fn card_items() -> [(&'static str, u64); CARD.len()] {
    CARD.map(|item| (ITEMS[item as usize].1, TALLIES[item as usize].bytes.load(Ordering::Relaxed)))
}

/// The change of the driver's part of the card's memory, under what was made
/// in the same second.
pub(crate) fn driver_rises() -> [(&'static str, i64); RISES.len()] {
    std::array::from_fn(|i| (RISES[i].1, CARD_ROSE[i].load(Ordering::Relaxed)))
}

/// The last total, for a stop (`u64::MAX`: never read).
static TOTAL: AtomicU64 = AtomicU64::new(u64::MAX);

/// Where the kernel saw the allocations at the last reading. Taken with a
/// `try_lock` on a stop: a writer that died in it costs only this text.
static PLACES: Mutex<String> = Mutex::new(String::new());

fn rose() -> [i64; RISES.len()] {
    std::array::from_fn(|i| ROSE[i].load(Ordering::Relaxed))
}

const fn mib(bytes: u64) -> u64 {
    (bytes + (1 << 19)) >> 20
}

fn signed_mib(bytes: i64) -> i64 {
    let whole = mib(bytes.unsigned_abs()) as i64;
    if bytes < 0 { -whole } else { whole }
}

/// The ordinary line: the total, the known items, the rest, and what the
/// driver was asked for.
fn short(total: u64, rows: &[Row; COUNT], rose: &[i64; RISES.len()]) -> String {
    let known = known(rows);
    let mut out = format!("shared memory {} MiB = known {}", mib(total), mib(known));
    let mut open = " (";
    for ((_, name, kind, place), row) in ITEMS.iter().zip(rows) {
        if *place == Place::Shared && mib(row.bytes) != 0 {
            let about = if *kind == Known::Derived { "~" } else { "" };
            let _ = write!(out, "{open}{name} {about}{}", mib(row.bytes));
            open = ", ";
        }
    }
    if open == ", " {
        out.push(')');
    }
    let _ = write!(out, " + {} {}", rest_name(rows), signed_mib(total as i64 - known as i64));
    let mut lead = "; held by the driver for:";
    for ((_, name, kind, _), row) in ITEMS.iter().zip(rows) {
        if *kind == Known::CountOnly && row.live != 0 {
            let _ = write!(out, "{lead} {} {name}", row.live);
            lead = ",";
        }
    }
    let mut lead = "; the rest rose";
    for ((_, name), bytes) in RISES.iter().zip(rose) {
        if signed_mib(*bytes) != 0 {
            let _ = write!(out, "{lead} {} while {name}", signed_mib(*bytes));
            lead = ",";
        }
    }
    out
}

/// Every item with how its figure is known, for the measuring build.
fn table(rows: &[Row; COUNT], unwatched: u64) -> String {
    let mut out = String::from("shared-ledger");
    for ((_, name, kind, place), row) in ITEMS.iter().zip(rows).filter(|(_, row)| **row != Row::default()) {
        let kind = match kind {
            Known::Exact => "exact",
            Known::Derived => "derived",
            Known::CountOnly => "count",
        };
        let _ = write!(out, " [{name}: live {} made {}", row.live, row.made);
        if row.bytes != 0 {
            let _ = write!(out, " KiB {}", row.bytes >> 10);
        }
        if row.bracketed != 0 {
            let _ = write!(out, " total moved {} KiB around {}", row.moved / 1024, row.bracketed);
        }
        let _ = write!(out, " {kind}{}]", if *place == Place::Shared { "" } else { " not in the sum" });
    }
    if unwatched != 0 {
        let _ = write!(out, " ends not told: {unwatched}");
    }
    out
}

/// What a stop and a removal report add to the memory figures: the last total
/// against the items as they are now. No device, no lock.
#[cold]
pub(crate) fn report(out: &mut String) {
    let total = TOTAL.load(Ordering::Relaxed);
    if total == u64::MAX {
        return;
    }
    let rows = rows();
    let _ = write!(out, "; {}", short(total, &rows, &rose()));
    if let Ok(places) = PLACES.try_lock() {
        let _ = write!(out, "; {places}");
    }
    if enginehook_telemetry::enabled() {
        let _ = write!(out, "; {}", table(&rows, UNWATCHED.load(Ordering::Relaxed)));
    }
}

/// The highest figures a line told: the unexplained part, then each item.
#[derive(Debug, Default)]
struct Told {
    rest: u64,
    items: [u64; COUNT],
}

impl Told {
    /// What passed its told figure by [`NEWS`].
    fn news(&self, rest: u64, rows: &[Row; COUNT]) -> Vec<&'static str> {
        let grown = |now: u64, told: u64| now > told.saturating_add(NEWS);
        let mut out: Vec<_> = grown(rest, self.rest).then_some("the part without an item").into_iter().collect();
        out.extend(ITEMS.iter().zip(rows).zip(self.items).filter(|((_, row), told)| grown(row.bytes, *told)).map(|(((_, name, ..), _), _)| *name));
        out
    }

    fn tell(&mut self, rest: u64, rows: &[Row; COUNT]) {
        self.rest = self.rest.max(rest);
        self.items.iter_mut().zip(rows).for_each(|(told, row)| *told = row.bytes.max(*told));
    }
}

/// The reader's state, on the heap reserve thread.
#[derive(Default)]
pub(crate) struct Ledger {
    before: Option<(i64, [Row; COUNT])>,
    /// The driver's part of the card's memory at the last reading.
    card_before: Option<i64>,
    told: Told,
    /// The steps a line was written for, and when the world came.
    steps: u64,
    world_ms: Option<u64>,
}

/// Sets `item` to what its owner reads at once.
fn set(item: Item, count: u64, bytes: u64) {
    let t = &TALLIES[item as usize];
    t.made.store(count, Ordering::Relaxed);
    t.bytes.store(bytes, Ordering::Relaxed);
}

/// The allocator's pools and heaps, and what must have left the card.
/// Answers the bytes of our card heaps.
fn read_pools(allocator: &Allocator, video: &VideoMemory) -> u64 {
    let (rows, dedicated) = allocator.stats();
    let held = |class: HeapKind| {
        let pools = rows.iter().filter(|r| r.class == Some(class));
        let (blocks, bytes) = pools.fold((0, 0), |(n, b), r| (n + r.blocks as u64, b + r.heap_bytes));
        let alone: u64 = dedicated.iter().filter(|(c, _)| *c == class).map(|(_, b)| b).sum();
        (blocks + u64::from(alone != 0), bytes + alone)
    };
    for (item, class) in [(Item::UploadPools, HeapKind::Upload), (Item::ReadbackPools, HeapKind::Readback), (Item::GpuUpload, HeapKind::GpuUpload)] {
        let (count, bytes) = held(class);
        set(item, count, bytes);
    }
    // Our card heaps are all resident only if the card holds that much.
    let arena = TALLIES[Item::ArenaCard as usize].bytes.load(Ordering::Relaxed);
    let ours = held(HeapKind::Default).1 + held(HeapKind::GpuUpload).1 + arena;
    let out = ours.saturating_sub(video.local.usage);
    set(Item::MovedOut, u64::from(out != 0), out);
    ours
}

/// The driver's command memory by whose lists it serves, as the memory build
/// measures it. Other builds have no figure and leave it in the rest.
fn read_commands() {
    use enginehook_telemetry::doing::{Doing, card};
    for (item, what) in [
        (Item::CommandTitle, Doing::CommandTitle),
        (Item::CommandUpload, Doing::CommandUpload),
        (Item::CommandTimers, Doing::CommandTimers),
        (Item::CommandOther, Doing::CommandOther),
    ] {
        let (blocks, bytes) = card(what);
        set(item, blocks, bytes);
    }
}

/// The name of what no item holds: command memory first, unless it is measured.
fn rest_name(rows: &[Row; COUNT]) -> &'static str {
    if rows[Item::CommandTitle as usize].bytes != 0 { "without a name" } else { "the driver's command memory and the rest" }
}

impl Ledger {
    /// Books the driver's part of the card's memory (`usage` less `ours` and
    /// the named items) under what was made since the last reading. Before
    /// [`Ledger::step`], which moves that reading on.
    fn step_card(&mut self, usage: u64, ours: u64, rows: &[Row; COUNT]) -> [i64; RISES.len()] {
        let named: u64 = CARD.iter().map(|&item| rows[item as usize].bytes).sum();
        let rest = usage as i64 - ours as i64 - named as i64;
        let mut rose = [0; RISES.len()];
        if let (Some(before), Some((_, old))) = (self.card_before, &self.before) {
            rose[Rise::of(old, rows) as usize] = rest - before;
        }
        self.card_before = Some(rest);
        rose
    }

    /// Books one reading; answers why a line is due, if one is.
    fn step(&mut self, now_ms: u64, total: u64, rows: &[Row; COUNT], reached: u64) -> Option<String> {
        let rest = total as i64 - known(rows) as i64;
        let first = self.before.is_none();
        if let Some((before, old)) = &self.before {
            ROSE[Rise::of(old, rows) as usize].fetch_add(rest - before, Ordering::Relaxed);
        }
        self.before = Some((rest, *rows));
        let new = reached & !self.steps;
        self.steps |= reached;
        let why = if first {
            Some("after the device opened".to_owned())
        } else if new & Step::World as u64 != 0 {
            self.world_ms = Some(now_ms);
            Some("after the first world frame".to_owned())
        } else if new & Step::Pipelines as u64 != 0 {
            Some("after the pipelines were loaded".to_owned())
        } else if self.world_ms.is_some_and(|at| now_ms >= at + SETTLED_MS) {
            self.world_ms = None;
            Some("30 s into the world".to_owned())
        } else {
            let news = self.told.news(rest.max(0) as u64, rows);
            (!news.is_empty()).then(|| format!("grew: {}", news.join(", ")))
        };
        if why.is_some() {
            self.told.tell(rest.max(0) as u64, rows);
        }
        why
    }

    /// One reading of the reserve thread; `windows` words the card's windows.
    pub(crate) fn read(&mut self, now_ms: u64, video: &VideoMemory, allocator: Option<&Allocator>, windows: impl FnOnce() -> String) {
        let ours = allocator.map(|allocator| read_pools(allocator, video));
        read_commands();
        let total = video.shared.usage;
        TOTAL.store(total, Ordering::Relaxed);
        let windows = windows();
        if let Ok(mut kept) = PLACES.lock() {
            kept.clone_from(&windows);
        }
        let rows = rows();
        // The dedicated heaps are counted in a measuring build only.
        if let Some(ours) = ours.filter(|_| enginehook_telemetry::enabled()) {
            let rose = self.step_card(video.local.usage, ours, &rows);
            CARD_ROSE.iter().zip(rose).for_each(|(total, rose)| _ = total.fetch_add(rose, Ordering::Relaxed));
        }
        let Some(why) = self.step(now_ms, total, &rows, REACHED.load(Ordering::Relaxed)) else { return };
        enginehook_contract::elog!(perf, info, "{why}: {}; {}", short(total, &rows, &rose()), windows);
        if enginehook_telemetry::enabled() {
            enginehook_contract::elog!(perf, info, "{}", table(&rows, UNWATCHED.load(Ordering::Relaxed)));
            #[cfg(feature = "telemetry")]
            if let Some(line) = crate::storage::flow_line() {
                enginehook_contract::elog!(perf, info, "{why}: {line}");
            }
        }
    }
}

/// The backend's adapter is known: [`around`] can read the total.
pub(crate) fn started(budget: Budget) {
    let _ = READER.set(budget);
    if enginehook_telemetry::enabled() {
        super::memory_detail::register_cache(detail);
    }
}

/// The items as rows of the measuring build's `mem-detail.tsv`.
fn detail() -> Vec<super::memory_detail::CacheReading> {
    let rows = rows();
    let row = |((_, name, kind, place), row): (&(Item, &'static str, Known, Place), &Row)| super::memory_detail::CacheReading {
        name: *name,
        count: row.live,
        bytes: row.bytes,
        note: format!("{kind:?} {place:?} moved={} around={}", row.moved, row.bracketed),
    };
    ITEMS.iter().zip(&rows).filter(|(_, row)| **row != Row::default()).map(row).collect()
}

#[cfg(test)]
#[path = "tests/shared_ledger.rs"]
mod tests;
