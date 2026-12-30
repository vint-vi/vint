//! Who asked Windows for the process's memory: every live block of every OS
//! heap by the module that asked and by what its thread was asking the driver
//! for ([`enginehook_telemetry::doing`]), and every range of pages by the first caller
//! outside the system's own libraries. This is what names the memory of the
//! graphics driver, of the D3D12 runtime and of the other libraries: they tell
//! nobody themselves.
//!
//! The `telemetry-memory` build only: seven entries of `ntdll.dll` lead here
//! from the first line of `main` ([`install`]) and then to the original. A
//! Windows whose code cannot be moved leaves one out, and the report says so.
//! Blocks made before that are not known; their number is in the report too.
//!
//! Every heap call of the process passes here. Nothing on that way allocates,
//! waits without an end or panics.

mod card;
mod table;
mod trail;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use enginehook_telemetry::doing;
use table::{Blocks, Found};

/// Modules told apart; the last one stands for all that find no place.
const MODULES: usize = 128;
/// What a thread can be doing: the names of `doing`, and [`OWN_THREADS`].
const DOINGS: usize = 64;
/// A thread the calling module started itself, outside our calls.
const OWN_THREADS: usize = DOINGS - 1;
const OWN_THREADS_NAME: &str = "its own threads";

/// Bits of the thread's word above `doing`'s byte: inside a hook, and the
/// module its thread starts in, plus one.
const INSIDE: usize = 1 << 8;
const START_AT: u32 = 16;

/// The module of code that no image holds: the title and generated code.
const NO_IMAGE: usize = 0;
const MORE: usize = MODULES - 1;
/// The libraries a caller asks through: a caller there is not the owner.
const THROUGH: [&str; 7] = ["ntdll.dll", "kernelbase.dll", "kernel32.dll", "ucrtbase.dll", "msvcrt.dll", "combase.dll", "oleaut32.dll"];

struct Module {
    base: AtomicUsize,
    end: AtomicUsize,
}

static KNOWN: [Module; MODULES] = [const { Module { base: AtomicUsize::new(0), end: AtomicUsize::new(0) } }; MODULES];
/// Entries of [`KNOWN`] in use; the first [`THROUGH`] ones are fixed.
static USED: AtomicUsize = AtomicUsize::new(1 + THROUGH.len());

struct Sum {
    blocks: AtomicU64,
    bytes: AtomicU64,
}

static HEAP: [Sum; MODULES * DOINGS] = [const { Sum { blocks: AtomicU64::new(0), bytes: AtomicU64::new(0) } }; MODULES * DOINGS];
/// Heap blocks by address: owner and size.
static BLOCKS: Blocks<256> = Blocks::new();
/// Ranges of pages by address: owner and the place that asked.
static PAGES: Blocks<16> = Blocks::new();
/// Ranges of pages an OS heap took for itself, inside one of its calls.
static OF_HEAPS: Blocks<16> = Blocks::new();
/// Frees of a block that was not booked (made before the hooks, or missed).
static UNKNOWN_FREES: AtomicU64 = AtomicU64::new(0);
/// Entries that lead here, one bit each.
static INSTALLED: AtomicU32 = AtomicU32::new(0);

static ALLOCATE: AtomicUsize = AtomicUsize::new(0);
static REALLOCATE: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);
static DESTROY: AtomicUsize = AtomicUsize::new(0);
static VIRTUAL: AtomicUsize = AtomicUsize::new(0);
static VIRTUAL_EX: AtomicUsize = AtomicUsize::new(0);
static VIRTUAL_FREE: AtomicUsize = AtomicUsize::new(0);

const ENTRIES: [&str; 7] = [
    "RtlAllocateHeap",
    "RtlReAllocateHeap",
    "RtlFreeHeap",
    "RtlDestroyHeap",
    "NtAllocateVirtualMemory",
    "NtAllocateVirtualMemoryEx",
    "NtFreeVirtualMemory",
];

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationThread(thread: *mut c_void, class: i32, out: *mut c_void, bytes: u32, written: *mut u32) -> i32;
}

/// This thread is inside a hook until the value is dropped; `None` when it
/// already was: the system's own nested calls belong to the outer one.
struct Inside;

impl Inside {
    #[inline]
    fn enter() -> Option<Self> {
        let word = doing::get();
        if word & INSIDE != 0 {
            return None;
        }
        doing::set(word | INSIDE);
        Some(Self)
    }
}

