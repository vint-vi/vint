//! The chunk probe: a diagnostic build (cargo feature `chunk-probe`,
//! compiled out of the product) that finds the title's CPU readers of
//! class-B chunk bytes after a store's place (how to run
//! it and read its log).
//!
//! - **Where**: every store's place ends with an engine function over its
//!   class-B chunks (31 call sites, F3). The TxdStore's is the Q3 release
//!   (`placed`); the 30 others are patched only in this build
//!   (`probe_install`, rows `sites/chunk-probe.toml`), each to its own
//!   [`HOOKS`] entry, which runs the same `placed` decode and step.
//! - **What**: in this build the Q3 step protects instead of decommitting:
//!   every direct class-B chunk of the place becomes `PAGE_NOACCESS` and is
//!   listed in [`Ranges`] with its store. The GPU path is untouched. A chunk
//!   in a shared 4 KiB slab block is not protected (the block holds other
//!   resources' small chunks, possibly not placed yet) and is counted.
//! - **Fault**: a vectored handler, registered first, takes an access
//!   violation whose address is in a listed range and names the reader: its
//!   instruction, the address and access, the chunk, its store and map entry,
//!   the thread and a short stack. Without `chunk-probe-continue` it stops by
//!   name (`chunk-probe-cpu-read`); with it the range is made read-write
//!   again, the reader is logged once per instruction and the title resumes,
//!   so one run lists every reader. The forced-load build (`chunk-probe-all`,
//!   `probe_all`) works page by page instead: every access opens its page for
//!   one instruction only (trap flag) and is tallied per instruction
//!   (`probe_readers`), so one chunk names every reader and how often.
//! - **Retirement**: the engine's give-back of the chunk unlists it
//!   (`Book::remove`); protected blocks are never cached for reuse
//!   (`whole = false`, as Q3), so their pages go back to the OS.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Field, Refusal, Value, hex};
use enginehook_telemetry::count;
use windows_sys::Win32::Foundation::EXCEPTION_ACCESS_VIOLATION;
use windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS;
use windows_sys::Win32::System::Memory::{PAGE_NOACCESS, VirtualProtect};

/// The seam name of the probe's rows and stop.
pub const SEAM: &str = "diagnostics/chunk-probe";
/// A CPU access to a protected class-B chunk (the probe's finding).
pub const CPU_READ: Refusal = Refusal::new("chunk-probe-cpu-read");
/// The OS refused to protect a class-B chunk.
const PROTECT_FAILED: Refusal = Refusal::new("chunk-probe-protect-failed");
/// A protected range overlapping a listed one (a chunk placed twice, or a
/// give-back that never unlisted it).
const OVERLAP: Refusal = Refusal::new("chunk-probe-range-overlap");
/// An empty range.
const EMPTY: Refusal = Refusal::new("chunk-probe-range-empty");
/// The vectored handler could not be registered.
const HANDLER_REFUSED: Refusal = Refusal::new("chunk-probe-handler-refused");

/// Stores the probe knows: the TxdStore (index [`super::placed::TXD_STORE`])
/// and the 30 rows of `sites/chunk-probe.toml`, in row order.
pub const STORES: usize = 31;

enginehook_telemetry::counters! {
    // Direct class-B chunks made inaccessible after their place (units =
    // chunks; bytes = their committed bytes).
    pub PROTECTED = "chunk-probe/protected";
    pub PROTECTED_BYTES = "chunk-probe/protected-bytes";
    // Faults in a protected range (every one, the logged readers included).
    pub FAULTS = "chunk-probe/faults";
    // Distinct reader instructions logged (continue build).
    pub READERS = "chunk-probe/readers";
}

/// One protected class-B chunk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Range {
    /// One past the last protected byte (page end of the committed span).
    pub end: usize,
    /// The store whose place protected it.
    pub store: u8,
    /// The class-B index of the chunk in the place's map.
    pub entry: u8,
    /// The map entry's size (bytes the engine asked).
    pub size: usize,
    /// Still inaccessible (the continue build makes it read-write again at
    /// its first fault).
    pub protected: bool,
    /// When its place protected it (`probe_readers::now_ms`).
    pub placed_ms: u64,
    /// Faults taken so far (forced-load build, against `FAULT_BUDGET`).
    pub faults: u32,
}

