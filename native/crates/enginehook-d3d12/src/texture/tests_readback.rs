//! The readback child table, device-free: registration, the copy's list,
//! the submit value and the gate's take. The table is process-wide, so each
//! test uses its own parent pointers.

use super::readback::{self, Child, Target, Taken};

fn child(buffer: usize) -> Child {
    Child { buffer: buffer as *mut _, format: 41, width: 256, height: 256, row_pitch: 1024, at_write_end: false, slot_stride: 0, offset: 0, mapped: 0 }
}

#[test]
fn a_copy_is_taken_only_after_its_list_was_submitted() {
    let parent = 0x7100_0000usize as *mut std::ffi::c_void;
    readback::register(parent, child(0x7200_0000)).unwrap();
    assert_eq!(readback::register(parent, child(0x7300_0000)), Err(readback::TWICE));
    let (at, found) = readback::of(parent).unwrap();
    assert_eq!(found, child(0x7200_0000));
    assert_eq!(readback::take(parent), Taken::NotRecorded, "no copy yet");
    readback::recorded(at, 0xA000, 3);
    assert_eq!(readback::take(parent), Taken::NotSubmitted);
    readback::stamp(at, 0xA000, 2, 50);
    assert_eq!(readback::take(parent), Taken::NotSubmitted, "another recording generation of the list");
    readback::stamp(at, 0xB000, 3, 51);
    assert_eq!(readback::take(parent), Taken::NotSubmitted, "another list");
    readback::stamp(at, 0xA000, 3, 52);
    readback::stamp(at, 0xA000, 3, 60);
    assert_eq!(readback::take(parent), Taken::Submitted(52), "the first submission of that generation");
    assert_eq!(readback::take(parent), Taken::NotRecorded, "taken once");
    readback::recorded(at, 0xA000, 4);
    readback::stamp(at, 0xA000, 4, 70);
    assert_eq!(readback::take(parent), Taken::Submitted(70));
    assert!(readback::unregister(parent));
    assert!(!readback::unregister(parent));
    assert_eq!(readback::take(parent), Taken::Unregistered);
    assert_eq!(readback::of(parent), None);
    // A child copied at the engine's write-end call: the barrier path does
    // not see it (its barriers are recorded as they are), the write-end call
    // does; the take is the same.
    let end = 0x7180_0000usize as *mut std::ffi::c_void;
    readback::register(end, Child { at_write_end: true, ..child(0x7280_0000) }).unwrap();
    assert_eq!(readback::of(end), None, "the barrier path records no copy for it");
    let (at, found) = readback::at_write_end(end).unwrap();
    assert!(found.at_write_end);
    assert_eq!(readback::at_write_end(parent), None);
    readback::recorded(at, 0xC000, 1);
    readback::stamp(at, 0xC000, 1, 80);
    assert_eq!(readback::take(end), Taken::Submitted(80));
    assert!(readback::unregister(end));
    a_compute_copy_is_taken_on_its_queue_clock();
    latest_completed_content_outlives_any_backlog();
    a_child_without_content_declines_until_its_first_copy_completed();
    a_list_stamps_only_the_entries_it_noted();
    a_produced_write_is_open_only_from_its_writer_to_its_copy();
    the_clear_runs_order_reads_the_clear_copy();
    a_clear_is_copied_once_until_another_write();
    the_trace_runs_order_copies_only_the_writers_end();
    the_chain_runs_order_takes_the_group_dispatch_copy_on_compute();
    a_submission_never_stamps_a_later_recording();
    // One test: the table is process-wide, so filling it runs after the rest.
    let base = 0x7400_0000usize;
    let mut added = Vec::new();
    let full = loop {
        let parent = (base + 0x100 * added.len()) as *mut std::ffi::c_void;
        match readback::register(parent, child(0x7500_0000)) {
            Ok(()) => added.push(parent),
            Err(refusal) => break refusal,
        }
        assert!(added.len() <= readback::CHILDREN);
    };
    assert_eq!(full, readback::FULL);
    for parent in added {
        assert!(readback::unregister(parent));
    }
}