impl Drop for Inside {
    #[inline]
    fn drop(&mut self) {
        doing::set(doing::get() & !INSIDE);
    }
}

fn holds(module: &Module, address: usize) -> bool {
    address >= module.base.load(Ordering::Acquire) && address < module.end.load(Ordering::Acquire)
}

/// The module that holds `address`, entered on its first call.
fn module_of(address: usize) -> usize {
    let used = USED.load(Ordering::Acquire).min(MORE);
    if let Some(at) = KNOWN[1..used].iter().position(|m| holds(m, address)) {
        return at + 1;
    }
    let Some((base, end)) = image(address) else { return NO_IMAGE };
    // Two threads may both enter one: the names join them again.
    let at = USED.fetch_add(1, Ordering::AcqRel);
    if at >= MORE {
        USED.store(MORE, Ordering::Release);
        return MORE;
    }
    KNOWN[at].base.store(base, Ordering::Release);
    KNOWN[at].end.store(end, Ordering::Release);
    at
}

/// The ends of the image that holds `address`.
fn image(address: usize) -> Option<(usize, usize)> {
    use windows_sys::Win32::System::Memory::{MEM_IMAGE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: a plain structure the call fills.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: reads the map of this process.
    let got = unsafe { VirtualQuery(address as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    if got == 0 || info.Type != MEM_IMAGE {
        return None;
    }
    let base = info.AllocationBase as usize;
    // SAFETY: a mapped image starts with its headers: `e_lfanew` at 0x3C,
    // `SizeOfImage` 0x50 behind it.
    let size = unsafe { (((base + *((base + 0x3C) as *const u32) as usize) + 0x50) as *const u32).read_unaligned() } as usize;
    Some((base, base + size))
}

/// The owner of a call from `caller`: its module (the first one that is not
/// the system's when it asked through one) and what the thread is doing.
fn owner(caller: usize) -> (u16, usize) {
    let (mut module, mut place) = (module_of(caller), caller);
    if (1..=THROUGH.len()).contains(&module) {
        let mut frames = [std::ptr::null_mut::<c_void>(); 24];
        // SAFETY: a writable array of the length passed.
        let n = unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut())
        };
        // This file's own frames come first: they are passed by, up to the caller.
        let own = own_module();
        let mut callers = frames[..n as usize].iter().map(|f| (module_of(*f as usize), *f as usize)).peekable();
        while callers.next_if(|&(m, _)| m == own).is_some() {}
        if let Some(found) = callers.find(|&(m, _)| !(1..=THROUGH.len()).contains(&m)) {
            (module, place) = found;
        }
    }
    let word = doing::get();
    let mut what = word & doing::DOING;
    if what == 0 && start_module(word) == module + 1 {
        what = OWN_THREADS;
    }
    ((module * DOINGS + what.min(OWN_THREADS)) as u16, place)
}

fn own_module() -> usize {
    static OWN: AtomicUsize = AtomicUsize::new(0);
    match OWN.load(Ordering::Relaxed) {
        0 => {
            let own = module_of(own_module as *const () as usize);
            OWN.store(own, Ordering::Relaxed);
            own
        }
        own => own,
    }
}

/// The module this thread starts in, plus one; asked once a thread.
fn start_module(word: usize) -> usize {
    let known = word >> START_AT;
    if known != 0 {
        return known;
    }
    const START_ADDRESS: i32 = 9;
    const THIS_THREAD: *mut c_void = -2isize as *mut c_void;
    let mut start = 0usize;
    // SAFETY: the pseudo handle of this thread and a word to write.
    unsafe { NtQueryInformationThread(THIS_THREAD, START_ADDRESS, (&raw mut start).cast(), size_of::<usize>() as u32, std::ptr::null_mut()) };
    let module = module_of(start) + 1;
    doing::set(doing::get() | module << START_AT);
    module
}

fn count(found: Found, more: bool) {
    let Some(sum) = HEAP.get(found.owner as usize) else { return };
    if more {
        sum.blocks.fetch_add(1, Ordering::Relaxed);
        sum.bytes.fetch_add(found.value, Ordering::Relaxed);
    } else {
        sum.blocks.fetch_sub(1, Ordering::Relaxed);
        sum.bytes.fetch_sub(found.value, Ordering::Relaxed);
    }
}

fn book(block: usize, owner: u16, bytes: usize) -> Found {
    let found = Found { owner, value: bytes as u64 };
    let (booked, old) = BLOCKS.add(block, owner, bytes as u64);
    if let Some(old) = old {
        // Its heap was destroyed whole, or its free found the shard taken.
        count(old, false);
        trail::unbook(block, old);
    }
    if booked {
        count(found, true);
    }
    found
}

fn unbook(block: usize) -> Option<Found> {
    let found = BLOCKS.take(block);
    match found {
        Some(found) => count(found, false),
        None => _ = UNKNOWN_FREES.fetch_add(1, Ordering::Relaxed),
    }
    found
}

/// The original behind `at`, called with the arguments of the entry.
macro_rules! original {
    ($at:ident, fn($($t:ty),*) -> $r:ty) => {
        // SAFETY: `detour_export` stored the moved entry of this very function
        // before the first call could reach the hook.
        unsafe { std::mem::transmute::<usize, unsafe extern "system-unwind" fn($($t),*) -> $r>($at.load(Ordering::Acquire)) }
    };
}

/// `RtlAllocateHeap(heap, flags, size)`: hands on the caller's address as a
/// fourth argument, in a register the callee may use as it likes.
#[unsafe(naked)]
unsafe extern "system-unwind" fn allocate_entry(_heap: usize, _flags: u32, _size: usize) -> usize {
    std::arch::naked_asm!("mov r9, [rsp]", "jmp {}", sym allocate)
}

unsafe extern "system-unwind" fn allocate(heap: usize, flags: u32, size: usize, caller: usize) -> usize {
    let original = original!(ALLOCATE, fn(usize, u32, usize) -> usize);
    let inside = Inside::enter();
    // SAFETY: the caller's own arguments.
    let block = unsafe { original(heap, flags, size) };
    if inside.is_some() && block != 0 {
        let (owner, place) = owner(caller);
        trail::book(block, book(block, owner, size), place);
    }
    block
}

unsafe extern "system-unwind" fn reallocate(heap: usize, flags: u32, block: usize, size: usize) -> usize {
    let original = original!(REALLOCATE, fn(usize, u32, usize, usize) -> usize);
    let Some(_inside) = Inside::enter() else {
        // SAFETY: the caller's own arguments.
        return unsafe { original(heap, flags, block, size) };
    };
    // Before the call: the old address may be another's right after.
    let old = unbook(block);
    let place = old.and_then(|old| trail::unbook(block, old));
    // SAFETY: as above.
    let moved = unsafe { original(heap, flags, block, size) };
    // It stays its first owner's. A block that could not grow is still there.
    if let Some(old) = old {
        let (at, size) = if moved == 0 { (block, old.value as usize) } else { (moved, size) };
        trail::moved(at, book(at, old.owner, size), place);
    }
    moved
}

unsafe extern "system-unwind" fn free(heap: usize, flags: u32, block: usize) -> usize {
    let original = original!(FREE, fn(usize, u32, usize) -> usize);
    let inside = Inside::enter();
    if inside.is_some()
        && block != 0
        && let Some(found) = unbook(block)
    {
        trail::unbook(block, found);
    }
    // SAFETY: the caller's own arguments.
    unsafe { original(heap, flags, block) }
}

/// Heaps destroyed with blocks still booked: those stay in the figures.
static DESTROYED: AtomicU64 = AtomicU64::new(0);

unsafe extern "system-unwind" fn destroy(heap: usize) -> usize {
    DESTROYED.fetch_add(1, Ordering::Relaxed);
    let original = original!(DESTROY, fn(usize) -> usize);
    // SAFETY: the caller's own argument.
    unsafe { original(heap) }
}

const THIS_PROCESS: usize = usize::MAX;
const RESERVE: u32 = 0x2000;
const RELEASE: u32 = 0x8000;

/// Whether an allocation call makes a new range: it reserves, or it asks for
/// pages at no address of its own.
fn makes(process: usize, base: *const usize, kind: u32) -> bool {
    // SAFETY: the callers' in-out word, which the system reads next.
    process == THIS_PROCESS && !base.is_null() && (kind & RESERVE != 0 || unsafe { *base } == 0)
}

fn book_pages(base: *const usize) {
    // SAFETY: the call that succeeded wrote it.
    let base = unsafe { *base };
    // The system libraries' first frame leads `owner` up the stack.
    let (owner, place) = owner(KNOWN[1].base.load(Ordering::Acquire));
    let module = owner as usize / DOINGS;
    // Of code in no image the address itself, of ours no caller further up.
    let place = if module == NO_IMAGE { place as u64 } else { trail::trail(module, place) };
    PAGES.add(base, owner, place);
}

/// Books pages taken inside another call that is booked: the OS heap's own.
/// Our tables' are left alone.
fn book_nested(process: usize, base: *const usize, kind: u32) -> bool {
    doing::get() & table::GROWING == 0 && makes(process, base, kind)
}

unsafe extern "system-unwind" fn virtual_allocate(process: usize, base: *mut usize, zero: usize, size: *mut usize, kind: u32, protect: u32) -> i32 {
    let original = original!(VIRTUAL, fn(usize, *mut usize, usize, *mut usize, u32, u32) -> i32);
    // Pages of an OS heap, asked for inside one of its calls, are the heap's.
    let inside = Inside::enter();
    let new = inside.is_some() && makes(process, base, kind);
    let nested = inside.is_none() && book_nested(process, base, kind);
    // SAFETY: the caller's own arguments.
    let status = unsafe { original(process, base, zero, size, kind, protect) };
    if new && status >= 0 {
        book_pages(base);
    }
    if nested && status >= 0 {
        // SAFETY: the call that succeeded wrote it.
        OF_HEAPS.add(unsafe { *base }, 0, 0);
    }
    status
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system-unwind" fn virtual_allocate_ex(
    process: usize,
    base: *mut usize,
    size: *mut usize,
    kind: u32,
    protect: u32,
    extended: usize,
    count: u32,
) -> i32 {
    let original = original!(VIRTUAL_EX, fn(usize, *mut usize, *mut usize, u32, u32, usize, u32) -> i32);
    let inside = Inside::enter();
    let new = inside.is_some() && makes(process, base, kind);
    let nested = inside.is_none() && book_nested(process, base, kind);
    // SAFETY: the caller's own arguments.
    let status = unsafe { original(process, base, size, kind, protect, extended, count) };
    if new && status >= 0 {
        book_pages(base);
    }
    if nested && status >= 0 {
        // SAFETY: the call that succeeded wrote it.
        OF_HEAPS.add(unsafe { *base }, 0, 0);
    }
    status
}

unsafe extern "system-unwind" fn virtual_free(process: usize, base: *mut usize, size: *mut usize, kind: u32) -> i32 {
    let original = original!(VIRTUAL_FREE, fn(usize, *mut usize, *mut usize, u32) -> i32);
    let inside = Inside::enter();
    let mut taken = None;
    let gives = process == THIS_PROCESS && kind & RELEASE != 0 && !base.is_null() && doing::get() & table::GROWING == 0;
    if gives {
        // SAFETY: the caller's in-out word.
        OF_HEAPS.take(unsafe { *base });
    }
    if inside.is_some() && gives {
        // SAFETY: the caller's in-out word.
        let base = unsafe { *base };
        taken = PAGES.take(base).map(|found| (base, found));
    }
    // SAFETY: the caller's own arguments.
    let status = unsafe { original(process, base, size, kind) };
    if let (Some((base, found)), true) = (taken, status < 0) {
        PAGES.add(base, found.owner, found.value);
    }
    status
}

/// Leads the entries here. The first thing `main` does, so that little is
/// allocated before; the threads that loaded the libraries may still be in
/// these very entries. Nothing in another build.
pub fn install() {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    if !cfg!(feature = "telemetry-memory") || !doing::start() {
        return;
    }
    for (module, name) in KNOWN[1..].iter().zip(THROUGH) {
        let name = std::ffi::CString::new(name).expect("no zero in it");
        // SAFETY: a terminated name; loads nothing.
        let base = unsafe { GetModuleHandleA(name.as_ptr().cast()) } as usize;
        // One that is not loaded yet keeps an empty range and counts as itself.
        if let Some((base, end)) = (base != 0).then(|| image(base)).flatten() {
            module.base.store(base, Ordering::Release);
            module.end.store(end, Ordering::Release);
        }
    }
    let hooks: [(usize, &AtomicUsize); ENTRIES.len()] = [
        (allocate_entry as *const () as usize, &ALLOCATE),
        (reallocate as *const () as usize, &REALLOCATE),
        (free as *const () as usize, &FREE),
        (destroy as *const () as usize, &DESTROY),
        (virtual_allocate as *const () as usize, &VIRTUAL),
        (virtual_allocate_ex as *const () as usize, &VIRTUAL_EX),
        (virtual_free as *const () as usize, &VIRTUAL_FREE),
    ];
    // SAFETY: `ntdll.dll` is in every process.
    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    for (bit, (name, (hook, original))) in ENTRIES.iter().zip(hooks).enumerate() {
        let name = std::ffi::CString::new(*name).expect("no zero in it");
        // SAFETY: a loaded module and a terminated name.
        let Some(target) = (unsafe { GetProcAddress(ntdll, name.as_ptr().cast()) }) else { continue };
        // SAFETY: an export's first instruction; the hook has its signature.
        if unsafe { enginehook_seam::detour_export(target as usize, hook, original) }.is_ok() {
            INSTALLED.fetch_or(1 << bit, Ordering::Relaxed);
        }
    }
    card::install();
}

/// The entries that could not be led here.
pub fn left_out() -> Vec<&'static str> {
    let installed = INSTALLED.load(Ordering::Relaxed);
    ENTRIES.iter().enumerate().filter(|(bit, _)| installed & 1 << bit == 0).map(|(_, name)| *name).chain(card::left_out()).collect()
}

