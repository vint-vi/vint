//! Does the console CPU's instructions a PC processor may lack, from the illegal-instruction
//! handler, and rewrites the places where it can so that they fault only once.
//! Instruction behaviour: AMD64 Architecture Programmer's Manual, volume 3.

#[path = "console_insn_decode.rs"]
mod decode;
#[path = "console_insn_insertq.rs"]
mod insertq;

use decode::ConsoleOnly;
use std::{
    arch::x86_64::cmpxchg16b,
    cell::Cell,
    collections::BTreeMap,
    ffi::c_void,
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed, Ordering::SeqCst},
    },
};
use windows_sys::Win32::System::{
    Diagnostics::Debug::{CONTEXT, FlushInstructionCache, M128A},
    Memory::{
        MEM_COMMIT, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE,
        VirtualAlloc, VirtualProtect, VirtualQuery,
    },
    Performance::QueryPerformanceCounter,
    Threading::{GetCurrentProcess, GetCurrentProcessorNumber},
};

const NOT_OURS: i32 = 0;
const CONTINUE: i32 = -1;

const LINE: usize = 64;
/// `clzero; add rax, 64; cmp rax, end; jb` back to the start.
const LOOP_LEN: usize = 12;
/// The most one fault clears; the loop faults again for the rest.
const MOST_LINES: u64 = (2 << 30) / LINE as u64;

static EMULATED: AtomicU64 = AtomicU64::new(0);
static ASKED: AtomicU64 = AtomicU64::new(0);
static ZEROED: AtomicU64 = AtomicU64::new(0);

/// Does the instruction at `ctx.Rip` if it is one of the console's: -1 to go on with `ctx`,
/// 0 (and `ctx` unchanged) if it is not ours or cannot be done.
///
/// # Safety
/// `ctx` is the context of an illegal-instruction exception of this thread; the memory its
/// registers name is written as the instruction would.
pub(crate) unsafe fn emulate(ctx: &mut CONTEXT) -> i32 {
    let at = ctx.Rip as usize;
    let Some(readable) = readable(at) else { return NOT_OURS };
    let mut bytes = [0u8; 16];
    let code = &mut bytes[..readable];
    unsafe { read_code(at, code) };
    let code = &*code;
    let Some((what, len)) = decode::decode(code).filter(|d| d.0 != ConsoleOnly::Ud2) else {
        // Nothing we write is one of these instructions: only here can another thread have
        // replaced the old bytes this one faulted on, and only here is the lock needed to know.
        let Some(resume) = rewrites().late(at, code) else { return NOT_OURS };
        ctx.Rip = resume as u64;
        return CONTINUE;
    };
    note_first(what, at);
    faults::count(at, variant(what));

    let old = &code[..len];
    match what {
        ConsoleOnly::Ud2 => return NOT_OURS,
        ConsoleOnly::Clwb => replace(at, what, old, &[0x90; 16][..len]),
        ConsoleOnly::Monitorx | ConsoleOnly::Mwaitx => {
            std::hint::spin_loop();
            if len == 3 {
                let new = if what == ConsoleOnly::Monitorx { [0x0f, 0x1f, 0x00] } else { [0xf3, 0x90, 0x90] };
                replace(at, what, old, &new);
            }
        }
        ConsoleOnly::Clzero => {
            // The opcode is the last three bytes; an address-size prefix leaves only EAX.
            let narrow = old[..len - 3].contains(&0x67);
            let address = if narrow { ctx.Rax & 0xffff_ffff } else { ctx.Rax };
            if !unsafe { zero_line(address as usize & !(LINE - 1)) } {
                return NOT_OURS;
            }
        }
        ConsoleOnly::ClzeroLoop { end_reg } => {
            if let Ok(whole) = <&[u8; LOOP_LEN]>::try_from(old)
                && loop_fits(at, whole)
                && rewrites().replace_loop(at, whole)
            {
                faults::replaced(variant(what));
            }
            match unsafe { clear_loop(ctx, end_reg) } {
                None => return NOT_OURS,
                Some(false) => return CONTINUE,
                Some(true) => {}
            }
        }
        ConsoleOnly::Rdpru => {
            let mut ticks = 0i64;
            if ctx.Rcx as u32 <= 1 {
                unsafe { QueryPerformanceCounter(&mut ticks) };
            }
            ctx.Rax = ticks as u64 & 0xffff_ffff;
            ctx.Rdx = ticks as u64 >> 32;
        }
        ConsoleOnly::Rdpid(reg) => *gpr(ctx, reg) = u64::from(unsafe { GetCurrentProcessorNumber() }),
        ConsoleOnly::Extrq { dst, src, len, idx } => {
            let xmm = unsafe { &mut ctx.Anonymous.FltSave.XmmRegisters };
            let (len, idx) = src.map_or((len, idx), |s| field(xmm[usize::from(s)].Low));
            let dst = &mut xmm[usize::from(dst)];
            *dst = M128A { Low: decode::extrq(dst.Low, len, idx), High: 0 };
        }
        ConsoleOnly::Insertq { dst, src, reg, len, idx } => {
            let place = insertq::Insertq { dst, src, len, idx };
            if !reg && place.replaceable(at, old.len()) && rewrites().replace_insertq(at, old, place) {
                faults::replaced(variant(what));
            }
            let xmm = unsafe { &mut ctx.Anonymous.FltSave.XmmRegisters };
            let src = xmm[usize::from(src)];
            let (len, idx) = if reg { field(src.High as u64) } else { (len, idx) };
            let dst = &mut xmm[usize::from(dst)];
            *dst = M128A { Low: decode::insertq(dst.Low, src.Low, len, idx), High: 0 };
        }
    }
    ctx.Rip += len as u64;
    let emulated = EMULATED.fetch_add(1, Relaxed) + 1;
    if emulated >= 65536 && emulated.is_power_of_two() {
        tracing::info!(
            emulated,
            asked = ASKED.load(Relaxed),
            zeroed_mb = ZEROED.load(Relaxed) >> 20,
            "console CPU instructions emulated so far, the times Windows was asked about memory for them, and what clzero loops zeroed"
        );
    }
    CONTINUE
}

/// Reads `code` at `at` as it was at one moment, without the lock. A place changes once and in one
/// exchange, so bytes read across the change differ from the ones read after it.
unsafe fn read_code(at: usize, code: &mut [u8]) {
    let read = |into: &mut [u8]| {
        for (k, byte) in into.iter_mut().enumerate() {
            *byte = unsafe { std::ptr::read_volatile((at + k) as *const u8) };
        }
    };
    read(code);
    let mut again = [0; 16];
    let again = &mut again[..code.len()];
    loop {
        read(again);
        if again == code {
            return;
        }
        code.copy_from_slice(again);
    }
}

