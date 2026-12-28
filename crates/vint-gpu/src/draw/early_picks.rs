//! Passes over a view heap's buffer views ahead of the recorder's
//! (`VINT_EARLY_PICKS=1`, off by default).
//!
//! The first list of a frame with a shader that picks buffers by index looks
//! at every slot something named since the frame before
//! ([`super::State::heap_buffers`]). That list is the depth prepass, and the
//! frame's first draws are not sent before it is closed. A helper looks at
//! the slots named so far while the title prepares the frame, with the same
//! indexes, logs and lock. The recorder's own pass still runs at its place
//! and looks at whatever was named since, so what a list reads does not
//! depend on whether, or how far, the helper came. The helper has no list:
//! the copies are held and refreshed by the recorder's pass alone.

use super::{HEAP_PICKS, Picks, joined, picked};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Between two looks at the logs in one frame.
const AGAIN: Duration = Duration::from_millis(1);
/// Longest a frame's looks go on where no recorder comes.
const MOST: Duration = Duration::from_millis(40);

/// A recorder wants the indexes: the helper stops at the next slot.
static WANTED: AtomicBool = AtomicBool::new(false);
/// The recorders' passes so far.
static CLAIMS: AtomicU64 = AtomicU64::new(0);

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = selected(std::env::var("VINT_EARLY_PICKS").ok().as_deref());
        if on {
            tracing::info!("VINT_EARLY_PICKS=1: buffer views are looked at ahead of the recorder");
        }
        on
    })
}