/// The graphics kernel's live blocks by what our calls were for.
pub fn card_memory() -> Vec<Row> {
    card::rows()
}

/// One owner's live blocks of the OS heaps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub blocks: u64,
    pub bytes: u64,
}

/// `module: doing` of an owner; a module's plain name where nothing is added.
fn name_of(owner: usize, module_name: &dyn Fn(usize) -> String) -> String {
    let (module, what) = (owner / DOINGS, owner % DOINGS);
    let module = module_name(module);
    match what {
        OWN_THREADS => format!("{module}: {OWN_THREADS_NAME}"),
        _ => format!("{module}: {}", doing::NAMES.get(what).copied().unwrap_or("?")),
    }
}

/// The file name of module `at`, looked up now.
fn module_name(at: usize) -> String {
    match at {
        NO_IMAGE => "title or generated code".into(),
        MORE => "more modules".into(),
        _ => {
            let base = KNOWN[at].base.load(Ordering::Acquire);
            crate::measure::thread_profile::module_name(base).unwrap_or_else(|| "a module since unloaded".into())
        }
    }
}

/// Every owner's live heap blocks, by name.
pub fn heap() -> Vec<Row> {
    let mut rows = std::collections::BTreeMap::<String, (u64, u64)>::new();
    for (owner, sum) in HEAP.iter().enumerate() {
        let (blocks, bytes) = (sum.blocks.load(Ordering::Relaxed), sum.bytes.load(Ordering::Relaxed));
        if blocks != 0 {
            let row = rows.entry(name_of(owner, &module_name)).or_default();
            *row = (row.0 + blocks, row.1 + bytes);
        }
    }
    rows.into_iter().map(|(name, (blocks, bytes))| Row { name, blocks, bytes }).collect()
}