/// Length and index of an SSE4A bit field, as a register holds them.
fn field(v: u64) -> (u8, u8) {
    (v as u8, (v >> 8) as u8)
}

/// A small number for each kind of instruction.
fn variant(what: ConsoleOnly) -> usize {
    match what {
        ConsoleOnly::Clwb => 0,
        ConsoleOnly::Monitorx => 1,
        ConsoleOnly::Mwaitx => 2,
        ConsoleOnly::Clzero => 3,
        ConsoleOnly::ClzeroLoop { .. } => 4,
        ConsoleOnly::Rdpru => 5,
        ConsoleOnly::Extrq { .. } => 6,
        ConsoleOnly::Insertq { .. } => 7,
        ConsoleOnly::Rdpid(_) => 8,
        ConsoleOnly::Ud2 => 9,
    }
}

/// One line in the log per kind. The list is a bit mask, so the handler never waits for it.
fn note_first(what: ConsoleOnly, at: usize) {
    static SEEN: AtomicU32 = AtomicU32::new(0);
    let bit = 1 << variant(what);
    if SEEN.load(Relaxed) & bit == 0 && SEEN.fetch_or(bit, Relaxed) & bit == 0 {
        tracing::warn!(
            instruction = ?what,
            at = format_args!("{at:#x}"),
            "a console CPU instruction this CPU lacks: emulated (logged once)"
        );
    }
}

/// A general register by its hardware number.
fn gpr(ctx: &mut CONTEXT, number: u8) -> &mut u64 {
    let CONTEXT { Rax, Rcx, Rdx, Rbx, Rsp, Rbp, Rsi, Rdi, R8, R9, R10, R11, R12, R13, R14, R15, .. } = ctx;
    let all = [Rax, Rcx, Rdx, Rbx, Rsp, Rbp, Rsi, Rdi, R8, R9, R10, R11, R12, R13, R14, R15];
    all.into_iter().nth(usize::from(number & 15)).expect("sixteen registers")
}

// Memory: what can be read and written, and zeroing it.

struct Region {
    start: usize,
    end: usize,
    state: u32,
    protect: u32,
}

