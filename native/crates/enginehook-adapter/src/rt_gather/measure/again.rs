//! The look run again on some walks: once more before the title's walk
//! (what other threads change meanwhile) and once after it (what the walk
//! wrote that the look reads).

use std::cell::RefCell;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use enginehook_rt_gather::again::{again, world as world_fields, Again};
use enginehook_rt_gather::mem::Process;
use enginehook_rt_gather::walk::{look_all, Looks};
use enginehook_rt_gather::world::World;

use super::super::{Asked, Places, BLOCK};

/// When the second look is taken.
#[derive(Clone, Copy)]
pub(super) enum When {
    BeforeTheWalk = 0,
    AfterTheWalk = 1,
}

const NAMES: [&str; 2] = ["look-again-before-the-walk", "look-again-after-the-walk"];

thread_local! {
    /// The second look of this thread's walks, kept between them.
    static SECOND: RefCell<Looks> = RefCell::new(Looks::default());
}

/// The sums of the second looks, and the walks in which the values read
/// at the walk's entry (camera, frame, switches) were no longer the same
/// bits; which of them is counted by name with the records' fields.
static SUMS: Mutex<Option<[Again; 2]>> = Mutex::new(None);
static WORLDS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static WALKS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Looks at the scene again and adds what differs from `first`.
pub(super) fn look(when: When, m: &Process, places: &'static Places, scene: u64, world: &World, first: &Looks) {
    let now = places.world(m);
    SECOND.with_borrow_mut(|second| {
        look_all(m, &Asked(places), &now, scene, BLOCK, second, |_, _, _| {});
        let mut found = again(first, second);
        let mut moved = Vec::new();
        world_fields(world, &now, &mut moved);
        for &name in &moved {
            found.count(name, 1);
        }
        WALKS[when as usize].fetch_add(1, Ordering::Relaxed);
        WORLDS[when as usize].fetch_add(u64::from(!moved.is_empty()), Ordering::Relaxed);
        if let Ok(mut sums) = SUMS.lock() {
            sums.get_or_insert_with(Default::default)[when as usize].add(found);
        }
    });
}

/// The text of one second look's sums.
pub(super) fn text(name: &str, walks: u64, worlds: u64, sum: &Again, out: &mut String) {
    let mut line = |what: &str, n: u64| {
        let _ = writeln!(out, "{name}\t{what}\t{n}");
    };
    line("walks", walks);
    line("walks-entry-values-changed", worlds);
    line("walks-lists-changed", sum.lists_changed.into());
    line("records", sum.records.into());
    line("records-equal", sum.equal.into());
    for (field, n) in &sum.changed {
        let _ = writeln!(out, "{name}\tchanged-{field}\t{n}");
    }
    for (entity, kind, field) in &sum.first {
        let _ = writeln!(out, "{name}\tfirst-kind-{kind}-{field}\t{entity:#x}");
    }
}

/// The lines of the second looks.
pub(super) fn lines(out: &mut String) {
    let Ok(sums) = SUMS.lock() else { return };
    let none = Default::default();
    let sums = sums.as_ref().unwrap_or(&none);
    for which in 0..2 {
        text(NAMES[which], WALKS[which].load(Ordering::Relaxed), WORLDS[which].load(Ordering::Relaxed), &sums[which], out);
    }
}