/// The base of the allocation `address` lies in.
fn allocation(address: usize) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: a plain structure the call fills.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: reads the map of this process.
    let got = unsafe { VirtualQuery(address as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    (got != 0 && address != 0).then_some(info.AllocationBase as usize)
}

/// The two places of a [`trail`] of `module`: the asker's, and ours above it.
fn places(module: usize, trail: u64) -> (usize, Option<usize>) {
    let at = |module: usize, offset: u64| KNOWN[module].base.load(Ordering::Acquire) + offset as usize;
    let ours = trail >> 32;
    (at(module, trail & 0xFFFF_FFFF), (ours != 0).then(|| at(own_module(), ours)))
}

/// Who asked for the range of pages at `base`, from which address, and the
/// call of ours it served.
pub fn pages(base: usize) -> Option<(String, usize, Option<usize>)> {
    let found = PAGES.get(base)?;
    let module = found.owner as usize / DOINGS;
    let (place, ours) = if module == NO_IMAGE { (found.value as usize, None) } else { places(module, found.value) };
    Some((name_of(found.owner as usize, &module_name), place, ours))
}

/// Heap blocks by the place that asked and the call of ours above it, of the
/// owners whose name says no work or a whole start-up step:
/// `(owner, place, ours, blocks, bytes)`.
pub fn heap_places() -> Vec<(String, usize, Option<usize>, u64, u64)> {
    let sums = trail::sums(|block| BLOCKS.get(block));
    const STEPS: [doing::Doing; 2] = [doing::Doing::DeviceOpen, doing::Doing::StorageOpen];
    let unmarked = |owner: u16| {
        let what = owner as usize % DOINGS;
        matches!(what, 0 | OWN_THREADS) || STEPS.iter().any(|&step| step as usize == what)
    };
    let mut names = std::collections::HashMap::new();
    let rows = sums.into_iter().filter(|((owner, _), _)| unmarked(*owner)).map(|((owner, trail), (blocks, bytes))| {
        let (place, ours) = places(owner as usize / DOINGS, trail);
        (names.entry(owner).or_insert_with(|| name_of(owner as usize, &module_name)).clone(), place, ours, blocks, bytes)
    });
    let mut rows: Vec<_> = rows.collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.4));
    rows
}