/// The protected ranges by base, disjoint. Pure bookkeeping (tests).
#[derive(Default, Debug)]
pub struct Ranges {
    by_base: BTreeMap<usize, Range>,
}

impl Ranges {
    pub const fn new() -> Self {
        Self { by_base: BTreeMap::new() }
    }

    /// Lists `base .. range.end`; refuses an empty or overlapping range.
    pub fn insert(&mut self, base: usize, range: Range) -> Result<(), Refusal> {
        if range.end <= base {
            return Err(EMPTY);
        }
        let below = self.by_base.range(..=base).next_back().is_some_and(|(_, r)| r.end > base);
        let above = self.by_base.range(base..).next().is_some_and(|(b, _)| *b < range.end);
        if below || above {
            return Err(OVERLAP);
        }
        self.by_base.insert(base, range);
        Ok(())
    }

    /// The range holding `address`: its base and record.
    pub fn find(&self, address: usize) -> Option<(usize, Range)> {
        self.by_base
            .range(..=address)
            .next_back()
            .filter(|(_, r)| address < r.end)
            .map(|(b, r)| (*b, *r))
    }

    /// Marks a listed range accessible again; false when it is not listed.
    #[cfg_attr(
        not(any(test, all(feature = "chunk-probe-continue", not(feature = "chunk-probe-all")))),
        allow(dead_code)
    )]
    pub fn unprotected(&mut self, base: usize) -> bool {
        self.by_base.get_mut(&base).map(|r| r.protected = false).is_some()
    }

    /// Counts one fault of a listed range; its new total (0: not listed).
    #[cfg_attr(not(any(test, feature = "chunk-probe-all")), allow(dead_code))]
    pub fn fault(&mut self, base: usize) -> u32 {
        self.by_base.get_mut(&base).map_or(0, |r| {
            r.faults = r.faults.saturating_add(1);
            r.faults
        })
    }

    pub fn remove(&mut self, base: usize) -> Option<Range> {
        self.by_base.remove(&base)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.by_base.len()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_empty(&self) -> bool {
        self.by_base.is_empty()
    }
}

struct State {
    ranges: Ranges,
    /// Reader instructions already logged (continue build).
    #[cfg_attr(not(all(feature = "chunk-probe-continue", not(feature = "chunk-probe-all"))), allow(dead_code))]
    readers: BTreeSet<usize>,
    /// Per-reader tallies (forced-load build).
    #[cfg(feature = "chunk-probe-all")]
    tallies: super::probe_readers::Readers,
}

