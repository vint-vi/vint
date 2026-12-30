//! The status slot word: one exchange on (pending, generation, landed),
//! the proof beside it.

use enginehook_contract::plan::LoadLane;

use super::*;

/// The proof of a texture load at `value`.
fn at(value: u64) -> Proof {
    Proof::load(LoadLane::Textures, value)
}

/// Producers that passed `value` on every queue.
fn passed(value: u64) -> impl Fn(&Proof) -> bool {
    move |proof| Proof { copy: value, direct: value, loads: [value; LoadLane::COUNT] }.covers(proof)
}

fn never() {
    panic!("this poll must not complete the slot");
}

#[test]
fn a_slot_is_complete_until_enqueued_and_pending_until_its_wave() {
    let slot = SlotWord::new();
    assert_eq!(slot.state(), State::Complete);
    assert!(slot.poll(passed(0), never));
    slot.enqueue();
    assert_eq!(slot.state(), State::Unlanded);
    assert!(!slot.poll(passed(u64::MAX), never), "not landed: the probe alone never completes it");
    slot.complete();
    assert_eq!(slot.state(), State::Complete);
    assert!(slot.poll(passed(0), never));
}

#[test]
fn a_landed_slot_completes_once_at_its_proof() {
    let slot = SlotWord::new();
    slot.enqueue();
    slot.complete_after(at(7));
    assert_eq!(slot.state(), State::Landed(at(7)));
    assert!(!slot.poll(passed(6), never));
    let mut noted = 0;
    assert!(slot.poll(passed(7), || noted += 1));
    assert!(slot.poll(passed(0), || noted += 1), "complete stays complete");
    assert_eq!(noted, 1, "one poll completed it");
}

#[test]
fn a_poller_that_decided_before_a_re_enqueue_completes_nothing() {
    let slot = SlotWord::new();
    slot.enqueue();
    slot.complete_after(at(7));
    // Poller A read the word and saw proof 7 reached.
    let seen = slot.word();
    // Poller B completes the slot; the title enqueues it again.
    assert!(slot.poll(passed(7), || ()));
    slot.enqueue();
    // A's exchange: the generation moved, the new request stays pending.
    assert!(!slot.finish(seen, never));
    assert_eq!(slot.state(), State::Unlanded);
    // Even when the new wave waits for the very same proof, A's word is
    // not the slot's: the generation differs.
    slot.complete_after(at(7));
    assert!(!slot.finish(seen, never));
    assert_eq!(slot.state(), State::Landed(at(7)));
    assert!(slot.poll(passed(7), || ()));
}

#[test]
fn a_poller_between_an_old_proof_and_the_pending_store_has_no_gap_to_hit() {
    // The interleaving a slot of two flags allowed: the poller took the proof,
    // the enqueue then marked the slot pending, the poller wrote complete.
    // With one word the enqueue is one store: before it the poller's
    // exchange succeeds on the old request, after it the exchange fails.
    let slot = SlotWord::new();
    slot.enqueue();
    slot.complete_after(at(3));
    let seen = slot.word();
    slot.enqueue();
    assert!(!slot.finish(seen, never));
    assert_eq!(slot.state(), State::Unlanded);
}

#[test]
fn a_wave_proof_on_a_slot_not_pending_changes_nothing() {
    let slot = SlotWord::new();
    slot.complete_after(at(9));
    assert_eq!(slot.state(), State::Complete);
    slot.enqueue();
    assert_eq!(slot.state(), State::Unlanded, "nothing left behind by the earlier call");
}

/// The proof of an earlier request stays beside the word: only the landed bit
/// makes a poller ask it, and the wave replaces it whole.
#[test]
fn the_proof_of_an_earlier_request_is_never_read_for_a_new_one() {
    let slot = SlotWord::new();
    slot.enqueue();
    slot.complete_after(at(9).and(Proof::copy(4)));
    assert!(slot.poll(passed(9), || ()));
    slot.enqueue();
    assert!(!slot.poll(|_| panic!("not landed: nothing to ask"), never));
    slot.complete_after(at(2));
    assert_eq!(slot.state(), State::Landed(at(2)), "neither the older load nor the copy");
}

#[test]
fn the_generation_wraps_without_touching_the_other_fields() {
    let slot = SlotWord::new();
    for _ in 0..0x1_0001 {
        slot.enqueue();
        slot.complete_after(at(5));
        assert_eq!(slot.state(), State::Landed(at(5)));
        assert!(slot.poll(passed(5), || ()));
        assert_eq!(slot.state(), State::Complete);
    }
}

#[test]
fn racing_pollers_and_enqueues_never_complete_an_unlanded_request() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    // `landed` is the generation count whose wave has run; a poll may answer
    // complete only when no enqueue is ahead of its wave.
    let slot = Arc::new(SlotWord::new());
    let enqueued = Arc::new(AtomicU64::new(0));
    let landed = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let pollers: Vec<_> = (0..3)
        .map(|_| {
            let (slot, enqueued, landed, stop) = (slot.clone(), enqueued.clone(), landed.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let before = landed.load(Ordering::Acquire);
                    let complete = slot.poll(passed(u64::MAX), || ());
                    // Complete means: every enqueue issued before the poll
                    // began had its wave by the time the poll ended.
                    if complete {
                        assert!(landed.load(Ordering::Acquire) >= before);
                        assert!(enqueued.load(Ordering::Acquire) >= before);
                    }
                }
            })
        })
        .collect();
    for _ in 0..20_000 {
        // Title thread: enqueue; the slot must read pending until the wave.
        slot.enqueue();
        enqueued.fetch_add(1, Ordering::AcqRel);
        assert_eq!(slot.state(), State::Unlanded, "a poller completed a request that has not landed");
        landed.fetch_add(1, Ordering::AcqRel);
        slot.complete_after(at(1));
        while slot.state() != State::Complete {
            std::hint::spin_loop();
        }
    }
    stop.store(true, Ordering::Release);
    for p in pollers {
        p.join().unwrap();
    }
}