/// What a walk asks of the ranges no layout names.
pub struct Names {
    tables: Vec<usize>,
    /// Start, end, and what its heap blocks sum to by owner.
    ranges: Vec<(usize, usize, std::collections::HashMap<u16, u64>)>,
}

impl Names {
    /// Looks every heap block up in `ranges` (start and end, in order).
    pub fn of(ranges: impl Iterator<Item = (usize, usize)>) -> Self {
        let tables = BLOCKS.own_pages().into_iter().chain(PAGES.own_pages()).chain(OF_HEAPS.own_pages());
        let tables = tables.chain(trail::own_pages()).chain(card::own_pages()).collect();
        let mut ranges: Vec<_> = ranges.map(|(start, end)| (start, end, std::collections::HashMap::new())).collect();
        if !ranges.is_empty() {
            BLOCKS.each(|block, found| {
                let at = ranges.partition_point(|r| r.1 <= block);
                if let Some(range) = ranges.get_mut(at).filter(|r| r.0 <= block) {
                    *range.2.entry(found.owner).or_default() += found.value;
                }
            });
        }
        Self { tables, ranges }
    }

    /// What the range at `base` is: a table of this file, pages of an OS heap,
    /// or card memory the CPU sees.
    pub fn name(&self, base: usize) -> Option<String> {
        if self.tables.contains(&base) {
            return Some(TABLES.into());
        }
        if OF_HEAPS.get(base).is_some() {
            return Some(HEAP_PAGES.into());
        }
        // The blocks of a destroyed heap stay booked: they speak last.
        let seen = card::seen(base).map(|what| format!("card memory the CPU sees: {what}"));
        seen.or_else(|| self.blocks_in(base).map(|_| HEAP_PAGES.into()))
    }