/// Taken by the place (under the book's lock: book, then probe), the
/// give-back and the fault handler. No holder touches chunk bytes, so a
/// fault never happens with it held.
static STATE: Mutex<State> = Mutex::new(State {
    ranges: Ranges::new(),
    readers: BTreeSet::new(),
    #[cfg(feature = "chunk-probe-all")]
    tallies: super::probe_readers::Readers::new(),
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

static SITES: [AtomicUsize; STORES] = [const { AtomicUsize::new(0) }; STORES];
static PLACES: [AtomicUsize; STORES] = [const { AtomicUsize::new(0) }; STORES];

/// Records where store `store` is (install).
pub(super) fn name_store(store: usize, site: usize, place: usize) {
    if store < STORES {
        SITES[store].store(site, Ordering::Relaxed);
        PLACES[store].store(place, Ordering::Relaxed);
    }
}

/// Makes the committed pages `base .. base + bytes` of a placed class-B
/// chunk inaccessible and lists them. Called by `placed::release` under the
/// book's lock, in place of Q3's decommit.
pub(super) fn protect(base: usize, bytes: usize, store: u8, entry: u8, size: usize) -> Result<(), Refusal> {
    let mut state = state();
    let placed_ms = super::probe_readers::now_ms();
    let range = Range { end: base + bytes, store, entry, size, protected: true, placed_ms, faults: 0 };
    state.ranges.insert(base, range)?;
    let mut old = 0;
    // SAFETY: committed pages of an allocation the chunk seam made; the
    // listed range is in the map before any access can fault on it.
    if unsafe { VirtualProtect(base as *const c_void, bytes, PAGE_NOACCESS, &mut old) } == 0 {
        state.ranges.remove(base);
        return Err(PROTECT_FAILED);
    }
    count!(PROTECTED);
    count!(PROTECTED_BYTES, bytes);
    Ok(())
}

/// Unlists a block the engine gave back (its pages go back to the OS).
pub(super) fn forget(base: usize) {
    state().ranges.remove(base);
}

/// Registers the fault handler, first in the chain. Once.
pub(super) fn arm() -> Result<(), Refusal> {
    static ARMED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: a handler with the system signature that lives for the process.
    // The probe's fault handler is a diagnostic-build tool (feature
    // `chunk-probe`), never a product path: the reviewed marker says so.
    let armed = *ARMED.get_or_init(|| unsafe { !windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(on_fault)).is_null() }); // legacy-check: allow(chunk-probe diagnostic build only, compiled out of the product; finds class-B CPU readers)
    if armed { Ok(()) } else { Err(HANDLER_REFUSED) }
}

const CONTINUE_SEARCH: i32 = 0;
#[cfg(feature = "chunk-probe-continue")]
const CONTINUE_EXECUTION: i32 = -1;

/// One fault in a listed range.
struct Fault {
    rip: usize,
    address: usize,
    access: usize,
    rsp: usize,
    base: usize,
    range: Range,
    /// Time since the chunk's place (ms).
    since_ms: u64,
    /// Inside the place call (`None`: unknown).
    in_place: Option<bool>,
}

const fn access_name(access: usize) -> &'static str {
    match access {
        0 => "read",
        1 => "write",
        8 => "execute",
        _ => "other",
    }
}

fn store_address(table: &[AtomicUsize; STORES], store: u8) -> usize {
    table.get(usize::from(store)).map_or(0, |a| a.load(Ordering::Relaxed))
}

/// The reader as text, `key=value` pairs (the stop's fields, or the
/// continue build's log line).
fn describe(fault: &Fault, with: impl FnOnce(&[Field<'_>])) {
    let rip = enginehook_seam::stack::describe(fault.rip);
    let site = enginehook_seam::stack::describe(store_address(&SITES, fault.range.store));
    let place = match store_address(&PLACES, fault.range.store) {
        0 => "-".to_owned(),
        at => enginehook_seam::stack::describe(at),
    };
    // The title return addresses from the faulting frame up (a scan: a
    // diagnostic), and the unwound chain of this thread.
    let returns = enginehook_seam::stack::title_returns_above(fault.rsp & !7, 8);
    let stack = enginehook_seam::stack::title_chain_here(12);
    // SAFETY: no argument.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    with(&[
        ("rip", Value::Show(&rip)),
        ("access", Value::Name(access_name(fault.access))),
        ("address", hex(fault.address as u64)),
        ("chunk", hex(fault.base as u64)),
        ("chunk_end", hex(fault.range.end as u64)),
        ("offset", hex((fault.address - fault.base) as u64)),
        ("size", Value::U(fault.range.size as u64)),
        ("store", Value::U(u64::from(fault.range.store))),
        ("store_site", Value::Show(&site)),
        ("store_place", Value::Show(&place)),
        ("entry", Value::U(u64::from(fault.range.entry))),
        ("since_place_ms", Value::U(fault.since_ms)),
        (
            "in_place",
            Value::Name(match fault.in_place {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            }),
        ),
        ("thread", Value::U(u64::from(thread))),
        ("returns", Value::Show(&returns)),
        ("stack", Value::Show(&stack)),
    ]);
}

