//! The walk's helper: a thread of ours that looks at blocks of a walk
//! while the walk's thread commits them in order
//! (`enginehook-rt-gather`, `handover`). Parked between walks; woken at
//! a walk's begin; inside a walk only between the board's open and its
//! close. A helper never asks the title what answers by the thread's
//! kind: the strands' fade is worked out for the walk thread's kind,
//! which comes with the job; what is left makes the record's look void,
//! and the walk's thread makes it again at the record's turn. Nothing of
//! a helper's own thread storage is written.
//!
//! It runs at the ordinary priority, below every thread of the title's
//! frame: where no processor is free it does not run, and the walk is the
//! walk alone. Only while the walk's thread sleeps for it at the walk's
//! end does it stand above them, for a few records.

use std::cell::UnsafeCell;
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::Duration;

use enginehook_contract::refusal::{hex, stop_with, Refusal, Value};
use enginehook_rt_gather::handover::{Board, From};
use enginehook_rt_gather::head::Head;
use enginehook_rt_gather::mem::Process;
use enginehook_rt_gather::title::Elsewhere;
use enginehook_rt_gather::walk::{look_block_while, Looks};
use enginehook_rt_gather::world::World;
use windows_sys::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL};

use super::{Asked, Places, BLOCK, SEAM};

/// The helpers. One: measured in one flight with two and three beside it,
/// the second took 2 % more off the walk.
pub(super) const HELPERS: usize = 1;
/// The fewest processors of the frame with which a walk takes the helper.
/// Reasoned, not measured: some sixteen threads of the title's frame want
/// one.
pub(super) const PROCESSORS: usize = 12;
/// Walks that can have the helper at the same time: the title walks its
/// scenes on more than one thread.
const DESKS: usize = 2;
/// The blocks a board holds: scenes of up to this many blocks of
/// records take the helper.
const ROOM: usize = 256;

/// The helper's thread could not be made; it has ended (it never does by
/// itself); it is still inside a walk's look long after the walk's
/// thread closed the board, so the walk cannot be given back to the
/// title as over.
const START: Refusal = Refusal::new("rt-gather-helper-start");
const DIED: Refusal = Refusal::new("rt-gather-helper-died");
const NEVER_LEFT: Refusal = Refusal::new("rt-gather-helper-never-left");
/// The walk's thread has no storage of the title: its kind is not known.
const NO_KIND: Refusal = Refusal::new("rt-gather-thread-kind");
/// How long the close waits for a helper inside before it stops by
/// name: a block's look is some tens of microseconds.
const PATIENCE: Duration = Duration::from_secs(2);

/// What a walk gets of the helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Help {
    Nothing,
    /// As `Whole`, and the walk does not ask for the composites' lines
    /// ahead of their turns (the measuring build's turns).
    #[cfg(feature = "telemetry")]
    Unasked,
    /// The looks and what the commit wants of a look made on another
    /// processor (`Looks::afar`).
    Whole,
}

/// Whether the walks take the helper on this processor, set by `install`.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// The helper's priority outside a [`lift`].
static REST: AtomicI32 = AtomicI32::new(THREAD_PRIORITY_NORMAL);
/// The trial of [`level`].
#[cfg(feature = "telemetry")]
pub(super) static LEVEL: AtomicBool = AtomicBool::new(false);

pub(super) fn take(taken: bool) {
    TAKEN.store(taken, Ordering::Relaxed);
}

pub(super) fn taken() -> Help {
    if TAKEN.load(Ordering::Relaxed) { Help::Whole } else { Help::Nothing }
}

/// What a helper needs of the walk it is inside.
#[derive(Clone, Copy)]
struct Job {
    scene: u64,
    world: World,
    head: Head,
    /// The walk's end: no record from here on is read.
    end: u32,
    /// The walk thread's MXCSR.
    mxcsr: u32,
    /// The walk thread's kind in the title's storage.
    kind: u32,
}

/// One walk's board, held by one walk at a time.
struct Desk {
    held: AtomicBool,
    board: Board<Looks>,
    job: UnsafeCell<Option<Job>>,
}

// SAFETY: the job is written by the walk that holds the desk, while its
// board is closed and no helper is inside; helpers read it only inside.
unsafe impl Sync for Desk {}

static DESK: OnceLock<[Desk; DESKS]> = OnceLock::new();
static CREW: OnceLock<Vec<JoinHandle<()>>> = OnceLock::new();

fn mxcsr() -> u32 {
    let mut value = 0u32;
    // SAFETY: stores the register in the local.
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut value, options(nostack, preserves_flags)) };
    value
}