    /// The owner with the most bytes in the range at `base`, and all its bytes.
    pub fn blocks_in(&self, base: usize) -> Option<(String, u64)> {
        let at = self.ranges.binary_search_by_key(&base, |r| r.0).ok()?;
        let owners = &self.ranges[at].2;
        let (most, _) = owners.iter().max_by_key(|(_, bytes)| **bytes)?;
        Some((name_of(*most as usize, &module_name), owners.values().sum()))
    }
}

/// The pages of the tables that book all this.
pub const TABLES: &str = "measuring tables";
/// Pages an OS heap took inside its calls, that its layouts do not show; the
/// `os-heap` rows split them.
pub const HEAP_PAGES: &str = "heap-inner-pages";

/// What the figures do not know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gaps {
    pub missed: u64,
    pub unknown_frees: u64,
    pub heaps_destroyed: u64,
    /// The tables' own pages.
    pub tables: u64,
}

pub fn gaps() -> Gaps {
    Gaps {
        missed: BLOCKS.missed() + PAGES.missed() + OF_HEAPS.missed() + trail::bytes_and_missed().1,
        unknown_frees: UNKNOWN_FREES.load(Ordering::Relaxed),
        heaps_destroyed: DESTROYED.load(Ordering::Relaxed),
        tables: BLOCKS.bytes() + PAGES.bytes() + OF_HEAPS.bytes() + trail::bytes_and_missed().0,
    }
}

#[cfg(test)]
#[path = "os_owners/tests.rs"]
mod tests;