/// The vectored handler: only an access violation inside a listed range is
/// the probe's; everything else goes on to the loader's handler.
unsafe extern "system" fn on_fault(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system passes a live record and context; the context is
    // this thread's, written back when the handler resumes it.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    #[cfg(feature = "chunk-probe-all")]
    if record.ExceptionCode == windows_sys::Win32::Foundation::EXCEPTION_SINGLE_STEP {
        return stepped(context);
    }
    if record.ExceptionCode != EXCEPTION_ACCESS_VIOLATION || record.NumberParameters < 2 {
        return CONTINUE_SEARCH;
    }
    let address = record.ExceptionInformation[1];
    let state = state();
    let Some((base, range)) = state.ranges.find(address) else {
        return CONTINUE_SEARCH;
    };
    count!(FAULTS);
    let fault = Fault {
        rip: context.Rip as usize,
        address,
        access: record.ExceptionInformation[0],
        rsp: context.Rsp as usize,
        base,
        range,
        since_ms: super::probe_readers::now_ms().saturating_sub(range.placed_ms),
        in_place: super::probe_readers::in_place(),
    };
    #[cfg(feature = "chunk-probe-all")]
    return resume_paged(state, &fault, context);
    #[cfg(all(feature = "chunk-probe-continue", not(feature = "chunk-probe-all")))]
    return resume(state, &fault);
    #[cfg(not(feature = "chunk-probe-continue"))]
    {
        drop(state);
        describe(&fault, |fields| enginehook_contract::refusal::stop_with(SEAM, CPU_READ, fields));
        CONTINUE_SEARCH
    }
}

/// Continue build: the range becomes read-write, the reader is logged once
/// per instruction, the faulting instruction runs again.
#[cfg(all(feature = "chunk-probe-continue", not(feature = "chunk-probe-all")))]
fn resume(mut state: std::sync::MutexGuard<'_, State>, fault: &Fault) -> i32 {
    use windows_sys::Win32::System::Memory::PAGE_READWRITE;
    if fault.range.protected {
        let mut old = 0;
        let span = fault.range.end - fault.base;
        // SAFETY: the listed range's own pages (committed, made by the
        // chunk seam); a decommitted tail makes the whole call fail, then
        // the faulting page alone is opened.
        let opened = unsafe { VirtualProtect(fault.base as *const c_void, span, PAGE_READWRITE, &mut old) } != 0
            || unsafe { VirtualProtect((fault.address & !0xFFF) as *const c_void, 1, PAGE_READWRITE, &mut old) } != 0;
        if !opened {
            drop(state);
            tracing::error!("chunk-probe: the faulting chunk page could not be opened again; the crash goes on");
            return CONTINUE_SEARCH;
        }
        state.ranges.unprotected(fault.base);
    } else if !readable(fault.address) {
        // Opened by another thread's fault, yet still inaccessible: not the
        // probe's protection (a decommitted page). The crash goes on.
        return CONTINUE_SEARCH;
    }
    let first = state.readers.len() < MAX_READERS && state.readers.insert(fault.rip);
    drop(state);
    if first {
        log_reader(fault);
    }
    CONTINUE_EXECUTION
}

/// The reader's log line (continue build).
#[cfg(feature = "chunk-probe-continue")]
fn log_reader(fault: &Fault) {
    count!(READERS);
    describe(fault, |fields| {
        use std::fmt::Write as _;
        let mut line = format!("chunk-probe reader refusal={CPU_READ}");
        for (key, value) in fields {
            let _ = write!(line, " {key}={value}");
        }
        tracing::warn!(target: "enginehook::chunk_probe", "{line}");
    });
}

/// The x86 trap flag (`EFLAGS.TF`): one instruction, then a single-step
/// exception on the same thread.
#[cfg(feature = "chunk-probe-all")]
const TRAP_FLAG: u32 = 0x100;

