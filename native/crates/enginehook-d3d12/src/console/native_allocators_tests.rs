//! The sharing of native allocators, without a device.

use std::collections::VecDeque;
use std::sync::Mutex;

use super::*;

const NOTHING: [u64; QUEUE_CLOCKS] = [0; QUEUE_CLOCKS];

/// The queues with only the direct one at `value`.
fn direct(value: u64) -> [u64; QUEUE_CLOCKS] {
    std::array::from_fn(|clock| if clock == 0 { value } else { 0 })
}

/// One short list recorded and submitted on the direct queue at `value`.
fn list(shares: &Shares, value: u64, completed: u64) -> (usize, Lease) {
    let (index, lease) = shares.lease(|| direct(completed)).unwrap();
    shares.closed(index, 1, 0);
    shares.submitted(index, 0, value);
    (index, lease)
}

fn made(shares: &Shares) -> u32 {
    shares.made.load(Ordering::Relaxed)
}

#[test]
fn lists_one_after_another_share_until_the_allocator_is_full() {
    let shares = Shares::default();
    let seen: Vec<_> = (1..=u64::from(LISTS) + 1).map(|value| list(&shares, value, 0)).collect();
    assert_eq!(seen[0], (0, Lease::Make));
    assert!(seen[1..LISTS as usize].iter().all(|s| *s == (0, Lease::Share)));
    assert_eq!(seen[LISTS as usize], (1, Lease::Make), "full: not before its reset");
}

#[test]
fn a_reset_waits_for_the_last_list_on_it() {
    let shares = Shares::default();
    let last = u64::from(LISTS);
    (1..=last).for_each(|value| _ = list(&shares, value, 0));
    let (index, lease) = shares.lease(|| direct(last - 1)).unwrap();
    assert_eq!((index, lease), (1, Lease::Make), "one list may still run");
    assert_eq!(shares.lease(|| direct(last)).unwrap(), (0, Lease::Reset));
}

/// Compute lists of one allocator go to four queues with clocks of their own.
#[test]
fn a_reset_waits_for_every_queue() {
    let shares = Shares::default();
    for clock in [1, 3] {
        let (index, _) = shares.lease(|| NOTHING).unwrap();
        shares.closed(index, 1, 0);
        shares.submitted(index, clock, 7);
    }
    let (index, _) = shares.lease(|| NOTHING).unwrap();
    shares.closed(index, LISTS, 0);
    shares.submitted(index, 1, 1);
    let at = |one, three| [0, one, 0, three, 0];
    for completed in [at(7, 6), at(6, 6)] {
        assert_eq!(shares.lease(|| completed).unwrap().1, Lease::Make);
    }
    assert_eq!(shares.lease(|| at(7, 7)).unwrap(), (0, Lease::Reset));
}

#[test]
fn many_draws_fill_an_allocator_too() {
    let shares = Shares::default();
    let (index, _) = shares.lease(|| NOTHING).unwrap();
    shares.closed(index, 1, WORK);
    shares.submitted(index, 0, 1);
    assert_eq!(list(&shares, 2, 0).1, Lease::Make);
}

/// The card stops completing: the lists go on filling the usual number, and
/// no more are made. A frame list's allocator takes none of them.
#[test]
fn a_card_far_behind_makes_no_more_than_the_usual_number() {
    let shares = Shares::default();
    let (index, _) = shares.lease(|| NOTHING).unwrap();
    shares.keep(index);
    shares.closed(index, LISTS, 0);
    let lists = 20 * u64::from(USUAL * LISTS);
    (1..=lists).for_each(|value| assert_ne!(list(&shares, value, 0).0, index));
    assert_eq!(made(&shares), USUAL);
    let filled = shares.slots.iter().map(|s| s.lists.load(Ordering::Relaxed)).max().unwrap();
    assert!(filled <= 24 * LISTS, "spread evenly: {filled}");
    assert_eq!(list(&shares, lists + 1, lists).1, Lease::Reset, "and all are reset once it caught up");
}

/// A list closed and not submitted yet, whatever the queues completed: the
/// title submits it later. The sealed frame lists stay like this for good.
#[test]
fn a_closed_list_not_submitted_yet_is_never_reset_under() {
    let shares = Shares::default();
    let (index, _) = shares.lease(|| NOTHING).unwrap();
    shares.closed(index, LISTS, 0);
    assert_eq!(shares.lease(|| [u64::MAX; QUEUE_CLOCKS]).unwrap(), (1, Lease::Make));
    shares.given_up(index);
    assert_eq!(shares.lease(|| NOTHING).unwrap(), (0, Lease::Reset), "recorded again or dropped instead");
}