/// A latest-completed child: a read takes the newest target whose copy
/// completed, the create's content before any; a copy never lands on the
/// target a read answers, so the last completed content stays readable
/// however many copies are in flight, and the oldest of them is left to
/// complete.
fn latest_completed_content_outlives_any_backlog() {
    let parent = 0x7600_0000usize as *mut std::ffi::c_void;
    let latest = Child { slot_stride: 512, width: 1, height: 1, row_pitch: 256, format: 2, ..child(0x7700_0000) };
    assert_eq!(readback::register_latest(parent, Child { slot_stride: 0, ..latest }, true), Err(readback::SHAPE));
    assert_eq!(readback::register_latest(parent, Child { at_write_end: true, ..latest }, true), Err(readback::SHAPE));
    readback::register_latest(parent, latest, true).unwrap();
    assert!(readback::is_latest(parent));
    let read = |completed: u64| readback::read_offset(parent, completed).expect("a latest child").map(|(_, offset)| offset);
    let copy = |generation: u64, value: u64| {
        let (at, found) = readback::of(parent).unwrap();
        readback::recorded_target(at, found.offset, 0xE000, generation);
        if value != 0 {
            readback::stamp(at, 0xE000, generation, value);
        }
        found.offset
    };
    assert_eq!(read(0), Ok(0), "the create's content, before any copy");
    assert!(!readback::declines(parent, 0), "it has the create's content");
    let first = copy(1, 10);
    assert_ne!(first, 0, "not the target a read answers");
    assert_eq!(read(9), Ok(0), "copy 1 not complete");
    assert_eq!(read(10), Ok(first), "copy 1 complete");
    // The GPU stops at 10 while the engine keeps writing: copy 2 stays the
    // oldest in flight, copies 3.. share the last target.
    let second = copy(2, 20);
    let third = copy(3, 30);
    assert!(second != first && third != first && third != second);
    for n in 4..20 {
        assert_eq!(read(10), Ok(first), "the last completed content");
        assert_eq!(copy(n, 10 * n), third);
    }
    assert_eq!(read(20), Ok(second), "the oldest in flight completed");
    assert_eq!(copy(20, 0), first, "the older completed target is free");
    assert_eq!(read(190), Ok(third), "copy 19; copy 20 is not submitted");
    assert!(readback::unregister(parent));
    assert!(readback::read_offset(parent, 0).is_none());
    // A one-target child is not a latest child.
    readback::register(parent, latest).unwrap();
    assert!(!readback::is_latest(parent));
    assert!(!readback::declines(parent, 0));
    assert!(readback::read_offset(parent, 0).is_none());
    assert_eq!(readback::of(parent).map(|(_, c)| (c.slot_stride, c.offset)), Some((0, 0)));
    assert!(readback::unregister(parent));
}

#[test]
fn the_newest_completed_target_wins() {
    let t = |copy: u64, value: u64| Target { copy, value };
    let newest = readback::newest_complete;
    let none = t(0, 0);
    assert_eq!(newest([none; 3], true, 0), Ok(0));
    assert_eq!(newest([none; 3], false, 0), Err(readback::LATEST_NOT_READY));
    assert_eq!(newest([t(3, 30), t(4, 40), t(2, 20)], false, 40), Ok(1));
    assert_eq!(newest([t(3, 30), t(4, 40), t(2, 20)], false, 39), Ok(0));
    assert_eq!(newest([t(3, 30), t(4, 0), t(2, 20)], false, 99), Ok(0), "unsubmitted is never read");
    assert_eq!(newest([t(5, 50), t(6, 60), t(7, 70)], true, 45), Err(readback::LATEST_NOT_READY));
}

#[test]
fn the_next_copy_spares_the_newest_completed_and_the_oldest_in_flight() {
    let t = |copy: u64, value: u64| Target { copy, value };
    let next = readback::next_target;
    let none = t(0, 0);
    assert_eq!(next([none; 3], false, 0), 0);
    assert_eq!(next([t(1, 10), none, none], false, 0), 1);
    assert_eq!(next([t(1, 10), t(2, 20), t(3, 30)], false, 0), 2, "none complete: copy 1 is left to complete");
    assert_eq!(next([t(1, 10), t(2, 20), t(3, 30)], false, 30), 0, "the oldest completed");
    assert_eq!(next([t(4, 40), t(2, 20), t(3, 30)], false, 20), 0, "the newest in flight");
    assert_eq!(next([t(4, 0), t(2, 20), t(3, 30)], false, 20), 0, "unsubmitted counts as in flight");
}