fn set_mxcsr(value: u32) {
    // SAFETY: loads the register from the local; the value was read
    // from the same register on the walk's thread.
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const value, options(nostack, preserves_flags, readonly)) };
}

fn desks() -> &'static [Desk; DESKS] {
    DESK.get_or_init(|| std::array::from_fn(|_| Desk { held: AtomicBool::new(false), board: Board::new(ROOM, HELPERS, Looks::default), job: UnsafeCell::new(None) }))
}

/// The helpers, made at the first walk that takes one: before it nothing
/// of a scene exists. They live as long as the process.
fn crew(places: &'static Places) -> &'static [JoinHandle<()>] {
    CREW.get_or_init(|| {
        let desks = desks();
        (0..HELPERS)
            .map(|me| match std::thread::Builder::new().name(format!("rt-gather-helper-{me}")).spawn(move || run(me, desks, places)) {
                Ok(made) => made,
                Err(error) => stop_with(SEAM, START, &[("helper", Value::U(me as u64)), ("error", Value::Show(&error))]),
            })
            .collect()
    })
}

/// A helper's life.
fn run(me: usize, desks: &'static [Desk; DESKS], places: &'static Places) -> ! {
    // SAFETY: a helper reads the title's memory only inside a walk,
    // where the walk's thread reads the same.
    let m = unsafe { Process::new() };
    let asked = Asked(places);
    #[cfg(feature = "telemetry")]
    let mut woken = false;
    loop {
        let mut looked = 0;
        for desk in desks {
            if !desk.board.enter(me) {
                continue;
            }
            // SAFETY: inside the walk: the job is the walk's and is not
            // written again until this helper has left.
            if let Some(job) = unsafe { *desk.job.get() } {
                set_mxcsr(job.mxcsr);
                let title = Elsewhere::new(&asked, job.kind);
                #[cfg(feature = "telemetry")]
                let from = std::time::Instant::now();
                looked += desk.board.help(|k, rows, hold| {
                    rows.clear();
                    rows.afar = true;
                    let from = k as u32 * BLOCK;
                    look_block_while(&m, &title, &job.world, &job.head, job.scene, from, job.end.min(from + BLOCK), rows, || hold.on());
                });
                // Once a walk, after the helper's last block.
                #[cfg(feature = "telemetry")]
                super::measure::crew::inside(from.elapsed());
            }
            desk.board.leave(me);
        }
        #[cfg(feature = "telemetry")]
        {
            if woken {
                super::measure::crew::woke(looked != 0);
            }
            woken = looked == 0;
        }
        if looked == 0 {
            std::thread::park();
        }
    }
}

/// Why a walk that was to have the helper runs without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Without {
    NoDeskFree,
    MoreBlocksThanTheBoard,
    OneBlock,
}

/// A walk with the helper, from the board's open to its close.
pub(super) struct Helped {
    places: &'static Places,
    desk: &'static Desk,
    blocks: usize,
    /// Looks the walk's thread made itself, and those of them made
    /// again because a helper held the block too long.
    own: u64,
    dropped: u64,
    /// The blocks the walk's thread looked at, a bit each.
    here: [u64; ROOM / 64],
}

/// Whether a walk of so many blocks has a board and work for a helper.
fn fits(blocks: usize) -> Result<(), Without> {
    match blocks {
        0 | 1 => Err(Without::OneBlock),
        2..=ROOM => Ok(()),
        _ => Err(Without::MoreBlocksThanTheBoard),
    }
}

/// The walk's thread, before its first block: the helper for a walk of
/// `end` records, `None` when it runs without.
pub(super) fn open(places: &'static Places, scene: u64, world: World, head: Head, end: u32, help: Help) -> Option<Helped> {
    if help == Help::Nothing {
        return None;
    }
    let without = |_why: Without| {
        #[cfg(feature = "telemetry")]
        super::measure::crew::without(_why);
        None
    };
    let blocks = end.div_ceil(BLOCK) as usize;
    if let Err(why) = fits(blocks) {
        return without(why);
    }
    let Some(kind) = places.thread_kind() else { stop_with(SEAM, NO_KIND, &[("scene", hex(scene))]) };
    let crew = crew(places);
    if let Some(dead) = crew.iter().position(JoinHandle::is_finished) {
        stop_with(SEAM, DIED, &[("helper", Value::U(dead as u64)), ("scene", hex(scene))]);
    }
    let Some(desk) = desks().iter().find(|desk| desk.held.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_ok()) else {
        return without(Without::NoDeskFree);
    };
    #[cfg(feature = "telemetry")]
    level(crew);
    // SAFETY: the desk is this walk's and its board is closed: no
    // helper is inside.
    unsafe { *desk.job.get() = Some(Job { scene, world, head, end, mxcsr: mxcsr(), kind }) };
    desk.board.open(blocks);
    for helper in crew {
        helper.thread().unpark();
    }
    Some(Helped { places, desk, blocks, own: 0, dropped: 0, here: [0; ROOM / 64] })
}