#[test]
fn two_open_lists_never_share() {
    let shares = Shares::default();
    let [a, b, c] = [(); 3].map(|()| shares.lease(|| NOTHING).unwrap().0);
    assert!(a != b && a != c && b != c);
}

#[test]
fn a_list_cut_into_parts_counts_each_part() {
    let shares = Shares::default();
    let (index, _) = shares.lease(|| NOTHING).unwrap();
    shares.closed(index, LISTS + 3, 0);
    shares.submitted(index, 0, 1);
    assert_eq!(list(&shares, 2, 0).1, Lease::Make);
}

#[test]
fn the_bound_stops_by_name() {
    let shares = Shares::default();
    for _ in 0..MOST {
        shares.lease(|| NOTHING).unwrap();
    }
    assert_eq!(shares.lease(|| NOTHING).unwrap_err(), BOUND);
}

/// The measured load: 195 lists a frame in 48 submissions, the card a frame
/// and a half behind, 14 lists open at once.
#[test]
fn the_title_s_steady_load_needs_few() {
    let shares = Shares::default();
    let mut open = VecDeque::new();
    for i in 0..195 * 200u64 {
        let (submission, behind) = (i / 4 + 1, 72);
        open.push_back(shares.lease(|| direct(submission.saturating_sub(behind))).unwrap().0);
        if open.len() == 14 {
            let index = open.pop_front().unwrap();
            shares.closed(index, 1, 0);
            shares.submitted(index, 0, submission);
        }
    }
    assert!(made(&shares) <= 60, "{} made", made(&shares));
}

/// Threads record, submit and complete at random. A slot is open on one
/// thread at a time and is reset only when no list on it is in flight.
#[test]
fn threads_never_share_an_open_slot_nor_reset_one_in_flight() {
    let shares = Shares::default();
    let open: Vec<AtomicU32> = (0..MOST).map(|_| AtomicU32::new(0)).collect();
    let running: Vec<AtomicU32> = (0..MOST).map(|_| AtomicU32::new(0)).collect();
    let (issued, completed) = (AtomicU64::new(0), AtomicU64::new(0));
    let card: Mutex<VecDeque<(u64, usize)>> = Mutex::new(VecDeque::new());
    std::thread::scope(|scope| {
        for t in 0..8u64 {
            let (shares, open, running, card, issued, completed) = (&shares, &open, &running, &card, &issued, &completed);
            scope.spawn(move || {
                let mut state = 0x9E37_79B9_7F4A_7C15 ^ (t + 1);
                let mut rand = move |n: u64| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state % n
                };
                for _ in 0..20_000 {
                    let (index, lease) = shares.lease(|| direct(completed.load(Ordering::SeqCst))).unwrap();
                    assert_eq!(open[index].fetch_add(1, Ordering::SeqCst), 0, "two open lists");
                    if lease == Lease::Reset {
                        assert_eq!(running[index].load(Ordering::SeqCst), 0, "reset with lists in flight");
                    }
                    running[index].fetch_add(1, Ordering::SeqCst);
                    open[index].fetch_sub(1, Ordering::SeqCst);
                    shares.closed(index, 1 + rand(2) as u32, 0);
                    if rand(16) == 0 {
                        running[index].fetch_sub(1, Ordering::SeqCst);
                        shares.given_up(index);
                        continue;
                    }
                    let mut card = card.lock().unwrap();
                    let value = issued.fetch_add(1, Ordering::SeqCst) + 1;
                    card.push_back((value, index));
                    shares.submitted(index, 0, value);
                    if card.len() > 60 {
                        let (value, index) = card.pop_front().unwrap();
                        running[index].fetch_sub(1, Ordering::SeqCst);
                        completed.store(value, Ordering::SeqCst);
                    }
                }
            });
        }
    });
    shares.completed[0].store(u64::MAX, Ordering::Relaxed);
    assert!((0..made(&shares) as usize).all(|index| shares.finished(index)), "every recording ended");
    let count = |bits: &Bits| bits.0.iter().map(|w| w.load(Ordering::Relaxed).count_ones()).sum::<u32>();
    assert_eq!(count(&shares.open) + count(&shares.full), made(&shares), "every slot came back");
}

/// Ignored micro-benchmark: what one list costs, with 40 full slots in flight
/// ahead of the one it finds.
#[test]
#[ignore = "benchmark"]
fn bench_lease() {
    let shares = Shares::default();
    let ahead = 40 * u64::from(LISTS);
    let start = std::time::Instant::now();
    for value in 1..=1_000_000u64 {
        std::hint::black_box(list(&shares, value, value.saturating_sub(ahead)));
    }
    eprintln!("native_allocators: {:.1} ns a list, {} made", start.elapsed().as_nanos() as f64 / 1e6, made(&shares));
}
