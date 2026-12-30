//! Live slots: a descriptor the title rewrites while it may be the source of
//! a copy.
//!
//! D3D12 wants no copy to read a descriptor while another thread writes it.
//! Most sources keep that by themselves: a context's own node slots, or a
//! record written once before anyone can name it. A streamed texture's view
//! does not. Its record is rewritten in place at each change of its mips: by
//! the streaming worker at the flush (from the thread), by the render thread
//! at the finalise. The title's own lock keeps these writers apart, but no
//! recording thread takes it, and those copy the same record into their tables
//! (the table fill copies it).
//!
//! # What the lock protects
//! The **source** of a copy, nothing else: the staging heap's slot of a
//! record of the placed range (and its word), which is normal memory. A copy
//! reads it; a rewrite stores to it. The destinations are not its business:
//! a fill writes its context's own table, a single copy writes under its
//! slot's lock ([`super::write::copy_simple`]), a rewrite writes its record's
//! slot in the visible heap, and none of these is another's.
//!
//! # The lock
//! Copies are frequent and rewrites rare, and a copy stores to
//! write-combined memory (the visible heap and the word buffer), after which
//! a locked instruction waits until the processor has written its combining
//! buffers out (about 85 ns on a Zen 4). So the lock is one-sided: each
//! thread has a part of its own, enters it with one locked exchange before
//! its first store and leaves it with a plain store. A rewrite raises one
//! flag, then waits until every part is empty; a copy that finds the flag
//! steps back and waits for the rewrite.
//!
//! # Why the plain store is enough
//! - Entering: the copy's exchange and the rewrite's flag store are both
//!   full barriers, so either the rewrite sees the part taken or the copy
//!   sees the flag.
//! - Leaving: the processor keeps the order of a thread's stores to normal
//!   memory and of its loads against them, so when a rewrite sees the part
//!   empty, every read the copy made of the source is done. The rewrite's
//!   stores come after.
//! - A plain store may become visible before the same thread's earlier
//!   stores to write-combined memory. That concerns only what the copy
//!   wrote, its destination, which this lock does not protect and no rewrite
//!   stores to. Those stores are out before the card reads them: the thread
//!   runs a locked instruction or enters the kernel before its list can be
//!   handed on, as for every write-combined store of a recording thread.
//! - After a rewrite: its flag is cleared with a full barrier after its
//!   stores to the source, so a copy that enters then reads the new record.
//!
//! A thread that holds a part takes no slot lock and starts no rewrite
//! ([`super::write::copy_simple`] takes its slot's lock before).

use std::marker::PhantomData;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A thread's part, alone on its cache lines (two: the processor fetches
/// them in pairs): how many copies of its thread are under way. Only its
/// thread stores to it.
#[repr(align(128))]
struct Part(AtomicU32);

struct Split {
    /// Every thread's part, for the process: a thread that ends leaves an
    /// empty one.
    parts: Mutex<Vec<&'static Part>>,
    /// Held by the rewrite under way; a copy that stepped back waits on it.
    rewrite: Mutex<()>,
    /// Not zero while a rewrite wants or has the slots.
    rewriting: AtomicU32,
}

impl Split {
    const fn new() -> Self {
        Self { parts: Mutex::new(Vec::new()), rewrite: Mutex::new(()), rewriting: AtomicU32::new(0) }
    }

    /// A new thread's part.
    fn join(&self) -> &'static Part {
        let part: &'static Part = Box::leak(Box::new(Part(AtomicU32::new(0))));
        self.parts.lock().unwrap_or_else(PoisonError::into_inner).push(part);
        part
    }

    #[inline]
    fn shared<'a>(&'a self, part: &'a Part) -> Copying<'a> {
        let before = part.0.load(Ordering::Relaxed);
        loop {
            // The exchange is the barrier: the flag is read after every
            // thread can see the part taken.
            part.0.swap(before + 1, Ordering::SeqCst);
            // A copy inside another one of its thread already keeps the
            // rewrite out.
            if before != 0 || self.rewriting.load(Ordering::SeqCst) == 0 {
                return Copying { part, before, _thread: PhantomData };
            }
            self.step_back(part, before);
        }
    }

    #[cold]
    #[inline(never)]
    fn step_back(&self, part: &Part, before: u32) {
        part.0.store(before, Ordering::SeqCst);
        drop(self.rewrite.lock().unwrap_or_else(PoisonError::into_inner));
    }

    fn whole(&self) -> Rewriting<'_> {
        let one = self.rewrite.lock().unwrap_or_else(PoisonError::into_inner);
        self.rewriting.store(1, Ordering::SeqCst);
        // A part that joins from here on is empty and its thread sees the flag.
        let parts = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        for part in parts.iter() {
            let mut turns = 0u32;
            // A copy lasts some hundred nanoseconds; its thread may have
            // lost the processor meanwhile.
            while part.0.load(Ordering::SeqCst) != 0 {
                turns += 1;
                if turns < 64 { std::hint::spin_loop() } else { std::thread::yield_now() }
            }
        }
        drop(parts);
        Rewriting { split: self, _one: one }
    }
}