#[cfg(feature = "chunk-probe-all")]
thread_local! {
    /// The page this thread's new reader opened, protected again after its
    /// one instruction (0: none).
    static STEPPING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Forced-load build: page by page, so one chunk can name several readers.
/// A new reader opens only the faulting page, runs one instruction (trap
/// flag) and the page is closed again ([`stepped`]): the next reader of the
/// same page faults too. A reader already logged opens its page for good
/// (a copy loop then faults once per page, not once per instruction).
#[cfg(feature = "chunk-probe-all")]
fn resume_paged(
    mut state: std::sync::MutexGuard<'_, State>,
    fault: &Fault,
    context: &mut windows_sys::Win32::System::Diagnostics::Debug::CONTEXT,
) -> i32 {
    use super::probe_readers::FAULT_BUDGET;
    use windows_sys::Win32::System::Memory::PAGE_READWRITE;
    let page = fault.address & !0xFFF;
    if !inaccessible(page) {
        // Opened by another thread, or not the probe's protection.
        return CONTINUE_SEARCH;
    }
    let mut old = 0;
    // SAFETY: a committed page of a listed range (made by the chunk seam).
    if unsafe { VirtualProtect(page as *const c_void, 1, PAGE_READWRITE, &mut old) } == 0 {
        drop(state);
        tracing::error!("chunk-probe: the faulting chunk page could not be opened; the crash goes on");
        return CONTINUE_SEARCH;
    }
    let step = state.ranges.fault(fault.base) <= FAULT_BUDGET;
    let first = state.tallies.record(fault.rip, fault.range.store, fault.since_ms, fault.in_place == Some(true));
    if !step {
        state.tallies.saturate(fault.rip);
    }
    drop(state);
    if first {
        log_reader(fault);
    }
    if step {
        STEPPING.with(|cell| cell.set(page));
        context.EFlags |= TRAP_FLAG;
    }
    CONTINUE_EXECUTION
}

/// The forced-load build's per-reader summary (driver: periodically and at
/// the end): count, accesses inside the place, first and last time after
/// the place.
#[cfg(feature = "chunk-probe-all")]
pub(super) fn summary() {
    let readers = state().tallies.snapshot();
    for (rip, r) in readers {
        tracing::warn!(
            target: "enginehook::chunk_probe",
            "chunk-probe reader-summary rip=\"{}\" store={} count={} in_place={} first_ms={} last_ms={} saturated={}",
            enginehook_seam::stack::describe(rip),
            r.store,
            r.count,
            r.in_place,
            r.first_ms,
            r.last_ms,
            r.saturated
        );
    }
}

/// The single step after a new reader: its page becomes inaccessible again.
#[cfg(feature = "chunk-probe-all")]
fn stepped(context: &mut windows_sys::Win32::System::Diagnostics::Debug::CONTEXT) -> i32 {
    let page = STEPPING.with(|cell| cell.replace(0));
    if page == 0 {
        return CONTINUE_SEARCH;
    }
    context.EFlags &= !TRAP_FLAG;
    // Still listed: the engine has not given the chunk back meanwhile.
    if state().ranges.find(page).is_some() {
        let mut old = 0;
        // SAFETY: the page this thread opened one instruction ago.
        let _ = unsafe { VirtualProtect(page as *const c_void, 1, PAGE_NOACCESS, &mut old) };
    }
    CONTINUE_EXECUTION
}

/// Whether `page` is committed and inaccessible (the probe's protection).
#[cfg(feature = "chunk-probe-all")]
fn inaccessible(page: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data, filled by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a query of this process's address space into a local.
    let n = unsafe { VirtualQuery(page as *const c_void, &mut info, size_of_val(&info)) };
    n != 0 && info.State == MEM_COMMIT && info.Protect == PAGE_NOACCESS
}

/// Distinct readers the continue build logs at most.
#[cfg(all(feature = "chunk-probe-continue", not(feature = "chunk-probe-all")))]
const MAX_READERS: usize = 4096;

/// Whether the page holding `address` is committed read-write (as the
/// chunk seam commits it and the probe opens it again).
#[cfg(all(feature = "chunk-probe-continue", not(feature = "chunk-probe-all")))]
fn readable(address: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery};
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a query of this process's address space into a local.
    let n = unsafe { VirtualQuery(address as *const c_void, &mut info, size_of_val(&info)) };
    n != 0 && info.State == MEM_COMMIT && info.Protect == PAGE_READWRITE
}

/// The listed ranges (tests).
#[cfg(test)]
pub(super) fn listed(address: usize) -> Option<(usize, Range)> {
    state().ranges.find(address)
}

/// One hook per non-TxdStore store (rows of `sites/chunk-probe.toml` in
/// order: row `i` is store `i + 1`).
type Hook = extern "system" fn(*const u8);

extern "system" fn store_placed<const STORE: u8>(map: *const u8) {
    super::placed::placed(map, STORE);
}

macro_rules! hooks {
    ($($store:literal)*) => { [$(store_placed::<$store> as Hook,)*] };
}

pub(super) const HOOKS: [Hook; STORES - 1] =
    hooks!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30);