/// The walk's thread sleeps for `helper` (`up`), or has it out again. The
/// title's threads wait for a processor by the dozen, many at the priority
/// of the walk's own thread: behind them the helper would wait for turns
/// of a time slice. So for the few records it still looks at it stands
/// above them all, and then goes back.
fn lift(helper: &JoinHandle<()>, up: bool) {
    let to = if up { THREAD_PRIORITY_TIME_CRITICAL } else { REST.load(Ordering::Relaxed) };
    // SAFETY: the live handle of a thread of ours.
    unsafe { SetThreadPriority(helper.as_raw_handle(), to) };
}

/// The measuring build's trial: the helper stands at the priority of the
/// thread it helps, read at each walk, set when it is another.
#[cfg(feature = "telemetry")]
fn level(crew: &[JoinHandle<()>]) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
    if !LEVEL.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: this thread's own handle.
    let own = unsafe { GetThreadPriority(GetCurrentThread()) };
    // One that cannot be read answers the highest number: left alone.
    if own <= THREAD_PRIORITY_TIME_CRITICAL && REST.swap(own, Ordering::Relaxed) != own {
        crew.iter().for_each(|helper| lift(helper, false));
    }
}

impl Helped {
    /// The rows of block `k` for the commit, the blocks before it
    /// fetched: `own` when the walk's thread looked into its own.
    pub(super) fn fetch<'a>(&mut self, k: usize, own: &'a mut Looks, mut look: impl FnMut(usize, &mut Looks)) -> &'a Looks {
        let mut looked = 0;
        let here = &mut self.here;
        let desk: &'static Desk = self.desk;
        let (rows, from) = desk.board.fetch(k, own, |k, rows| {
            looked += 1;
            here[k / 64] |= 1 << (k % 64);
            look(k, rows);
        });
        self.own += looked;
        self.dropped += u64::from(from == From::Own);
        rows
    }

    /// Whether the walk's thread looked at block `k`, fetched already.
    pub(super) fn looked_here(&self, k: usize) -> bool {
        self.here[k / 64] >> (k % 64) & 1 != 0
    }

    /// The walk's end: no helper is inside when this returns. `late`:
    /// the records whose look the walk's thread made again, by the
    /// question a helper could not ask.
    pub(super) fn close(self, late: [u32; 4]) {
        #[cfg(feature = "telemetry")]
        let from = std::time::Instant::now();
        let crew = crew(self.places);
        let waited = match self.desk.board.close_within(PATIENCE, |helper, up| lift(&crew[helper], up)) {
            Ok(waited) => waited,
            Err((helper, _)) => stop_with(SEAM, NEVER_LEFT, &[("helper", Value::U(helper as u64)), ("blocks", Value::U(self.blocks as u64)), ("waited_ms", Value::U(PATIENCE.as_millis() as u64))]),
        };
        #[cfg(feature = "telemetry")]
        super::measure::crew::closed(self.blocks as u64, self.own, self.dropped, from.elapsed(), waited, late);
        #[cfg(not(feature = "telemetry"))]
        let _ = (waited, late);
        self.desk.held.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_of_one_block_or_of_more_than_the_board_has_goes_without() {
        assert_eq!([0, 1, 2, ROOM, ROOM + 1].map(fits), [Err(Without::OneBlock), Err(Without::OneBlock), Ok(()), Ok(()), Err(Without::MoreBlocksThanTheBoard)]);
    }

    #[test]
    fn a_helper_stands_above_the_title_only_while_it_is_slept_for() {
        use windows_sys::Win32::System::Threading::GetThreadPriority;
        let (send, wait) = std::sync::mpsc::channel::<()>();
        let helper = std::thread::spawn(move || wait.recv().unwrap_or(()));
        // SAFETY: the live handle of the thread just made.
        let of = |helper: &JoinHandle<()>| unsafe { GetThreadPriority(helper.as_raw_handle()) };
        lift(&helper, true);
        assert_eq!(of(&helper), THREAD_PRIORITY_TIME_CRITICAL);
        lift(&helper, false);
        assert_eq!(of(&helper), THREAD_PRIORITY_NORMAL);
        drop(send);
        helper.join().unwrap();
    }
}