fn selected(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Before a recorder takes the lock.
pub(super) fn claim() {
    WANTED.store(true, Ordering::Release);
}

/// Once it has it.
pub(super) fn claimed() {
    WANTED.store(false, Ordering::Release);
    CLAIMS.fetch_add(1, Ordering::Release);
}

/// The title's lists of a frame have all been sent (its present).
pub(crate) fn kick() {
    static HELPER: OnceLock<Option<std::thread::Thread>> = OnceLock::new();
    if !on() {
        return;
    }
    let helper = HELPER.get_or_init(|| {
        std::thread::Builder::new()
            .name("Vint early views".into())
            .spawn(run)
            .inspect_err(|error| tracing::warn!(%error, "early buffer view helper unavailable"))
            .ok()
            .map(|h| h.thread().clone())
    });
    if let Some(helper) = helper {
        KICKED.store(true, Ordering::Release);
        helper.unpark();
    }
}
static KICKED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Totals {
    frames: u64,
    passes: u64,
    slots: u64,
    left: u64,
    micros: u64,
}

fn run() {
    crate::host::frame_thread();
    let mut totals = Totals::default();
    loop {
        while !KICKED.swap(false, Ordering::Acquire) {
            std::thread::park();
        }
        let (began, claims) = (Instant::now(), CLAIMS.load(Ordering::Acquire));
        while CLAIMS.load(Ordering::Acquire) == claims && began.elapsed() < MOST {
            pass(&mut totals);
            std::thread::sleep(AGAIN);
        }
        totals.frames += 1;
        if totals.frames == 1000 {
            let per = |n: u64| n as f64 / 1000.0;
            tracing::info!(
                "buffer views ahead of the recorder, a frame: passes {:.1}, slots {:.0}, left to the recorder {:.0}, \
                 {:.2} ms",
                per(totals.passes),
                per(totals.slots),
                per(totals.left),
                per(totals.micros) / 1000.0
            );
            totals = Totals::default();
        }
    }
}

fn pass(totals: &mut Totals) {
    let mut kept = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
    for picks in kept.iter_mut().flat_map(|k| k.values_mut()) {
        if WANTED.load(Ordering::Acquire) {
            return;
        }
        // A heap's first pass is the recorder's.
        if picks.passes == 0 || picks.home == 0 {
            continue;
        }
        let started = Instant::now();
        // SAFETY of the look: the title's heap takes its entry out under
        // this lock before it goes (`super::forget_heap`).
        let heap = crate::descriptor::heap(picks.home as crate::object::This);
        let Some(host) = heap.host() else { continue };
        if !collect(picks, host) {
            continue;
        }
        let named = picks.pending.len();
        look(
            picks,
            || WANTED.load(Ordering::Acquire),
            |index| {
                let handle = heap.handle(index)?;
                let view = host.mirror(index, handle, true)?;
                picked(host, index, handle, &view)
            },
        );
        let left = picks.pending.len();
        if left == 0 && named != 0 {
            // The old publication's references go here too.
            picks.publish();
        }
        totals.passes += 1;
        totals.slots += (named - left) as u64;
        totals.left += left as u64;
        totals.micros += started.elapsed().as_micros() as u64;
    }
}

/// Takes the slots named since the last pass into `pending`. `false` where
/// the logs no longer have them all: nothing is taken, and the recorder's
/// pass looks at every slot.
fn collect(picks: &mut Picks, host: &crate::descriptor::host::HostHeap) -> bool {
    // The counts before the logs and before anything is resolved, as the
    // recorder's pass takes them.
    let seq = crate::descriptor::stage::seq();
    let ended = crate::descriptor::ended_count();
    let (Some(changes), Some(entries)) = (
        crate::descriptor::stage::changes_in(picks.seq, seq),
        crate::descriptor::ended_in(picks.ended, ended),
    ) else {
        return false;
    };
    let mut slots = std::mem::take(&mut picks.pending);
    if host.has_buffer_changes() {
        slots.append(&mut host.buffer_changes());
    }
    picks.ended_slots(entries, &mut slots);
    if !changes.is_empty() {
        picks.watched_meeting(&joined(changes), &mut slots);
    }
    // Looked at from the end: in rising order.
    slots.sort_unstable_by(|a, b| b.cmp(a));
    slots.dedup();
    picks.pending = slots;
    picks.seq = seq;
    picks.ended = ended;
    picks.deltas = true;
    true
}

/// `VINT_PICK_CHECK=1` (bench): after every 256th recorder's pass, whether
/// what is kept for each slot is what a look at it now finds, but for slots
/// named since the pass began. Works with the early passes on or off. Slow
/// (every slot): not for timing.
#[cfg(feature = "bench")]
pub(super) fn check(picks: &Picks, heap: &crate::descriptor::Heap, host: &crate::descriptor::host::HostHeap) {
    static ON: OnceLock<bool> = OnceLock::new();
    if picks.passes % 256 != 2
        || !*ON.get_or_init(|| selected(std::env::var("VINT_PICK_CHECK").ok().as_deref()))
    {
        return;
    }
    let mut slots: Vec<u32> = host.buffer_slots();
    slots.extend(picks.slots.keys().copied());
    slots.sort_unstable();
    slots.dedup();
    let mut wrong: Vec<u32> = slots
        .iter()
        .copied()
        .filter(|&index| {
            let now = heap.handle(index).and_then(|handle| {
                picked(host, index, handle, &host.mirror(index, handle, true)?)
            });
            match (picks.slots.get(&index), &now) {
                (None, None) => false,
                (Some(a), Some(b)) => !a.same(b),
                _ => true,
            }
        })
        .collect();
    let looked = slots.len();
    let found = wrong.len();
    // Named since: the next pass looks at these.
    let changes = crate::descriptor::stage::changes_in(picks.seq, crate::descriptor::stage::seq());
    let entries = crate::descriptor::ended_in(picks.ended, crate::descriptor::ended_count());
    let (Some(changes), Some(entries)) = (changes, entries) else {
        return;
    };
    let mut named = host.buffer_changes_named();
    picks.ended_slots(entries, &mut named);
    let changes = joined(changes);
    picks.watched_meeting(&changes, &mut named);
    let named: std::collections::HashSet<u32> = named.into_iter().collect();
    wrong.retain(|slot| {
        !named.contains(slot)
            // A slot seen for the first time, or on other memory now.
            && !heap.handle(*slot).and_then(|h| host.mirror(*slot, h, true)).is_some_and(|view| {
                crate::descriptor::host::buffer_copy_watched(&view)
                    .is_some_and(|(_, (from, to))| changes.iter().any(|&(a, b)| a < to && from < b))
            })
    });
    if wrong.is_empty() {
        tracing::info!("buffer view check: {looked} slots as kept ({found} named since)");
    } else {
        tracing::error!(
            "buffer view check: {} of {looked} slots differ with nothing naming them: {:?}",
            wrong.len(),
            &wrong[..wrong.len().min(16)]
        );
    }
}

/// Looks at `pending` until it is empty or `stop` says so. A slot leaves it
/// only once its record is replaced.
fn look(
    picks: &mut Picks,
    stop: impl Fn() -> bool,
    mut resolve: impl FnMut(u32) -> Option<super::Picked>,
) {
    while !stop()
        && let Some(&index) = picks.pending.last()
    {
        let now = resolve(index);
        picks.replace(index, now);
        picks.pending.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(slot: u32, seed: u32) -> super::super::Picked {
        let start = u64::from(slot % 71) * 64;
        super::super::Picked {
            watch: (start, start + if seed & 1 == 0 { 128 } else { 131072 }),
            entry: (seed % 5 != 0).then_some(seed % 47),
            copy: None,
        }
    }

    #[test]
    fn only_an_explicit_one_turns_it_on() {
        for value in [None, Some("0"), Some(""), Some("yes")] {
            assert!(!selected(value));
        }
        assert!(selected(Some("1")));
    }

    /// A helper stopped anywhere leaves the rest to the next pass: the
    /// indexes end as one serial pass over the same slots makes them.
    #[test]
    fn an_early_pass_stopped_anywhere_ends_as_a_serial_one() {
        for cut in [0, 1, 7, 100, 299, 300, 500] {
            let mut serial = Picks::default();
            let mut early = Picks { deltas: true, ..Default::default() };
            for slot in 0..400 {
                serial.put(slot, item(slot, slot));
                early.put(slot, item(slot, slot));
            }
            let now = |slot: u32| (slot % 7 != 0).then(|| item(slot, slot * 3 + 1));
            early.pending = (50..350).rev().collect();
            let done = std::cell::Cell::new(0);
            look(&mut early, || done.get() == cut, |slot| {
                done.set(done.get() + 1);
                now(slot)
            });
            assert_eq!(early.pending.len(), 300 - cut.min(300) as usize);
            // The recorder's pass: what was left, and slots named again.
            let mut slots = std::mem::take(&mut early.pending);
            slots.extend(300..360);
            slots.sort_unstable();
            slots.dedup();
            for slot in slots {
                early.replace(slot, now(slot));
            }
            for slot in 50..360 {
                serial.replace(slot, now(slot));
            }
            assert_eq!(serial.slots.len(), early.slots.len());
            assert!(serial.slots.iter().all(|(slot, p)| p.same(&early.slots[slot])));
            assert_eq!(serial.by_entry, early.by_entry);
            assert_eq!(serial.by_watch, early.by_watch);
            assert_eq!(serial.big_watch, early.big_watch);
        }
    }
}