/// A copy under way on this thread; not sent to another.
#[must_use]
pub(super) struct Copying<'a> {
    part: &'a Part,
    before: u32,
    _thread: PhantomData<*const ()>,
}

impl Drop for Copying<'_> {
    #[inline]
    fn drop(&mut self) {
        // A plain store: nothing waits on the stores to write-combined memory
        // before it. The measuring build can put the old locked instruction
        // back to see the difference.
        if enginehook_telemetry::ab_on!("live-plain-exit", true) {
            self.part.0.store(self.before, Ordering::Release);
        } else {
            self.part.0.swap(self.before, Ordering::SeqCst);
        }
    }
}

/// A rewrite under way: no copy reads meanwhile.
#[must_use]
pub(super) struct Rewriting<'a> {
    split: &'a Split,
    _one: MutexGuard<'a, ()>,
}

impl Drop for Rewriting<'_> {
    fn drop(&mut self) {
        self.split.rewriting.store(0, Ordering::SeqCst);
    }
}

static LIVE: Split = Split::new();

/// Held while a copy reads sources that may be live slots.
#[inline]
pub(super) fn copying() -> Copying<'static> {
    thread_local! {
        static MINE: &'static Part = LIVE.join();
    }
    LIVE.shared(MINE.with(|part| *part))
}

/// Held while a live slot is rewritten: no copy reads meanwhile.
pub(super) fn rewriting() -> Rewriting<'static> {
    LIVE.whole()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;

    use super::Split;

    fn leaked() -> &'static Split {
        Box::leak(Box::new(Split::new()))
    }

    /// A copy takes its part and gives it back, also inside another copy of
    /// its thread; a rewrite with no copy under way goes through.
    #[test]
    fn a_copy_takes_and_leaves_its_part() {
        let split = leaked();
        let part = split.join();
        let outer = split.shared(part);
        assert_eq!(part.0.load(Ordering::SeqCst), 1);
        let inner = split.shared(part);
        assert_eq!(part.0.load(Ordering::SeqCst), 2);
        drop(inner);
        assert_eq!(part.0.load(Ordering::SeqCst), 1);
        drop(outer);
        assert_eq!(part.0.load(Ordering::SeqCst), 0);
        drop(split.whole());
        assert_eq!(split.rewriting.load(Ordering::SeqCst), 0);
        drop(split.shared(part));
    }

    /// A rewrite waits for a copy under way, and a copy that comes during a
    /// rewrite waits for its end.
    #[test]
    fn a_rewrite_and_a_copy_keep_each_other_out() {
        let split = leaked();
        let part = split.join();
        let copy = split.shared(part);
        let done = Arc::new(AtomicBool::new(false));
        let rewriter = std::thread::spawn({
            let done = done.clone();
            move || {
                let rewrite = split.whole();
                done.store(true, Ordering::SeqCst);
                drop(rewrite);
            }
        });
        while split.rewriting.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!done.load(Ordering::SeqCst), "the rewrite waits for the copy");
        drop(copy);
        rewriter.join().unwrap();
        assert!(done.load(Ordering::SeqCst));

        let rewrite = split.whole();
        let entered = Arc::new(AtomicBool::new(false));
        let copier = std::thread::spawn({
            let entered = entered.clone();
            move || {
                let part = split.join();
                let copy = split.shared(part);
                entered.store(true, Ordering::SeqCst);
                drop(copy);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!entered.load(Ordering::SeqCst), "the copy waits for the rewrite");
        drop(rewrite);
        copier.join().unwrap();
        assert!(entered.load(Ordering::SeqCst));
    }

    /// Four threads copy and one rewrites, many times: a rewrite never runs
    /// beside a copy.
    #[test]
    fn copies_and_rewrites_never_overlap() {
        let split = leaked();
        let copies = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let copiers: Vec<_> = (0..4)
            .map(|_| {
                let (copies, stop) = (copies.clone(), stop.clone());
                std::thread::spawn(move || {
                    let part = split.join();
                    while !stop.load(Ordering::Relaxed) {
                        let copy = split.shared(part);
                        copies.fetch_add(1, Ordering::SeqCst);
                        std::hint::spin_loop();
                        copies.fetch_sub(1, Ordering::SeqCst);
                        drop(copy);
                    }
                })
            })
            .collect();
        for _ in 0..20_000 {
            let rewrite = split.whole();
            assert_eq!(copies.load(Ordering::SeqCst), 0, "a copy beside a rewrite");
            drop(rewrite);
        }
        stop.store(true, Ordering::Relaxed);
        copiers.into_iter().for_each(|thread| thread.join().unwrap());
    }
}
