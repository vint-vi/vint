//! What each thread of the process is for (measuring build): the title's main,
//! render, submit, recording, placement, job-queue and audio threads, ours,
//! and the rest. Every title thread starts at the same thunk, so the start
//! address does not tell them apart: the title function that runs the thread
//! does, and it is on the thread's stack.
//!
//! [`Scanner::scan`] runs once a second on a reporter thread. A thread it has
//! not named yet is suspended once for a copy of its stack (the stall
//! watchdog's [`Sampler`], same deadlock rules) and named by the outermost
//! frame inside one of the [`Entry`] ranges the app passes in; the two job
//! queues share one function and differ by the queue id in the thread's own
//! block. A named thread is never suspended again.
//!
//! [`current`] answers the calling thread's role from a thread-local, filled
//! from the table once. Roles label measurements; nothing reads one to decide.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};

/// A thread's part in the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Role {
    Main,
    Render,
    Submit,
    Record,
    Placement,
    Jobs0,
    Jobs1,
    Audio,
    /// A title thread with none of the roles above.
    Title,
    /// A thread this program started.
    Ours,
    /// The driver's, the runtime's and the system's threads, and a thread not
    /// named yet.
    Other,
}

/// Number of roles.
pub const ROLES: usize = 11;

impl Role {
    pub const ALL: [Role; ROLES] = [
        Role::Main,
        Role::Render,
        Role::Submit,
        Role::Record,
        Role::Placement,
        Role::Jobs0,
        Role::Jobs1,
        Role::Audio,
        Role::Title,
        Role::Ours,
        Role::Other,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Role::Main => "main",
            Role::Render => "render",
            Role::Submit => "submit",
            Role::Record => "record",
            Role::Placement => "placement",
            Role::Jobs0 => "jobs0",
            Role::Jobs1 => "jobs1",
            Role::Audio => "audio",
            Role::Title => "title-other",
            Role::Ours => "ours",
            Role::Other => "other",
        }
    }

    pub fn from_name(name: &str) -> Option<Role> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }
}

/// Threads the table holds; later ones stay unnamed for [`current`].
const TABLE: usize = 256;
const NONE: u8 = u8::MAX;

struct Slot {
    tid: AtomicU32,
    role: AtomicU8,
}

static SLOTS: [Slot; TABLE] = [const { Slot { tid: AtomicU32::new(0), role: AtomicU8::new(NONE) } }; TABLE];
static USED: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static OWN: Cell<u8> = const { Cell::new(NONE) };
}

/// The role recorded for thread `tid`.
pub fn role_of(tid: u32) -> Option<Role> {
    let used = USED.load(Acquire).min(TABLE);
    let slot = SLOTS[..used].iter().find(|s| s.tid.load(Acquire) == tid)?;
    Role::ALL.get(slot.role.load(Relaxed) as usize).copied()
}

/// The threads recorded with `role` (a reader's call: it allocates).
pub fn threads(role: Role) -> Vec<u32> {
    let used = USED.load(Acquire).min(TABLE);
    SLOTS[..used]
        .iter()
        .filter(|s| s.role.load(Relaxed) == role as u8)
        .map(|s| s.tid.load(Acquire))
        .filter(|tid| *tid != 0)
        .collect()
}

/// The calling thread's role ([`Role::Other`] until the scanner named it).
#[inline]
pub fn current() -> Role {
    OWN.with(|own| {
        if let Some(role) = Role::ALL.get(own.get() as usize) {
            return *role;
        }
        let Some(role) = role_of(crate::perf::thread_id()) else { return Role::Other };
        // A plain title role may still become a precise one.
        if role != Role::Title {
            own.set(role as u8);
        }
        role
    })
}

/// Records `role` for `tid` (the scanner's thread only).
fn record(tid: u32, role: Role) {
    let used = USED.load(Relaxed).min(TABLE);
    let slot = SLOTS[..used].iter().find(|s| s.tid.load(Relaxed) == tid).or_else(|| {
        SLOTS[..used].iter().find(|s| s.tid.load(Relaxed) == 0).or_else(|| {
            (used < TABLE).then(|| {
                USED.store(used + 1, Release);
                &SLOTS[used]
            })
        })
    });
    if let Some(slot) = slot {
        slot.role.store(role as u8, Relaxed);
        slot.tid.store(tid, Release);
    }
}