fn query(at: usize) -> Option<Region> {
    ASKED.fetch_add(1, Relaxed);
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let got = unsafe { VirtualQuery(at as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    let start = info.BaseAddress as usize;
    (got != 0).then(|| Region { start, end: start.saturating_add(info.RegionSize), state: info.State, protect: info.Protect })
}

const PLACES_KEPT: usize = 8;
const REGIONS_KEPT: usize = 4;
/// Answers from memory before the regions are asked for again.
const ANSWERS_KEPT: u32 = 4096;

/// The last `N` pairs kept, the oldest going first. Cells, not a RefCell: a store made for a
/// `clzero` can fault and run the handlers again on this thread.
struct Recent<const N: usize> {
    pairs: [Cell<(usize, usize)>; N],
    next: Cell<usize>,
}

impl<const N: usize> Recent<N> {
    const fn new() -> Self {
        Self { pairs: [const { Cell::new((0, 0)) }; N], next: Cell::new(0) }
    }

    fn keep(&self, pair: (usize, usize)) {
        self.pairs[self.next.get()].set(pair);
        self.next.set((self.next.get() + 1) % N);
    }

    fn find(&self, wanted: impl Fn((usize, usize)) -> bool) -> Option<usize> {
        self.pairs.iter().map(Cell::get).find(|&p| wanted(p)).map(|p| p.1)
    }
}

/// What a thread remembers of VirtualQuery's answers.
struct Memory {
    /// A place and how many bytes can be read there; address 0 is an empty entry.
    places: Recent<PLACES_KEPT>,
    /// Start and end of writable regions.
    regions: Recent<REGIONS_KEPT>,
    answers: Cell<u32>,
}

thread_local! {
    static MEMORY: Memory = const { Memory::new() };
}

impl Memory {
    const fn new() -> Self {
        Self { places: Recent::new(), regions: Recent::new(), answers: Cell::new(0) }
    }

    fn place(&self, at: usize) -> Option<usize> {
        self.places.find(|p| p.0 == at)
    }

    fn region_end(&self, at: usize) -> Option<usize> {
        let end = self.regions.find(|(start, end)| (start..end).contains(&at))?;
        self.answers.set(self.answers.get() + 1);
        if self.answers.get() >= ANSWERS_KEPT {
            self.answers.set(0);
            self.regions.pairs.iter().for_each(|r| r.set((0, 0)));
        }
        Some(end)
    }
}

/// `ENGINEHOOK_CLZERO_ASK=1`: ask Windows every time, to tell a stale answer from another fault.
fn always_ask() -> bool {
    static ASK: OnceLock<bool> = OnceLock::new();
    *ASK.get_or_init(|| std::env::var_os("ENGINEHOOK_CLZERO_ASK").is_some_and(|v| v == "1"))
}

/// How many bytes of code can be read at `at`, 1 to 16. "None" is not remembered: the place may
/// become readable later.
fn readable(at: usize) -> Option<usize> {
    let remember = !always_ask();
    if at == 0 {
        return None;
    }
    if remember && let Some(len) = MEMORY.with(|m| m.place(at)) {
        return Some(len);
    }
    let region = query(at)?;
    if region.state != MEM_COMMIT || region.protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 {
        return None;
    }
    let len = region.end.saturating_sub(at).min(16);
    if len == 0 {
        return None;
    }
    if remember {
        MEMORY.with(|m| m.places.keep((at, len)));
    }
    Some(len)
}

/// The end of the writable region that holds `at`.
fn writable_end(at: usize) -> Option<usize> {
    let remember = !always_ask();
    if remember && let Some(end) = MEMORY.with(|m| m.region_end(at)) {
        return Some(end);
    }
    let region = query(at)?;
    let writable = region.protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE) != 0;
    if region.state != MEM_COMMIT || !writable {
        return None;
    }
    if remember {
        MEMORY.with(|m| m.regions.keep((region.start, region.end)));
    }
    Some(region.end)
}

/// Zeroes from `start` towards `stop` as far as memory is writable; the bytes done.
unsafe fn zero_writable(start: usize, stop: usize) -> usize {
    let mut at = start;
    while at < stop {
        let Some(end) = writable_end(at) else { break };
        let end = end.min(stop);
        unsafe { std::ptr::write_bytes(at as *mut u8, 0, end - at) };
        at = end;
    }
    at - start
}

/// Zeroes a line of memory that is not writable now. Some pages are protected on purpose so that
/// another handler sees their first write: a plain store lets it. Nobody answers for free memory.
unsafe fn zero_through_fault(line: usize) -> bool {
    if !query(line).is_some_and(|r| r.state == MEM_COMMIT || r.state == MEM_RESERVE) {
        return false;
    }
    for k in 0..LINE / 8 {
        unsafe { std::ptr::write_volatile((line as *mut u64).add(k), 0) };
    }
    true
}

unsafe fn zero_line(line: usize) -> bool {
    let Some(stop) = line.checked_add(LINE) else { return false };
    unsafe { zero_writable(line, stop) == LINE || zero_through_fault(line) }
}

/// Does the clearing loop from the registers in `ctx`: whether it ran to its end, or None (and
/// `ctx` unchanged) if not one line could be zeroed.
unsafe fn clear_loop(ctx: &mut CONTEXT, end_reg: u8) -> Option<bool> {
    let from = ctx.Rax;
    let end = *gpr(ctx, end_reg);
    // The test is at the bottom, so there is always one pass.
    let wanted = if end > from { (end - from).div_ceil(LINE as u64) } else { 1 };
    let first = from as usize & !(LINE - 1);
    let stop = first.checked_add(wanted.min(MOST_LINES) as usize * LINE)?;
    let mut done = unsafe { zero_writable(first, stop) };
    if done == 0 {
        if !unsafe { zero_through_fault(first) } {
            return None;
        }
        done = LINE;
    }
    ZEROED.fetch_add(done as u64, Relaxed);
    ctx.Rax = from + done as u64;
    if ((done / LINE) as u64) < wanted {
        return Some(false);
    }
    // Read again: the end register may be RAX itself.
    let end = *gpr(ctx, end_reg);
    ctx.EFlags = ctx.EFlags & !crate::report::crash::CMP_FLAGS | crate::report::crash::cmp_flags(ctx.Rax, end);
    Some(true)
}

// Rewriting places.

/// The bytes we wrote at a place, and where a thread that faulted on the old ones goes on.
struct Place {
    bytes: [u8; 16],
    len: usize,
    resume: usize,
}

struct Stubs {
    base: usize,
    used: usize,
}

struct Rewrites {
    places: BTreeMap<usize, Place>,
    stubs: Vec<Stubs>,
    /// The regions of `insertq` thunks; `used` counts slots.
    thunks: Vec<Stubs>,
    /// The GiB around which no memory for stubs was found: the search is long, so not repeated.
    no_room: Option<usize>,
}

static REWRITES: Mutex<Rewrites> = Mutex::new(Rewrites::new());

fn rewrites() -> MutexGuard<'static, Rewrites> {
    REWRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Rewrites a place that goes on where it is. Failure is harmless: it faults again.
fn replace(at: usize, what: ConsoleOnly, old: &[u8], new: &[u8]) {
    if can_swap(at, old.len()) && rewrites().rewrite(at, old, new, at) {
        faults::replaced(variant(what));
    }
}

/// Whether `len` bytes at `at` can change in one step for the other cores.
fn can_swap(at: usize, len: usize) -> bool {
    at % 16 + len <= 16 && is_x86_feature_detected!("cmpxchg16b")
}

/// Replaces `old` by `new` at `at` with one exchange of the 16-byte block around it.
///
/// # Safety
/// The block is writable, and `can_swap` said yes.
#[target_feature(enable = "cmpxchg16b")]
unsafe fn swap(at: usize, old: &[u8], new: &[u8]) -> bool {
    let block = (at & !15) as *mut u128;
    let part = at % 16..at % 16 + old.len();
    // Exchanging 0 for 0 reads the block in one piece.
    let mut seen = unsafe { cmpxchg16b(block, 0, 0, SeqCst, SeqCst) };
    loop {
        let mut bytes = seen.to_le_bytes();
        if bytes[part.clone()] != *old {
            return false;
        }
        bytes[part.clone()].copy_from_slice(new);
        let now = unsafe { cmpxchg16b(block, seen, u128::from_le_bytes(bytes), SeqCst, SeqCst) };
        if now == seen {
            return true;
        }
        // Only neighbouring bytes may have changed: look again.
        seen = now;
    }
}

fn flush(at: usize, len: usize) {
    unsafe { FlushInstructionCache(GetCurrentProcess(), at as *const c_void, len) };
}

impl Rewrites {
    const fn new() -> Self {
        Self { places: BTreeMap::new(), stubs: Vec::new(), thunks: Vec::new(), no_room: None }
    }

    /// Where to go on if `code`, read at `at`, is what we wrote there.
    fn late(&self, at: usize, code: &[u8]) -> Option<usize> {
        self.places.get(&at).filter(|p| code.starts_with(&p.bytes[..p.len])).map(|p| p.resume)
    }

    fn rewrite(&mut self, at: usize, old: &[u8], new: &[u8], resume: usize) -> bool {
        let len = new.len();
        if old.len() != len || !can_swap(at, len) {
            return false;
        }
        let mut protect = 0;
        // One block is inside one page, so there is one protection to put back.
        if unsafe { VirtualProtect(at as *const c_void, len, PAGE_EXECUTE_READWRITE, &mut protect) } == 0 {
            return false;
        }
        let done = unsafe { swap(at, old, new) };
        let mut ignored = 0;
        unsafe { VirtualProtect(at as *const c_void, len, protect, &mut ignored) };
        if done {
            flush(at, len);
            let mut bytes = [0; 16];
            bytes[..len].copy_from_slice(new);
            self.places.insert(at, Place { bytes, len, resume });
        }
        done
    }

    /// Fresh memory for stubs around `at`.
    fn room(&mut self, at: usize) -> Option<usize> {
        if self.no_room == Some(at >> 30) {
            return None;
        }
        let base = near(at);
        if base.is_none() {
            self.no_room = Some(at >> 30);
        }
        base
    }

    /// Sends the clearing loop `code` at `at` to a stub that does it with ordinary stores.
    fn replace_loop(&mut self, at: usize, code: &[u8; LOOP_LEN]) -> bool {
        // All that depends on the loop alone comes before any memory is reserved for it.
        let Some(cmp) = loop_cmp(code).filter(|_| loop_fits(at, code)) else { return false };
        let fit = |s: &Stubs| {
            let stub = s.base + s.used;
            (s.used + STUB_STEP <= STUBS_LEN).then_some(())?;
            Some((stub, jump(at, stub)?, stub_code(stub, cmp, at + LOOP_LEN)?))
        };
        let mut found = self.stubs.iter().enumerate().find_map(|(k, s)| Some((k, fit(s)?)));
        if found.is_none() {
            let Some(base) = self.room(at) else { return false };
            // Kept even if the jump is not written in the end: the next loop uses it.
            self.stubs.push(Stubs { base, used: 0 });
            found = self.stubs.last().and_then(fit).map(|f| (self.stubs.len() - 1, f));
        }
        let Some((region, (stub, entry, body))) = found else { return false };
        // Nothing jumps here yet: the room is used up only once the jump is written.
        unsafe { std::ptr::copy_nonoverlapping(body.as_ptr(), stub as *mut u8, body.len()) };
        flush(stub, body.len());
        let done = self.rewrite(at, &code[..5], &entry, stub);
        if done {
            self.stubs[region].used += STUB_STEP;
        }
        done
    }
}

/// The loop's `cmp rax, r64` if the stub can hold it; a `cmp` of RAX with itself is left alone.
fn loop_cmp(code: &[u8; LOOP_LEN]) -> Option<[u8; 3]> {
    let cmp @ [rex, opcode, modrm] = [code[7], code[8], code[9]];
    let rax_with_register = (rex == 0x48 || rex == 0x4c) && opcode == 0x39 && modrm & 0xc7 == 0xc0;
    let itself = rex == 0x48 && modrm == 0xc0;
    (rax_with_register && !itself).then_some(cmp)
}

/// Whether the loop `code` at `at` can be replaced: a no is for good, and needs no lock.
fn loop_fits(at: usize, code: &[u8; LOOP_LEN]) -> bool {
    loop_cmp(code).is_some() && can_swap(at, 5)
}

const STUB_LEN: usize = 87;
const STUB_STEP: usize = STUB_LEN.next_multiple_of(16);

/// The loop with ordinary stores, for address `stub`, that goes on at `back`.
fn stub_code(stub: usize, cmp: [u8; 3], back: usize) -> Option<[u8; STUB_LEN]> {
    let mut code = [0; STUB_LEN];
    let mut len = 0;
    let mut put = |bytes: &[u8]| {
        code[len..len + bytes.len()].copy_from_slice(bytes);
        len += bytes.len();
    };
    // RCX is given back before the `cmp`, which may name it or RSP.
    put(&[0x51]); // push rcx
    put(&[0x48, 0x89, 0xc1]); // mov rcx, rax
    put(&[0x48, 0x83, 0xe1, 0xc0]); // and rcx, -64
    for k in 0..8 {
        put(&[0x48, 0xc7, 0x41, k * 8, 0, 0, 0, 0]); // mov qword [rcx + k * 8], 0
    }
    put(&[0x59]); // pop rcx
    put(&[0x48, 0x83, 0xc0, 0x40]); // add rax, 64
    put(&cmp);
    put(&[0x72, 0xae]); // jb to the first byte, 82 back
    put(&jump(stub + STUB_LEN - 5, back)?);
    Some(code)
}

/// A near `jmp` placed at `at` that lands on `to`, if it reaches.
pub(crate) fn jump(at: usize, to: usize) -> Option<[u8; 5]> {
    let distance = i32::try_from(to as i128 - (at as i128 + 5)).ok()?;
    let [a, b, c, d] = distance.to_le_bytes();
    Some([0xe9, a, b, c, d])
}

pub(crate) const STUBS_LEN: usize = 64 << 10;

/// Fresh executable memory of `STUBS_LEN` bytes that code around `at` can jump to and back from.
pub(crate) fn near(at: usize) -> Option<usize> {
    const STEP: usize = 1 << 20;
    let at = at & !0xffff;
    for distance in (STEP..0x7000_0000).step_by(STEP) {
        // Address 0 would mean "anywhere" to Windows.
        for wanted in [at.checked_sub(distance), at.checked_add(distance)].into_iter().flatten().filter(|&w| w != 0) {
            let got = unsafe { VirtualAlloc(wanted as *const c_void, STUBS_LEN, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) };
            if !got.is_null() {
                return Some(got as usize);
            }
        }
    }
    None
}

#[cfg(not(feature = "diagnostics"))]
mod faults {
    pub fn count(_at: usize, _variant: usize) {}
    pub fn replaced(_variant: usize) {}
}

/// Which places fault, how often, and how many were replaced.
#[cfg(feature = "diagnostics")]
mod faults {
    use std::{
        fmt::Write,
        sync::{
            Mutex, OnceLock,
            atomic::{AtomicU64, Ordering::Relaxed},
        },
        time::Instant,
    };

    const SLOTS: usize = 512;
    const PROBES: usize = 16;
    const EVERY_MS: u64 = 5000;
    const KINDS: [&str; 8] = ["clwb", "monitorx", "mwaitx", "clzero", "clzero loop", "rdpru", "extrq/insertq", "other"];
    /// The kind sits above the 48 address bits, so one exchange claims a slot for both.
    const KIND_SHIFT: u32 = 56;

    static PLACES: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
    static COUNTS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
    static REPLACED: [AtomicU64; KINDS.len()] = [const { AtomicU64::new(0) }; KINDS.len()];
    static NEXT_MS: AtomicU64 = AtomicU64::new(EVERY_MS);
    static LAST: Mutex<Last> = Mutex::new(Last { ms: 0, counts: [0; SLOTS] });

    struct Last {
        ms: u64,
        counts: [u64; SLOTS],
    }

    /// The kind of an instruction by its `variant` number.
    fn kind(variant: usize) -> usize {
        match variant {
            0..=6 => variant,
            7 => 6,
            _ => 7,
        }
    }

    pub fn replaced(variant: usize) {
        REPLACED[kind(variant)].fetch_add(1, Relaxed);
    }

    pub fn count(at: usize, variant: usize) {
        let key = at as u64 & ((1 << KIND_SHIFT) - 1) | (kind(variant) as u64) << KIND_SHIFT;
        if let Some(slot) = slot(&PLACES, key) {
            COUNTS[slot].fetch_add(1, Relaxed);
        }
        report();
    }

    /// The slot of `key`, claimed if it has none; None when all it may use are taken.
    pub(super) fn slot(places: &[AtomicU64; SLOTS], key: u64) -> Option<usize> {
        let start = (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize;
        (0..PROBES).map(|k| (start + k) % SLOTS).find(|&slot| match places[slot].load(Relaxed) {
            0 => places[slot].compare_exchange(0, key, Relaxed, Relaxed).map_or_else(|now| now == key, |_| true),
            there => there == key,
        })
    }

    fn report() {
        static START: OnceLock<Instant> = OnceLock::new();
        let ms = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
        let next = NEXT_MS.load(Relaxed);
        if ms < next || NEXT_MS.compare_exchange(next, ms + EVERY_MS, Relaxed, Relaxed).is_err() {
            return;
        }
        let mut rates = [(0u64, 0usize); SLOTS];
        {
            let Ok(mut last) = LAST.try_lock() else { return };
            let elapsed = (ms - last.ms).max(1);
            last.ms = ms;
            for slot in 0..SLOTS {
                let count = COUNTS[slot].load(Relaxed);
                rates[slot] = ((count - last.counts[slot]) * 1000 / elapsed, slot);
                last.counts[slot] = count;
            }
        }
        let mut kinds = [0u64; KINDS.len()];
        for (rate, slot) in rates {
            kinds[(PLACES[slot].load(Relaxed) >> KIND_SHIFT) as usize] += rate;
        }
        rates.sort_unstable_by(|a, b| b.cmp(a));
        let mut busiest = String::new();
        for (rate, slot) in rates.into_iter().take(8).filter(|r| r.0 > 0) {
            let key = PLACES[slot].load(Relaxed);
            let _ = write!(busiest, "{:#x} {} {rate}/s; ", key & ((1 << KIND_SHIFT) - 1), KINDS[(key >> KIND_SHIFT) as usize]);
        }
        let mut per_second = String::new();
        for (name, rate) in KINDS.iter().zip(kinds) {
            let _ = write!(per_second, "{name} {rate}; ");
        }
        tracing::info!(
            per_second,
            monitorx_replaced = REPLACED[1].load(Relaxed),
            mwaitx_replaced = REPLACED[2].load(Relaxed),
            loops_replaced = REPLACED[4].load(Relaxed),
            insertq_replaced = REPLACED[6].load(Relaxed),
            busiest,
            "console CPU instruction faults"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use windows_sys::Win32::{
        Foundation::EXCEPTION_ACCESS_VIOLATION,
        System::{
            Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS, RemoveVectoredExceptionHandler},
            Memory::{PAGE_EXECUTE_READ, PAGE_READONLY},
        },
    };

    const PAGE: usize = 4096;
    const CLZERO: &[u8] = &[0x0f, 0x01, 0xfc];
    const MONITORX: &[u8] = &[0x0f, 0x01, 0xfa];
    const MWAITX: &[u8] = &[0x0f, 0x01, 0xfb];
    const CLWB: &[u8] = &[0x66, 0x41, 0x0f, 0xae, 0x74, 0x24, 0x40];
    /// Ends at RDX.
    const LOOP: [u8; LOOP_LEN] = [0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x48, 0x39, 0xd0, 0x72, 0xf4];

    /// Fresh memory, never given back: each thread's remembered answers stay true.
    fn alloc(at: usize, len: usize) -> usize {
        unsafe { VirtualAlloc(at as *const c_void, len, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize }
    }

    fn pages(count: usize) -> usize {
        let at = alloc(0, count * PAGE);
        assert_ne!(at, 0);
        at
    }

    fn protect(at: usize, len: usize, to: u32) {
        let mut old = 0;
        assert_ne!(unsafe { VirtualProtect(at as *const c_void, len, to, &mut old) }, 0);
    }

    fn put(at: usize, bytes: &[u8]) {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) };
    }

    fn get(at: usize, len: usize) -> Vec<u8> {
        unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec()
    }

    fn code(bytes: &[u8]) -> usize {
        let at = pages(1);
        put(at, bytes);
        at
    }

    fn at(rip: usize) -> CONTEXT {
        CONTEXT { Rip: rip as u64, EFlags: 0x202, ..Default::default() }
    }

    fn run(ctx: &mut CONTEXT) -> i32 {
        unsafe { emulate(ctx) }
    }

    /// The context of a fault at `rip` with these RAX and RDX.
    fn between(rip: usize, rax: usize, rdx: usize) -> CONTEXT {
        CONTEXT { Rax: rax as u64, Rdx: rdx as u64, ..at(rip) }
    }

    /// Runs `clear` on a page of ones for loops of each shape; it says where RAX ended.
    fn check_loops(mut clear: impl FnMut(usize, usize) -> usize) {
        let memory = pages(1);
        for (from, end, done) in [(0, 640, 640), (0, 200, 256), (8, 200, 192), (8, 256, 256), (128, 128, 64), (128, 0, 64)] {
            put(memory, &[0xff; 1024]);
            assert_eq!(clear(memory + from, memory + end), memory + from + done);
            let first = from & !63;
            assert_eq!(get(memory, first), vec![0xff; first]);
            assert_eq!(get(memory + first, done), vec![0; done]);
            assert_eq!(get(memory + first + done, 64), [0xff; 64]);
        }
    }

    /// Emulates the instruction of `len` bytes at RIP and checks that RIP moved past it.
    fn step(ctx: &mut CONTEXT, len: usize) {
        let next = ctx.Rip + len as u64;
        assert_eq!((run(ctx), ctx.Rip), (-1, next));
    }

    #[test]
    fn what_is_not_ours_changes_nothing() {
        for bytes in [&[0x0f, 0x0b][..], &[0x90, 0x90], &[0xf0, 0x0f, 0x01, 0xfc]] {
            let place = code(bytes);
            let mut ctx = between(place, 5, 0);
            assert_eq!(run(&mut ctx), 0);
            assert_eq!((ctx.Rip, ctx.Rax, ctx.EFlags), (place as u64, 5, 0x202));
        }
        for nowhere in [0, 0x1000, usize::MAX - 3] {
            assert_eq!(run(&mut at(nowhere)), 0);
        }
        let place = code(MONITORX);
        protect(place, PAGE, PAGE_NOACCESS);
        assert_eq!(run(&mut at(place)), 0);
        protect(place, PAGE, PAGE_READWRITE | PAGE_GUARD);
        assert_eq!(run(&mut at(place)), 0);
    }

    #[test]
    fn code_may_end_with_its_region() {
        let base = pages(2);
        protect(base + PAGE, PAGE, PAGE_NOACCESS);
        put(base + PAGE - 3, MWAITX);
        assert_eq!(readable(base + PAGE - 3), Some(3));
        assert_eq!(readable(base), Some(16));
        step(&mut at(base + PAGE - 3), 3);
        put(base + PAGE - 2, &MWAITX[..2]);
        assert_eq!(run(&mut at(base + PAGE - 2)), 0);
    }

    #[test]
    fn hints_become_nops_and_the_protection_comes_back() {
        for (old, new) in [(CLWB, &[0x90; 7][..]), (MONITORX, &[0x0f, 0x1f, 0x00]), (MWAITX, &[0xf3, 0x90, 0x90])] {
            let place = code(&[0xcc; 32]) + 5;
            put(place, old);
            protect(place, PAGE - 5, PAGE_EXECUTE_READ);
            step(&mut at(place), old.len());
            assert_eq!(get(place, old.len()), new);
            assert_eq!(get(place - 5, 5), [0xcc; 5]);
            assert_eq!(get(place + old.len(), 4), [0xcc; 4]);
            assert_eq!(query(place).unwrap().protect, PAGE_EXECUTE_READ);
        }
    }

    #[test]
    fn a_late_fault_goes_on_at_the_resume_address() {
        let place = code(MONITORX);
        assert_eq!(run(&mut at(place)), -1);
        // The thread faulted on the old bytes and finds the new ones.
        let mut late = at(place);
        assert_eq!(run(&mut late), -1);
        assert_eq!(late.Rip as usize, place);

        let (place, memory) = (code(&LOOP), pages(1));
        step(&mut between(place, memory, memory + 64), LOOP_LEN);
        assert_eq!(get(place, 1), [0xe9]);
        let rel = i32::from_le_bytes(get(place + 1, 4).try_into().unwrap());
        let mut late = between(place, 1, 0);
        assert_eq!(run(&mut late), -1);
        assert_eq!(late.Rip as i64, place as i64 + 5 + i64::from(rel));
        assert_eq!((late.Rax, late.EFlags), (1, 0x202));
    }

    #[test]
    fn bytes_changed_by_others_are_an_ordinary_place() {
        let place = code(MONITORX);
        assert_eq!(run(&mut at(place)), -1);
        put(place, &[0x0f, 0x0b, 0x90]);
        assert_eq!(run(&mut at(place)), 0);
        put(place, MWAITX);
        step(&mut at(place), 3);
        assert_eq!(get(place, 3), [0xf3, 0x90, 0x90]);
    }

    #[test]
    fn a_rewrite_needs_the_old_bytes_in_one_block() {
        let mut rewrites = Rewrites::new();
        let base = code(&[1; 32]);
        assert!(!rewrites.rewrite(base, &[1, 2], &[7, 7], base));
        assert!(!rewrites.rewrite(base + 14, &[1; 3], &[7; 3], base));
        assert_eq!(get(base, 32), [1; 32]);
        assert!(rewrites.places.is_empty());
        assert!(rewrites.rewrite(base + 13, &[1; 3], &[7; 3], 99));
        assert_eq!(get(base + 12, 5), [1, 7, 7, 7, 1]);
        assert_eq!(rewrites.late(base + 13, &[7, 7, 7, 1]), Some(99));
        assert_eq!(rewrites.late(base + 13, &[7, 7]), None);
        assert_eq!(rewrites.late(base + 13, &[7, 7, 1]), None);

        // Across two blocks, or longer than its NOP: emulated all the same, each time.
        for (place, bytes) in [(base + 14, MONITORX), (base + 14, MONITORX), (base, &[0x67, 0x0f, 0x01, 0xfa])] {
            put(place, bytes);
            step(&mut at(place), bytes.len());
            assert_eq!(get(place, bytes.len()), bytes);
        }
    }

    #[test]
    fn a_rewrite_survives_neighbours_that_change() {
        let base = code(&[0; 16]);
        let neighbour = unsafe { std::sync::atomic::AtomicU8::from_ptr(base as *mut u8) };
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Relaxed) {
                    neighbour.fetch_add(1, Relaxed);
                }
            });
            let mut rewrites = Rewrites::new();
            let done = (0..1000u32).all(|k| rewrites.rewrite(base + 8, &k.to_le_bytes(), &(k + 1).to_le_bytes(), base));
            stop.store(true, Relaxed);
            assert!(done);
        });
        assert_eq!(get(base + 8, 4), 1000u32.to_le_bytes());
    }

    #[test]
    fn clzero_zeroes_its_line_only() {
        let memory = pages(1);
        put(memory, &[0xff; 256]);
        let place = code(CLZERO);
        let mut ctx = between(place, memory + 64 + 17, 0);
        step(&mut ctx, 3);
        assert_eq!(get(memory, 64), [0xff; 64]);
        assert_eq!(get(memory + 64, 64), [0; 64]);
        assert_eq!(get(memory + 128, 128), [0xff; 128]);
        assert_eq!(get(place, 3), CLZERO);

        ctx = between(place, 0x1000, 0);
        assert_eq!(run(&mut ctx), 0);
        assert_eq!((ctx.Rip as usize, ctx.Rax), (place, 0x1000));

        // With an address-size prefix the address is EAX.
        let low = (0x1000_0000usize..0x7000_0000).step_by(0x10_0000).map(|a| alloc(a, PAGE)).find(|&a| a != 0).unwrap();
        put(low, &[0xff; 128]);
        step(&mut between(code(&[0x67, 0x0f, 0x01, 0xfc]), low | 0xdead_0000_0000_0000, 0), 4);
        assert_eq!((get(low, 64), get(low + 64, 64)), (vec![0; 64], vec![0xff; 64]));
    }

    static GUARDED: AtomicUsize = AtomicUsize::new(0);
    static OPENED: AtomicUsize = AtomicUsize::new(0);

    /// Opens the two guarded pages, one at each first write.
    unsafe extern "system" fn open(info: *mut EXCEPTION_POINTERS) -> i32 {
        let record = unsafe { &*(*info).ExceptionRecord };
        let guarded = GUARDED.load(SeqCst);
        let address = record.ExceptionInformation[1];
        if record.ExceptionCode != EXCEPTION_ACCESS_VIOLATION || !(guarded..guarded + 2 * PAGE).contains(&address) {
            return 0;
        }
        OPENED.fetch_add(1, SeqCst);
        let mut old = 0;
        unsafe { VirtualProtect((address & !(PAGE - 1)) as *const c_void, PAGE, PAGE_READWRITE, &mut old) };
        -1
    }

    #[test]
    fn protected_memory_is_zeroed_through_its_handler() {
        let memory = pages(3);
        put(memory, &[0xff; 3 * PAGE]);
        protect(memory + PAGE, 2 * PAGE, PAGE_READONLY);
        GUARDED.store(memory + PAGE, SeqCst);
        let handler = unsafe { AddVectoredExceptionHandler(1, Some(open)) };

        // One line in the last page.
        step(&mut between(code(CLZERO), memory + 2 * PAGE + 64, 0), 3);
        assert_eq!(OPENED.load(SeqCst), 1);
        assert_eq!(get(memory + 2 * PAGE + 64, 64), [0; 64]);
        assert_eq!(get(memory + 2 * PAGE + 128, 64), [0xff; 64]);

        // A loop from writable memory into the protected page: up to it, then through its fault.
        // Its first five bytes cross a 16-byte block, so it is not replaced and faults each time.
        let place = code(&[0x90; 32]) + 12;
        put(place, &LOOP);
        let mut ctx = between(place, memory, memory + PAGE + 192);
        assert_eq!(run(&mut ctx), -1);
        assert_eq!((ctx.Rip as usize, ctx.Rax as usize), (place, memory + PAGE));
        assert_eq!(OPENED.load(SeqCst), 1);
        assert_eq!(run(&mut ctx), -1);
        assert_eq!((ctx.Rip as usize, ctx.Rax as usize), (place, memory + PAGE + 64));
        assert_eq!(OPENED.load(SeqCst), 2);
        assert_eq!(run(&mut ctx), -1);
        assert_eq!((ctx.Rip as usize, ctx.Rax as usize), (place + 12, memory + PAGE + 192));
        assert_eq!(get(memory, PAGE + 192), vec![0; PAGE + 192]);
        assert_eq!(get(memory + PAGE + 192, 64), [0xff; 64]);
        assert_eq!(get(place, 12), LOOP);
        unsafe { RemoveVectoredExceptionHandler(handler) };
    }

    #[test]
    fn an_emulated_loop_ends_like_the_real_one() {
        check_loops(|from, end| {
            let place = code(&LOOP);
            let mut ctx = between(place, from, end);
            ctx.EFlags |= 0x400;
            step(&mut ctx, LOOP_LEN);
            let flags = crate::report::crash::cmp_flags(ctx.Rax, ctx.Rdx);
            assert_eq!(ctx.EFlags, 0x602 & !crate::report::crash::CMP_FLAGS | flags);
            assert_eq!(flags & 1, 0, "the jump back is not taken");
            ctx.Rax as usize
        });
    }

    #[test]
    fn a_loop_that_cannot_start_is_refused() {
        for (from, end) in [(0x1000, 0x2000), (usize::MAX - 100, usize::MAX), (usize::MAX - 5, 0)] {
            let place = code(&LOOP);
            let mut ctx = between(place, from, end);
            assert_eq!(run(&mut ctx), 0);
            assert_eq!((ctx.Rip as usize, ctx.Rax as usize, ctx.EFlags), (place, from, 0x202));
        }
    }

    /// `f(start, end, out)`: the loop between code that hands back RAX, the flags and RCX.
    fn callable(at: usize) -> usize {
        let start = at + 3;
        put(at, &[0x48, 0x89, 0xc8]); // mov rax, rcx
        put(start, &LOOP);
        put(start + LOOP_LEN, &[0x9c, 0x5a, 0x49, 0x89, 0x10]); // pushfq; pop rdx; mov [r8], rdx
        put(start + LOOP_LEN + 5, &[0x49, 0x89, 0x48, 0x08, 0xc3]); // mov [r8 + 8], rcx; ret
        start
    }

    fn check_stub(function: usize) {
        let function: extern "win64" fn(usize, usize, *mut [u64; 2]) -> usize = unsafe { std::mem::transmute(function) };
        check_loops(|from, end| {
            let mut out = [0; 2];
            let rax = function(from, end, &mut out);
            assert_eq!(out[1] as usize, from);
            assert_eq!(out[0] as u32 & crate::report::crash::CMP_FLAGS, crate::report::crash::cmp_flags(rax as u64, end as u64));
            rax
        });
    }

    #[test]
    fn a_replaced_loop_runs_for_real() {
        let function = pages(1);
        let place = callable(function);
        protect(function, PAGE, PAGE_EXECUTE_READ);
        let memory = pages(1);
        step(&mut between(place, memory, memory + 128), LOOP_LEN);
        assert_eq!(get(place, 1), [0xe9]);
        assert_eq!(get(place + 5, 7), LOOP[5..]);
        assert_eq!(query(place).unwrap().protect, PAGE_EXECUTE_READ);
        check_stub(function);
    }

    #[test]
    fn stubs_are_shared_when_in_reach() {
        let far = |from: usize| (from..from + (64 << 30)).step_by(1 << 30).map(|a| alloc(a, PAGE)).find(|&a| a != 0).unwrap();
        let (one, other) = (far(0x100_0000_0000), far(0x200_0000_0000));
        let mut rewrites = Rewrites::new();
        for (function, regions) in [(one, 1), (one + 64, 1), (other, 2), (other + 64, 2), (one + 128, 2)] {
            let place = callable(function);
            assert!(rewrites.replace_loop(place, &LOOP));
            assert_eq!(rewrites.stubs.len(), regions);
            check_stub(function);
        }
        assert_eq!(rewrites.stubs.iter().map(|s| s.used).collect::<Vec<_>>(), [3 * STUB_STEP, 2 * STUB_STEP]);
        rewrites.stubs[0].used = STUBS_LEN - STUB_STEP + 16;
        assert!(rewrites.replace_loop(callable(one + 192), &LOOP));
        assert_eq!(rewrites.stubs.len(), 3);
    }

    #[test]
    fn a_refused_loop_reserves_nothing() {
        let with_cmp = |cmp: [u8; 3]| {
            let mut code = LOOP;
            code[7..10].copy_from_slice(&cmp);
            code
        };
        let mut rewrites = Rewrites::new();
        let base = pages(1);
        for _ in 0..3 {
            // RAX itself, RCX, R8, 32 bits, the other direction.
            for (rex, op, modrm) in [(0x48, 0x39, 0xc0), (0x48, 0x39, 0xd1), (0x49, 0x39, 0xd0), (0x40, 0x39, 0xd0), (0x48, 0x3b, 0xd0)] {
                let cmp = [rex, op, modrm];
                put(base, &with_cmp(cmp));
                assert!(!rewrites.replace_loop(base, &with_cmp(cmp)), "{cmp:02x?}");
                assert_eq!(get(base, 12), with_cmp(cmp));
            }
            put(base + 12, &LOOP);
            assert!(!rewrites.replace_loop(base + 12, &LOOP));
            assert_eq!(get(base + 12, 12), LOOP);
        }
        assert!(rewrites.stubs.is_empty() && rewrites.places.is_empty());

        // Bytes changed meanwhile: the region stays for the next loop, its room unused.
        put(base, &[0x90; 12]);
        for _ in 0..3 {
            assert!(!rewrites.replace_loop(base, &LOOP));
        }
        assert_eq!(rewrites.stubs.iter().map(|s| s.used).collect::<Vec<_>>(), [0]);
        assert_eq!(loop_cmp(&with_cmp([0x4c, 0x39, 0xc0])), Some([0x4c, 0x39, 0xc0]));
    }

    #[test]
    fn a_loop_of_rax_with_itself_is_one_pass() {
        let memory = pages(1);
        put(memory, &[0xff; 128]);
        let mut bytes = LOOP;
        bytes[9] = 0xc0;
        let place = code(&bytes);
        let mut ctx = between(place, memory, 0);
        assert_eq!(run(&mut ctx), -1);
        assert_eq!((ctx.Rip as usize, ctx.Rax as usize), (place + 12, memory + 64));
        assert_eq!(ctx.EFlags & crate::report::crash::CMP_FLAGS, crate::report::crash::cmp_flags(1, 1));
        assert_eq!(get(place, 12), bytes);
        assert_eq!(get(memory + 64, 64), [0xff; 64]);
    }

    #[test]
    fn jumps_reach_two_gib() {
        assert_eq!(jump(0x1000, 0x1005), Some([0xe9, 0, 0, 0, 0]));
        assert_eq!(jump(0x1000, 0x1000), Some([0xe9, 0xfb, 0xff, 0xff, 0xff]));
        let at = 1usize << 40;
        assert_eq!(jump(at, at + 5 + 0x7fff_ffff), Some([0xe9, 0xff, 0xff, 0xff, 0x7f]));
        assert_eq!(jump(at, at + 5 + 0x8000_0000), None);
        assert_eq!(jump(at, at + 5 - 0x8000_0000), Some([0xe9, 0, 0, 0, 0x80]));
        assert_eq!(jump(at, at + 4 - 0x8000_0000), None);
        assert_eq!(jump(0, usize::MAX), None);
        assert_eq!(jump(usize::MAX, 0), None);
    }

    #[test]
    fn near_memory_is_in_reach_and_usable() {
        let place = pages(1);
        let got = near(place + 123).unwrap();
        assert_eq!(got % STUBS_LEN, 0);
        assert!((1 << 20..0x7000_0000).contains(&got.abs_diff(place & !0xffff)));
        let region = query(got).unwrap();
        assert_eq!((region.state, region.protect), (MEM_COMMIT, PAGE_EXECUTE_READWRITE));
        assert!(region.end >= got + STUBS_LEN);
        // The ends of the address space: no overflow, and never "anywhere".
        assert_eq!(near(usize::MAX), None);
        assert!(near(0x10_0000).is_none_or(|low| low < 0x7010_0000));
    }

    #[test]
    fn rdpru_reads_the_counter() {
        let place = code(&[0x0f, 0x01, 0xfd]);
        for (rcx, valid) in [(0u64, true), (1, true), (0xffff_ffff_0000_0001, true), (2, false)] {
            let (mut before, mut after) = (0, 0);
            let mut ctx = at(place);
            (ctx.Rax, ctx.Rdx, ctx.Rcx) = (u64::MAX, u64::MAX, rcx);
            unsafe { QueryPerformanceCounter(&mut before) };
            step(&mut ctx, 3);
            unsafe { QueryPerformanceCounter(&mut after) };
            assert!(ctx.Rax <= 0xffff_ffff && ctx.Rdx <= 0xffff_ffff);
            let ticks = (ctx.Rdx << 32 | ctx.Rax) as i64;
            assert!(if valid { (before..=after).contains(&ticks) } else { ticks == 0 });
        }
    }

    #[test]
    fn rdpid_writes_the_whole_register() {
        let place = code(&[0xf3, 0x41, 0x0f, 0xc7, 0xf9]);
        let mut ctx = at(place);
        ctx.R9 = u64::MAX;
        step(&mut ctx, 5);
        assert!(ctx.R9 < 4096);
        for number in 0..16 {
            *gpr(&mut ctx, number) = 100 + u64::from(number);
        }
        assert_eq!((ctx.Rax, ctx.Rcx, ctx.Rdx, ctx.Rbx), (100, 101, 102, 103));
        assert_eq!((ctx.Rsp, ctx.Rbp, ctx.Rsi, ctx.Rdi), (104, 105, 106, 107));
        assert_eq!((ctx.R8, ctx.R12, ctx.R15), (108, 112, 115));
    }

    #[test]
    fn sse4a_moves_bit_fields() {
        let value = 0x0123_4567_89ab_cdef;
        let run = |bytes: &[u8], dst: usize, src: (usize, u64, u64)| {
            let mut ctx = at(code(bytes));
            let xmm = unsafe { &mut ctx.Anonymous.FltSave.XmmRegisters };
            (xmm[dst].Low, xmm[dst].High) = (value, -1);
            if src.0 != dst {
                (xmm[src.0].Low, xmm[src.0].High) = (src.1, src.2 as i64);
            }
            step(&mut ctx, bytes.len());
            let xmm = unsafe { &ctx.Anonymous.FltSave.XmmRegisters };
            assert_eq!(xmm[dst].High, 0);
            xmm[dst].Low
        };
        // Length 12, index 8: as immediates, then in a register.
        assert_eq!(run(&[0x66, 0x41, 0x0f, 0x78, 0xc3, 12, 8], 11, (0, 0, 0)), 0xbcd);
        assert_eq!(run(&[0x66, 0x44, 0x0f, 0x79, 0xca], 9, (2, 0x080c, u64::MAX)), 0xbcd);
        assert_eq!(run(&[0xf2, 0x0f, 0x78, 0xca, 12, 8], 1, (2, 0xf777, 0)), 0x0123_4567_89a7_77ef);
        assert_eq!(run(&[0xf2, 0x45, 0x0f, 0x79, 0xca], 9, (10, 0xf777, 0x080c)), 0x0123_4567_89a7_77ef);
        // Source and destination the same: byte 0 is 0xef (47 bits), byte 1 is 0xcd (from bit 13).
        assert_eq!(run(&[0x66, 0x0f, 0x79, 0xc0], 0, (0, 0, 0)), value >> 13 & ((1 << 47) - 1));
    }

    #[test]
    fn a_thread_remembers_a_few_answers_for_a_while() {
        let memory = Memory::new();
        (1..=9).for_each(|k| memory.places.keep((k, 16)));
        assert_eq!((memory.place(1), memory.place(2), memory.place(9)), (None, Some(16), Some(16)));
        (1..=5).for_each(|k| memory.regions.keep((k * 100, k * 100 + 50)));
        assert_eq!((memory.region_end(120), memory.region_end(250)), (None, None));
        for _ in 0..ANSWERS_KEPT {
            assert_eq!(memory.region_end(549), Some(550));
        }
        assert_eq!((memory.region_end(549), memory.region_end(320)), (None, None));
    }

    #[cfg(feature = "diagnostics")]
    #[test]
    fn the_fault_table_is_bounded() {
        let places = [const { AtomicU64::new(0) }; 512];
        let slot = faults::slot(&places, 77).unwrap();
        assert_eq!(faults::slot(&places, 77), Some(slot));
        let found = (1..5000).filter(|&k| faults::slot(&places, k).is_some()).count();
        assert_eq!(found, places.iter().filter(|p| p.load(Relaxed) != 0).count());
        assert!(found <= 512);
        assert_eq!(faults::slot(&places, 77), Some(slot));
    }
}
