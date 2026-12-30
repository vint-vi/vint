//! The scheduler: what goes first, who runs it, and that a thread that needs an
//! answer neither sleeps on queued work nor waits behind a lower priority.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL};

use crate::pipeline::make::book::{Claim, Slots};
use super::*;

const LONG: Duration = Duration::from_secs(20);
const SOON: Class = Class::Soon { compiles: false };
const NOW_CREATE: Class = Class::Now { draw: false };
const COMPILE: Class = Class::Soon { compiles: true };

/// A scheduler of the test's own: tasks run after their poster returned.
fn own(limit: usize, workers: fn() -> usize) -> &'static Scheduler {
    Box::leak(Box::new(Scheduler::new(limit, workers)))
}

/// The answer of `key`, made by `make` when this thread leads.
fn answer(slots: &Slots<u32>, scheduler: &Scheduler, key: u128, make: impl FnOnce() -> u32) -> u32 {
    match slots.claim_with(key, scheduler) {
        Claim::Done(answer) => answer,
        Claim::Lead(lead) => {
            let answer = make();
            lead.finish(answer);
            answer
        }
    }
}

#[test]
fn the_limit_leaves_two_processors_and_the_pool_keeps_a_thread() {
    assert_eq!([1, 2, 3, 4, 8, 16].map(limit_for), [1, 1, 1, 2, 6, 14]);
    assert_eq!([1, 2, 3].map(share_of), [1, 1, 2]);
}

#[test]
fn what_someone_waits_for_goes_first_and_a_compile_leaves_a_thread() {
    // No pool thread takes anything.
    let scheduler = own(4, || 0);
    for (id, class) in [(1, COMPILE), (2, SOON), (3, NOW_CREATE), (4, COMPILE), (5, NOW_CREATE)] {
        scheduler.post(id, class, || ());
    }
    assert!(scheduler.urge(4) && scheduler.urge(4) && !scheduler.urge(9));
    scheduler.withdraw(5);
    // Only what someone waits for is withdrawn.
    scheduler.withdraw(1);
    let mut state = scheduler.lock();
    let mut order = Vec::new();
    while let Some(row) = state.next(2) {
        order.push(state.waiting[row].pop_front().expect("one waits").id);
    }
    assert_eq!(order, [4, 3, 2, 1]);
    drop(state);
    scheduler.post(6, COMPILE, || ());
    let mut state = scheduler.lock();
    state.compiling = 1;
    assert_eq!(state.next(1), None, "one compile at a time on one thread");
    assert_eq!(state.next(2), None, "and on two");
    assert_eq!(state.next(3), Some(COMPILES));
}

#[test]
fn a_quiet_compile_takes_no_place_while_someone_waits_for_one() {
    let mut state = State { held: 3, ..State::default() };
    assert!(state.free(4, true) && state.free(4, false));
    state.pressed = 1;
    assert!(!state.free(4, true) && state.free(4, false));
    state.held = 4;
    assert!(!state.free(4, false));
}

#[test]
fn a_thread_that_waits_runs_all_that_is_queued_before_it_sleeps() {
    let scheduler = own(4, || 0);
    let slots = Slots::<u32>::default();
    let Claim::Lead(lead) = slots.claim_with(7, scheduler) else { panic!("the first claim leads") };
    let (done, ran) = mpsc::channel();
    for id in 0..20u128 {
        let done = done.clone();
        scheduler.post(100 + id, NOW_CREATE, move || done.send(std::thread::current().id()).expect("the test listens"));
    }
    scheduler.post(1, SOON, || panic!("nobody waits for this one"));
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| answer(&slots, scheduler, 7, || unreachable!("another thread makes it")));
        // All twenty run while the answer is still being made, on the waiter.
        for _ in 0..20 {
            assert_eq!(ran.recv_timeout(LONG).expect("the waiter runs it"), waiter.thread().id());
        }
        lead.finish(3);
        assert_eq!(waiter.join().expect("the waiter ends"), 3);
    });
}