fn forget(tid: u32) {
    let used = USED.load(Relaxed).min(TABLE);
    if let Some(slot) = SLOTS[..used].iter().find(|s| s.tid.load(Relaxed) == tid) {
        slot.tid.store(0, Release);
    }
}

/// A title function that runs a thread, as addresses in the loaded image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub begin: usize,
    pub end: usize,
    pub role: Role,
}

/// What the scanner needs to know about the loaded title.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// The title image: base and size.
    pub title: (usize, usize),
    pub entries: Vec<Entry>,
    /// The job worker's queue id: thread-local slot, and byte offset in it.
    pub queue_id: (usize, usize),
}

/// The role of the outermost frame inside an entry (`frames`: innermost
/// first).
pub fn of_stack(frames: &[usize], entries: &[Entry]) -> Option<Role> {
    frames.iter().rev().find_map(|pc| entries.iter().find(|e| (e.begin..e.end).contains(pc)).map(|e| e.role))
}

/// The role of a worker of title job queue `id`.
pub fn of_queue(id: u32) -> Role {
    match id {
        0 => Role::Jobs0,
        1 => Role::Jobs1,
        3 => Role::Audio,
        _ => Role::Title,
    }
}

#[cfg(windows)]
pub use scan::Scanner;

#[cfg(windows)]
mod scan {
    use std::collections::HashMap;

    use super::{Facts, Role, forget, of_queue, of_stack, record};
    use crate::stall::Sampler;

    /// Scans a title thread stays unnamed for before it counts as another
    /// title thread: each costs it one suspension.
    const TRIES: u32 = 10;
    /// Frames walked: the entry is the outermost title function.
    const FRAMES: usize = 256;

    /// Names the process's threads (module doc). Lives on its own thread.
    pub struct Scanner {
        facts: Facts,
        /// This program's image: base and size.
        own: (usize, usize),
        sampler: Sampler,
        known: HashMap<u32, (Role, u32)>,
    }

    impl Scanner {
        pub fn new(facts: Facts, own: (usize, usize)) -> Self {
            Self { facts, own, sampler: Sampler::new(), known: HashMap::new() }
        }

        /// One pass over the live `threads` (id, name, start address), the
        /// calling thread excepted.
        pub fn scan<'a>(&mut self, threads: impl Iterator<Item = (u32, &'a str, usize)>) {
            let mut live = HashMap::new();
            for (tid, name, start) in threads {
                let known = self.known.get(&tid).copied();
                let (role, tries) = match known {
                    Some((role, tries)) if role != Role::Title || tries >= TRIES => (role, tries),
                    before => (self.name(tid, name, start), before.map_or(1, |(_, tries)| tries + 1)),
                };
                if known.map(|(role, _)| role) != Some(role) {
                    record(tid, role);
                    crate::frame_cpu::follow(tid, role);
                }
                live.insert(tid, (role, tries));
            }
            for tid in self.known.keys().filter(|tid| !live.contains_key(tid)) {
                forget(*tid);
                crate::frame_cpu::unfollow(*tid);
            }
            self.known = live;
        }

        fn name(&mut self, tid: u32, name: &str, start: usize) -> Role {
            let inside = |(base, size): (usize, usize)| start >= base && start - base < size;
            if name.starts_with("title-main") {
                return Role::Main;
            }
            if inside(self.facts.title) {
                let stack = self.sampler.stack(tid, FRAMES);
                return match of_stack(&stack.frames, &self.facts.entries) {
                    Some(Role::Jobs0) => {
                        let (slot, offset) = self.facts.queue_id;
                        crate::stall::tls_word(tid, slot, offset).map_or(Role::Title, of_queue)
                    }
                    Some(role) => role,
                    None => Role::Title,
                };
            }
            if inside(self.own) { Role::Ours } else { Role::Other }
        }
    }
}

#[cfg(test)]
#[path = "roles/tests.rs"]
mod tests;
