//! The node arena's blocks: the title's configured count for the boot line, and
//! in the measuring build how many blocks are in use.
//!
//! A block is out from the moment a command list takes it (token -2) until the
//! GPU passed the submission that used it (the title's own token check). With
//! none back the title waits, so the peak against the count is what a flavour
//! with fewer blocks is judged by.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::plan::Arena;

/// Bytes of a block's record and the offset of its fence token.
const RECORD_BYTES: usize = 88;
const TOKEN: usize = 0x18;
/// A block no list took yet, and one a list holds.
const NEVER: u64 = u64::MAX;
const HELD: u64 = u64::MAX - 1;

/// Addresses in the loaded image, and the count its readers were given (0:
/// the title's own).
static COUNT: AtomicUsize = AtomicUsize::new(0);
static RECORDS: AtomicUsize = AtomicUsize::new(0);
static TOKEN_CHECK: AtomicUsize = AtomicUsize::new(0);
static GIVEN: AtomicU32 = AtomicU32::new(0);
static PEAK: AtomicU32 = AtomicU32::new(0);

pub(super) fn set_facts(image_base: usize, arena: &Arena) {
    GIVEN.store(arena.blocks.unwrap_or(0), Ordering::Release);
    for (to, rva) in [(&COUNT, arena.count), (&RECORDS, arena.records), (&TOKEN_CHECK, arena.token)] {
        to.store(image_base + rva, Ordering::Release);
    }
}

/// The count in the title's configuration, whatever its readers are given; 0
/// before the rows are installed.
pub fn configured() -> u32 {
    match COUNT.load(Ordering::Acquire) {
        0 => 0,
        // SAFETY: the title's `.data` count (verified row), read only.
        at => unsafe { (at as *const u32).read_volatile() },
    }
}

/// The count the title's readers get.
pub fn count() -> u32 {
    match GIVEN.load(Ordering::Acquire) {
        0 => configured(),
        given => given,
    }
}

/// Measuring build: the blocks held by a list and those the GPU still reads,
/// now; `None` before the title made its arena.
pub fn sample() -> Option<[u32; 2]> {
    let (records, check) = (RECORDS.load(Ordering::Acquire), TOKEN_CHECK.load(Ordering::Acquire));
    if records == 0 {
        return None;
    }
    // SAFETY: the title's `.data` pointer to its block records (verified row).
    let records = unsafe { (records as *const usize).read_volatile() };
    if records == 0 {
        return None;
    }
    // SAFETY: the title's token check (verified call row): one argument, the
    // token; it reads the queue's completed value and may be called from any
    // thread, as the title's own threads do.
    let done: extern "system" fn(u64) -> u8 = unsafe { std::mem::transmute(check) };
    let mut out = [0u32; 2];
    for index in 0..count() as usize {
        // SAFETY: one record per block, allocated for the process; the title
        // writes the token while we read it (a sample).
        match unsafe { ((records + index * RECORD_BYTES + TOKEN) as *const u64).read_volatile() } {
            NEVER => {}
            HELD => out[0] += 1,
            token => out[1] += u32::from(done(token) == 0),
        }
    }
    PEAK.fetch_max(out[0] + out[1], Ordering::Relaxed);
    Some(out)
}

/// The measuring build's line of a sample.
pub fn line() -> Option<String> {
    let [held, on_gpu] = sample()?;
    Some(render(count(), [held, on_gpu, PEAK.load(Ordering::Relaxed)]))
}

pub(super) fn render(blocks: u32, [held, on_gpu, peak]: [u32; 3]) -> String {
    let share = f64::from(peak) * 100.0 / f64::from(blocks.max(1));
    format!("node-arena blocks={blocks} recording={held} on-gpu={on_gpu} peak={peak}({share:.1}%)")
}