#[test]
fn a_thread_that_makes_an_answer_runs_nothing_else() {
    let scheduler = own(4, || 0);
    let slots = Slots::<u32>::default();
    static RAN: AtomicBool = AtomicBool::new(false);
    scheduler.post(1, NOW_CREATE, || RAN.store(true, Ordering::SeqCst));
    let lead = slots.claim_with(7, scheduler);
    assert!(!scheduler.help() && !RAN.load(Ordering::SeqCst), "what it ran could wait for its own answer");
    drop(lead);
    assert!(scheduler.help() && RAN.load(Ordering::SeqCst));
}

#[test]
fn twenty_creates_with_a_wanted_form_each_make_it_once_within_the_limit() {
    const LIMIT: usize = 4;
    static SLOTS: LazyLock<Slots<u32>> = LazyLock::new(Slots::default);
    static MADE: [AtomicUsize; 25] = [const { AtomicUsize::new(0) }; 25];
    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    static MOST: AtomicUsize = AtomicUsize::new(0);
    let scheduler = own(LIMIT, || 2);

    fn compile(scheduler: &'static Scheduler, key: usize) -> u32 {
        let _place = scheduler.place();
        MOST.fetch_max(RUNNING.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(2));
        MADE[key].fetch_add(1, Ordering::SeqCst);
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        key as u32
    }

    let (ended, all) = mpsc::channel();
    for create in 0..20usize {
        let ended = ended.clone();
        std::thread::spawn(move || {
            // Its base, shared by four creates, and the form queued beside it.
            let (form, base) = (create, 20 + create / 4);
            scheduler.post(form as u128, NOW_CREATE, move || {
                if !SLOTS.taken(form as u128) {
                    answer(&SLOTS, scheduler, form as u128, || compile(scheduler, form));
                }
            });
            answer(&SLOTS, scheduler, base as u128, || compile(scheduler, base));
            scheduler.withdraw(form as u128);
            let got = answer(&SLOTS, scheduler, form as u128, || compile(scheduler, form));
            ended.send(got == form as u32).expect("the test listens");
        });
    }
    for _ in 0..20 {
        assert!(all.recv_timeout(LONG).expect("no create waits without an end"));
    }
    assert!(MADE.iter().all(|made| made.load(Ordering::SeqCst) == 1), "each made once");
    assert!(MOST.load(Ordering::SeqCst) <= LIMIT);
    let state = scheduler.lock();
    assert!(state.waiting.iter().all(VecDeque::is_empty) && state.held == 0 && state.pressed == 0);
}

#[test]
fn a_maker_runs_at_the_priority_of_the_one_that_waits_until_it_answered() {
    // SAFETY: the calling thread's pseudo handle, here and below.
    let priority = || unsafe { GetThreadPriority(GetCurrentThread()) };
    let scheduler = own(4, || 0);
    let slots = Slots::<u32>::default();
    let (leads, led) = mpsc::channel();
    std::thread::scope(|scope| {
        let maker = scope.spawn(|| {
            // SAFETY: as above.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) }.expect("its own priority");
            let Claim::Lead(lead) = slots.claim_with(7, scheduler) else { panic!("the first claim leads") };
            leads.send(()).expect("the test listens");
            let begun = std::time::Instant::now();
            while priority() != THREAD_PRIORITY_NORMAL.0 {
                assert!(begun.elapsed() < LONG, "nobody raised it");
                std::thread::yield_now();
            }
            lead.finish(1);
            assert_eq!(priority(), THREAD_PRIORITY_LOWEST.0, "its own again");
        });
        led.recv_timeout(LONG).expect("the maker leads");
        assert_eq!(answer(&slots, scheduler, 7, || unreachable!("another thread makes it")), 1);
        maker.join().expect("the maker ends");
    });
}