/// Any pace of writes, completions and reads, the copies knowing only the
/// completed value the last read saw (the clock's own value is newer): once a
/// copy completed there is always content, and no read goes back.
#[test]
fn a_read_after_the_first_completion_always_finds_content() {
    let mut seed = 0x9E37_79B9u64;
    let mut roll = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % n
    };
    let mut targets = [Target { copy: 0, value: 0 }; readback::TARGETS];
    let (mut copies, mut completed, mut known, mut last) = (0u64, 0u64, 0u64, 0u64);
    for _ in 0..100_000 {
        match roll(4) {
            0 | 1 => {
                copies += 1;
                targets[readback::next_target(targets, false, known)] = Target { copy: copies, value: copies };
            }
            2 => completed += roll(copies - completed + 1),
            // A read: the next copies know the value it saw (`read_offset`).
            _ if completed != 0 => {
                known = completed;
                let read = targets[readback::newest_complete(targets, false, completed).expect("content")].copy;
                assert!(read >= last && read <= completed, "{read} after {last}, completed {completed}");
                last = read;
            }
            _ => {}
        }
        // Content is there at every step, not only where a read ran.
        assert!(completed == 0 || readback::newest_complete(targets, false, completed).is_ok());
    }
    assert!(last > 1_000);
}

/// A child with no creation content: a read declines until the first copy
/// completed (every such reader handles the engine's lock failure);
/// afterwards the last completed copy is always there.
fn a_child_without_content_declines_until_its_first_copy_completed() {
    let parent = 0x7800_0000usize as *mut std::ffi::c_void;
    let latest = Child { slot_stride: 0x1_0000, width: 256, height: 256, row_pitch: 256, format: 61, ..child(0x7900_0000) };
    readback::register_latest(parent, latest, false).unwrap();
    assert!(readback::declines(parent, 0), "no copy recorded");
    assert_eq!(readback::read_offset(parent, 0).unwrap(), Err(readback::LATEST_NOT_READY));
    let copy = |generation: u64| {
        let (at, found) = readback::of(parent).unwrap();
        readback::recorded_target(at, found.offset, 0xF000, generation);
        at
    };
    let at = copy(1);
    assert!(readback::declines(parent, 100), "copy 1 not submitted");
    readback::stamp(at, 0xF000, 1, 30);
    assert!(readback::declines(parent, 29), "copy 1 not complete");
    // Copies 2 to 5 in flight before copy 1 completed: it is still there.
    for generation in 2..6 {
        copy(generation);
    }
    assert!(!readback::declines(parent, 30));
    assert_eq!(readback::read_offset(parent, 30).unwrap().map(|(_, o)| o), Ok(0));
    assert!(readback::unregister(parent));
    assert!(!readback::declines(parent, 0), "unregistered");
}

#[test]
fn the_first_completion_is_the_first_copys_value() {
    assert!(readback::before_first_completion(0, 1_000));
    assert!(readback::before_first_completion(10, 9));
    assert!(!readback::before_first_completion(10, 10));
}

/// A list's submission stamps only the entries the list noted, each once,
/// and takes the notes; a list that noted none stamps nothing. Notes made
/// from several threads at once all reach the submission.
fn a_list_stamps_only_the_entries_it_noted() {
    use std::sync::Arc;
    let parents: Vec<*mut std::ffi::c_void> = (0..8).map(|i| (0x7900_0000usize + 0x100 * i) as *mut _).collect();
    let mut ats = Vec::new();
    for parent in &parents {
        readback::register(*parent, child(0x7A00_0000)).unwrap();
        ats.push(readback::of(*parent).unwrap().0);
    }
    let (list, other) = (0x1_0000usize, 0x2_0000usize);
    for at in &ats {
        readback::recorded(*at, list, 1);
    }
    // Another list's copies: its notes, its stamps.
    let theirs = readback::ListCopies::new();
    theirs.submitted(other, 1, 5);
    assert!(parents.iter().all(|p| readback::take(*p) == Taken::NotSubmitted), "a list that noted none");
    let notes = Arc::new(readback::ListCopies::new());
    let threads: Vec<_> = ats
        .iter()
        .map(|at| {
            let (notes, at) = (Arc::clone(&notes), *at);
            std::thread::spawn(move || {
                notes.note(at);
                notes.note(at);
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    notes.submitted(list, 1, 9);
    assert!(parents.iter().all(|p| readback::take(*p) == Taken::Submitted(9)), "every noted entry");
    // The notes were taken: a later submission of the list stamps nothing.
    readback::recorded(ats[0], list, 1);
    notes.submitted(list, 1, 10);
    assert_eq!(readback::take(parents[0]), Taken::NotSubmitted);
    // A new generation drops the notes of the old one.
    let mut notes = Arc::try_unwrap(notes).ok().unwrap();
    notes.note(ats[0]);
    notes.clear();
    notes.submitted(list, 1, 11);
    assert_eq!(readback::take(parents[0]), Taken::NotSubmitted);
    notes.note(ats[0]);
    notes.submitted(list, 1, 12);
    assert_eq!(readback::take(parents[0]), Taken::Submitted(12));
    for parent in parents {
        assert!(readback::unregister(parent));
    }
}

/// A copy recorded on an async compute list is stamped with that queue's
/// clock index and value; the gate takes it as `Taken::Compute`. The first
/// submission of the recording wins, clock and value together. A compute
/// stamp never names a latest-completed child's targets.
fn a_compute_copy_is_taken_on_its_queue_clock() {
    let parent = 0x7B00_0000usize as *mut std::ffi::c_void;
    readback::register(parent, child(0x7C00_0000)).unwrap();
    let (at, _) = readback::of(parent).unwrap();
    assert_eq!(readback::taken_before(parent), Some(false));
    readback::recorded(at, 0x3_0000, 1);
    assert_eq!(readback::taken_before(parent), Some(false), "recorded, not taken");
    let notes = readback::ListCopies::new();
    notes.note(at);
    notes.submitted_on(0x3_0000, 1, 2, 40);
    readback::stamp_on(at, 0x3_0000, 1, 0, 41);
    assert_eq!(readback::take(parent), Taken::Compute { clock: 2, value: 40 });
    assert_eq!(readback::take(parent), Taken::NotRecorded, "taken once");
    assert_eq!(readback::taken_before(parent), Some(true), "a compute copy counts as taken");
    assert_eq!(readback::taken_before(0x7B00_0800usize as *mut _), None);
    // The next copy on the direct list: a direct take again.
    readback::recorded(at, 0x4_0000, 1);
    readback::stamp_on(at, 0x4_0000, 1, 0, 7);
    assert_eq!(readback::take(parent), Taken::Submitted(7));
    assert!(readback::unregister(parent));
    let latest = 0x7B00_1000usize as *mut std::ffi::c_void;
    readback::register_latest(latest, Child { slot_stride: 0x4_0000, ..child(0x7C00_1000) }, false).unwrap();
    let (at, _) = readback::of(latest).unwrap();
    readback::recorded_target(at, 0, 0x5_0000, 1);
    readback::stamp_on(at, 0x5_0000, 1, 1, 9);
    assert_eq!(
        readback::read_offset(latest, u64::MAX).unwrap(),
        Err(readback::LATEST_NOT_READY),
        "a compute stamp names no target"
    );
    assert!(readback::unregister(latest));
}

/// A produced child (the pair and group textures): only the UAV writer
/// opens a write ([`readback::writer_opened`]), and only while it is open
/// does a barrier that leaves the write layout end it
/// ([`readback::writer_ends`]); the copy closes it; a new registration
/// starts closed. A barrier child always ends a write at that barrier.
fn a_produced_write_is_open_only_from_its_writer_to_its_copy() {
    let parent = 0x7B80_0000usize as *mut std::ffi::c_void;
    readback::register_produced(parent, child(0x7C80_0000)).unwrap();
    assert_eq!(readback::of(parent).map(|(at, _)| at), readback::produced(parent).map(|(at, _)| at));
    let (at, _) = readback::produced(parent).unwrap();
    assert!(readback::is_produced(at));
    assert_eq!(readback::write_open(parent), Some(false), "registered: the engine's own content");
    assert!(!readback::writer_ends(at), "no writer open: a barrier out of UAV ends nothing");
    assert_eq!(readback::writer_opened(parent), Some(at));
    assert_eq!(readback::write_open(parent), Some(true));
    assert_eq!(readback::opened_by(parent), Some(readback::OPENED_WRITER));
    assert!(readback::writer_ends(at), "the writer's own read-state barrier");
    readback::recorded(at, 0xE000, 1);
    assert_eq!(readback::write_open(parent), Some(false), "its copy closes it");
    assert!(!readback::writer_ends(at));
    readback::stamp(at, 0xE000, 1, 21);
    assert_eq!(readback::take(parent), Taken::Submitted(21));
    assert_eq!(readback::take(parent), Taken::NotRecorded);
    readback::writer_opened(parent);
    assert!(readback::unregister(parent));
    assert_eq!(readback::write_open(parent), None);
    readback::register_produced(parent, child(0x7C80_0000)).unwrap();
    assert_eq!(readback::write_open(parent), Some(false), "a new registration starts closed");
    assert!(readback::unregister(parent));
    assert_eq!(
        readback::register_produced(parent, Child { at_write_end: true, ..child(0x7C80_0000) }),
        Err(readback::SHAPE),
        "a write-end child is not a produced one"
    );
    // A barrier child: not produced, no writer to open, every write end copies.
    readback::register(parent, child(0x7C80_0000)).unwrap();
    let (at, _) = readback::of(parent).unwrap();
    assert!(!readback::is_produced(at));
    assert_eq!(readback::produced(parent), None);
    assert_eq!(readback::writer_opened(parent), None);
    assert!(readback::writer_ends(at));
    assert!(readback::unregister(parent));
}

/// The mode-0 clear and its copy on the context's direct list; the first-use
/// resolve's barrier into `RENDER_TARGET` on the fixup context is a barrier
/// only (no write is opened by it); the list is stamped, the gate takes the
/// copy; the next promotion of the unwritten slot reads the child as it is.
fn the_clear_runs_order_reads_the_clear_copy() {
    let parent = 0x7BE0_0000usize as *mut std::ffi::c_void;
    readback::register_produced(parent, child(0x7CE0_0000)).unwrap();
    let (at, _) = readback::produced(parent).unwrap();
    readback::recorded(at, 0xF000, 1); // the clear-end copy
    assert!(!readback::writer_ends(at), "the resolve's barrier: nothing to end");
    assert_eq!(readback::write_open(parent), Some(false));
    readback::stamp(at, 0xF000, 1, 31);
    assert_eq!(readback::take(parent), Taken::Submitted(31));
    assert_eq!(readback::take(parent), Taken::NotRecorded);
    assert_eq!(readback::write_open(parent), Some(false), "readable as it is");
    assert!(readback::unregister(parent));
}

/// A clear needs no copy when the child already holds one: only from the
/// submission of a clear's copy, and only until the next copy of anything else,
/// a write in progress or a new texture.
fn a_clear_is_copied_once_until_another_write() {
    let parent = 0x7BE8_0000usize as *mut std::ffi::c_void;
    readback::register_produced(parent, child(0x7CE8_0000)).unwrap();
    let (at, _) = readback::produced(parent).unwrap();
    assert!(!readback::holds_clear(at), "the engine's own content");
    let clear = |generation: u64| {
        readback::recorded(at, 0xF000, generation);
        readback::recorded_clear(at);
    };
    clear(1);
    assert!(!readback::holds_clear(at), "its list may still be thrown away");
    readback::stamp(at, 0xF000, 1, 31);
    assert!(readback::holds_clear(at));
    // The next clear left its copy out: the gate still waits for the first.
    assert_eq!(readback::take(parent), Taken::Submitted(31));
    assert!(readback::holds_clear(at), "taken, and still the content");
    assert_eq!(readback::take(parent), Taken::NotRecorded, "readable as it is");
    assert_eq!(readback::write_open(parent), Some(false));
    // The shader writes the slot: open, then copied.
    readback::writer_opened(parent);
    assert!(!readback::holds_clear(at));
    readback::recorded(at, 0xF000, 2);
    readback::stamp(at, 0xF000, 2, 32);
    assert!(!readback::holds_clear(at), "the child holds the shader's texels");
    clear(3);
    readback::stamp(at, 0xF000, 3, 33);
    assert!(readback::holds_clear(at));
    assert!(readback::unregister(parent));
    readback::register_produced(parent, child(0x7CE8_0000)).unwrap();
    let (again, _) = readback::produced(parent).unwrap();
    assert!(!readback::holds_clear(again), "another texture at the same address");
    assert!(readback::unregister(parent));
}

/// The mode-1 writer Dispatches and asks the read state; its
/// `UNORDERED_ACCESS -> SHADER_RESOURCE` barrier records the copy, stamped and
/// taken. Later frames bring only UAV uses of other decisions and the
/// resolve's first-use barrier: none opens a write, so the next promotion
/// reads the child (no producer wrote since).
fn the_trace_runs_order_copies_only_the_writers_end() {
    let parent = 0x7BF0_0000usize as *mut std::ffi::c_void;
    readback::register_produced(parent, child(0x7CF0_0000)).unwrap();
    let (at, _) = readback::produced(parent).unwrap();
    readback::writer_opened(parent);
    assert!(readback::writer_ends(at));
    readback::recorded(at, 0xF100, 1);
    readback::stamp(at, 0xF100, 1, 41);
    assert_eq!(readback::take(parent), Taken::Submitted(41));
    // UAV uses and the resolve's barrier: a later read-state barrier of a
    // reader is no write end either.
    assert!(!readback::writer_ends(at));
    assert_eq!(readback::take(parent), Taken::NotRecorded);
    assert_eq!(readback::write_open(parent), Some(false));
    // The writer again, its barrier not yet flushed at the promotion: the
    // write is open by the writer (`texture-readback-write-unended`).
    readback::writer_opened(parent);
    assert_eq!(readback::take(parent), Taken::NotRecorded);
    assert_eq!((readback::write_open(parent), readback::opened_by(parent)), (Some(true), Some(readback::OPENED_WRITER)));
    assert!(readback::unregister(parent));
}

/// The async compute section end (33.98 s, 34.26 s) and the first-use resolve
/// (33.98 s, 34.26 s) bring barriers only; the take at 34.33 s names the
/// Dispatch copy on the compute queue's clock, never the stale direct copy.
fn the_chain_runs_order_takes_the_group_dispatch_copy_on_compute() {
    let parent = 0x7BD0_0000usize as *mut std::ffi::c_void;
    readback::register_produced(parent, child(0x7CD0_0000)).unwrap();
    let (at, _) = readback::produced(parent).unwrap();
    readback::writer_opened(parent);
    readback::recorded(at, 0xF200, 1); // 31.86 s, direct
    readback::stamp(at, 0xF200, 1, 6708);
    assert_eq!(readback::take(parent), Taken::Submitted(6708));
    readback::recorded(at, 0xF300, 7); // 33.98 s: the group Dispatch copy, compute list
    assert!(!readback::writer_ends(at), "section end and resolve: barriers only");
    readback::stamp(at, 0xF200, 2, 6800); // a direct submission of another list
    assert_eq!(readback::take(parent), Taken::NotSubmitted, "the compute list is not submitted yet");
    readback::stamp_on(at, 0xF300, 7, 1, 902);
    assert_eq!(readback::write_open(parent), Some(false));
    assert_eq!(readback::take(parent), Taken::Compute { clock: 1, value: 902 });
    assert!(readback::unregister(parent));
}

/// A submission of the recording that holds copy N and the recording of copy
/// N + 1 on another thread: the submit value of N never names N + 1. The
/// gate would wait for the older value and read the child while the newer
/// copy is neither submitted nor complete, and count that copy as taken.
/// Two threads meet on each round; every interleaving must leave the newer
/// copy unsubmitted. (Before the entry had one state behind its lock, 862 of
/// 400 000 rounds answered the older value.)
fn a_submission_never_stamps_a_later_recording() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    const ROUNDS: u64 = 400_000;
    const LIST: usize = 0xD000;
    let parent = 0x7A00_0000usize as *mut std::ffi::c_void;
    readback::register(parent, child(0x7A80_0000)).unwrap();
    let (at, _) = readback::of(parent).unwrap();
    // Round r: the recording `2r` holds the older copy, `2r + 1` the newer.
    let round = Arc::new(AtomicU64::new(0));
    let done = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let submitter = {
        let (round, done, stop) = (round.clone(), done.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut seen = 0;
            while !stop.load(Ordering::Acquire) {
                let now = round.load(Ordering::Acquire);
                if now == seen {
                    std::hint::spin_loop();
                    continue;
                }
                seen = now;
                readback::stamp(at, LIST, 2 * now, 1000 + now);
                done.store(now, Ordering::Release);
            }
        })
    };
    let mut wrong = 0u64;
    let mut first = None;
    for r in 1..=ROUNDS {
        readback::recorded(at, LIST, 2 * r);
        round.store(r, Ordering::Release);
        readback::recorded(at, LIST, 2 * r + 1);
        while done.load(Ordering::Acquire) != r {
            std::hint::spin_loop();
        }
        let taken = readback::take(parent);
        if taken != Taken::NotSubmitted {
            wrong += 1;
            first.get_or_insert((r, taken));
        }
        // The newer recording's own submission ends the round.
        readback::stamp(at, LIST, 2 * r + 1, 5_000_000 + r);
        let _ = readback::take(parent);
    }
    stop.store(true, Ordering::Release);
    submitter.join().unwrap();
    assert!(readback::unregister(parent));
    assert_eq!(wrong, 0, "an older submission named the newer copy; first (round, take): {first:?}");
}
