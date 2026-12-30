use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;

static STATS: LockStats = LockStats::new("test/native");

/// A count that is wrong at once if two threads are in the section together.
#[test]
fn one_thread_at_a_time_through_lock_and_try() {
    const THREADS: u64 = 8;
    const ROUNDS: u64 = 20_000;
    let lock = Arc::new(NativeMutex::new(&STATS, (0u64, 0u64)));
    let inside = Arc::new(AtomicU64::new(0));
    let threads: Vec<_> = (0..THREADS)
        .map(|thread| {
            let (lock, inside) = (lock.clone(), inside.clone());
            std::thread::spawn(move || {
                let mut done = 0;
                while done < ROUNDS {
                    // Half the threads only try, like the upload lanes' takers.
                    let mut held = if thread % 2 == 0 {
                        lock.lock().unwrap()
                    } else {
                        match lock.try_lock() {
                            Ok(held) => held,
                            Err(_) => {
                                std::hint::spin_loop();
                                continue;
                            }
                        }
                    };
                    assert_eq!(inside.fetch_add(1, SeqCst), 0, "two threads in the section");
                    let (a, b) = *held;
                    assert_eq!(a, b);
                    held.0 = a + 1;
                    std::hint::spin_loop();
                    held.1 = b + 1;
                    inside.fetch_sub(1, SeqCst);
                    done += 1;
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let lock = Arc::into_inner(lock).unwrap();
    assert_eq!(lock.into_inner().unwrap(), (THREADS * ROUNDS, THREADS * ROUNDS));
}

#[test]
fn a_held_lock_refuses_a_try_and_takes_it_once_given_back() {
    let mut lock = NativeMutex::new(&STATS, 7);
    let held = lock.lock().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)))).join().unwrap();
    });
    drop(held);
    *lock.try_lock().unwrap() += 1;
    assert_eq!(*lock.get_mut().unwrap(), 8);
}

/// The rule the sites rely on: a panic in a section gives the lock back and
/// the next thread goes on with the value as it was left; no poison.
#[test]
fn a_panic_in_the_section_gives_the_lock_back() {
    let lock = Arc::new(NativeMutex::new(&STATS, 1));
    let other = lock.clone();
    let died = std::thread::spawn(move || {
        let mut held = other.lock().unwrap();
        *held = 2;
        panic!("in the section");
    })
    .join();
    assert!(died.is_err());
    assert_eq!(*lock.try_lock().unwrap(), 2);
    assert_eq!(*lock.lock().unwrap(), 2);
}

#[test]
fn a_wait_gives_the_lock_back_and_wakes_on_notify() {
    let pair = Arc::new((NativeMutex::new(&STATS, false), NativeCondvar::new()));
    let other = pair.clone();
    let waker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        // Taken while the waiter sleeps: the wait gave it back.
        *other.0.lock().unwrap() = true;
        other.1.notify_all();
    });
    let mut held = pair.0.lock().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while !*held {
        let left = until.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "never woken");
        held = pair.1.wait_timeout(held, left).0;
    }
    drop(held);
    waker.join().unwrap();
}

#[test]
fn a_wait_ends_at_its_time_with_the_lock_held() {
    let (lock, made) = (NativeMutex::new(&STATS, 3), NativeCondvar::new());
    let start = Instant::now();
    let mut held = lock.lock().unwrap();
    // A wait may come back early without a wake: until the time has passed.
    loop {
        let (again, timed_out) = made.wait_timeout(held, Duration::from_millis(30));
        held = again;
        if timed_out {
            break;
        }
    }
    assert!(start.elapsed() >= Duration::from_millis(29), "{:?}", start.elapsed());
    *held += 1;
    assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
    drop(held);
    assert_eq!(*lock.lock().unwrap(), 4);
}

#[cfg(windows)]
mod lending {
    use super::*;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn SetThreadAffinityMask(thread: isize, mask: usize) -> usize;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetNtVersionNumbers(major: *mut u32, minor: *mut u32, build: *mut u32);
    }

    /// The calling thread on the first processor, at `priority`.
    fn me(priority: i32) {
        // SAFETY: the pseudo handle of the calling thread.
        unsafe {
            SetThreadAffinityMask(GetCurrentThread(), 1);
            SetThreadPriority(GetCurrentThread(), priority);
        }
    }

    fn spin(time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            std::hint::spin_loop();
        }
    }

    /// How long the middle thread keeps the processor from the low holder.
    const STARVED: Duration = Duration::from_millis(300);

    /// The wait of a high thread for a lock whose low holder has 5 ms of work
    /// left and a middle thread on its processor for [`STARVED`]. `with` runs
    /// its argument inside the lock.
    fn high_waits(with: Arc<dyn Fn(&dyn Fn()) + Send + Sync>) -> Duration {
        let locked = Arc::new(AtomicBool::new(false));
        let go = Arc::new(AtomicBool::new(false));
        let low = {
            let (with, locked) = (with.clone(), locked.clone());
            std::thread::spawn(move || {
                me(-2);
                with(&|| {
                    locked.store(true, SeqCst);
                    spin(Duration::from_millis(5));
                });
            })
        };
        let middle = {
            let go = go.clone();
            std::thread::spawn(move || {
                me(0);
                while !go.load(SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                spin(STARVED);
            })
        };
        let high = std::thread::spawn(move || {
            me(2);
            while !locked.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            go.store(true, SeqCst);
            // Asleep, the processor is the middle thread's: it spins by now.
            std::thread::sleep(Duration::from_millis(20));
            let start = Instant::now();
            with(&|| {});
            start.elapsed()
        });
        let waited = high.join().unwrap();
        low.join().unwrap();
        middle.join().unwrap();
        waited
    }

    /// What the lock is for: its low holder is lent the high waiter's
    /// priority, and the standard mutex's is not. Windows 11 documents the
    /// lending; an older system is not asked.
    #[test]
    fn a_high_waiter_lifts_the_low_holder() {
        let (mut major, mut minor, mut build) = (0, 0, 0);
        // SAFETY: three live words.
        unsafe { RtlGetNtVersionNumbers(&mut major, &mut minor, &mut build) };
        let build = build & 0xFFFF;
        let native = Arc::new(NativeMutex::new(&STATS, ()));
        let ours = high_waits(Arc::new(move |f| {
            let _held = native.lock().unwrap();
            f();
        }));
        let standard = Arc::new(Mutex::new(()));
        let theirs = high_waits(Arc::new(move |f| {
            let _held = standard.lock().unwrap();
            f();
        }));
        println!("windows build {build}: behind a starved low holder, system lock {ours:?}, standard mutex {theirs:?}");
        if build < 22_000 {
            println!("NOT ASKED: lending is documented from Windows 11 (build 22000)");
            return;
        }
        assert!(ours < STARVED / 4, "the holder was not lifted: waited {ours:?} of {STARVED:?}");
    }

    fn median(mut all: Vec<u64>) -> (u64, u64) {
        all.sort_unstable();
        (all[all.len() / 2], all[all.len() * 99 / 100])
    }

    /// ns from a waiting thread's lock being given back to its holding it.
    fn handover(with: Arc<dyn Fn(&dyn Fn()) + Send + Sync>) -> (u64, u64) {
        const ROUNDS: u64 = 2_000;
        let base = Instant::now();
        let now = move || base.elapsed().as_nanos() as u64;
        // The round the waiter may ask in, the round it got, the two times.
        let (ask, got) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (given, taken) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let waiter = {
            let (with, ask, got, taken) = (with.clone(), ask.clone(), got.clone(), taken.clone());
            std::thread::spawn(move || {
                for round in 1..=ROUNDS {
                    while ask.load(SeqCst) != round {
                        std::hint::spin_loop();
                    }
                    with(&|| taken.store(now(), SeqCst));
                    got.store(round, SeqCst);
                }
            })
        };
        let mut all = Vec::new();
        for round in 1..=ROUNDS {
            with(&|| {
                ask.store(round, SeqCst);
                // Long enough for the waiter to be asleep on the lock.
                spin(Duration::from_micros(300));
                given.store(now(), SeqCst);
            });
            while got.load(SeqCst) != round {
                std::hint::spin_loop();
            }
            all.push(taken.load(SeqCst).saturating_sub(given.load(SeqCst)));
        }
        waiter.join().unwrap();
        median(all)
    }

    /// The figures of the contract: `--ignored --nocapture`, optimised.
    #[test]
    #[ignore = "bench"]
    fn bench_the_pair_and_the_handover() {
        const PAIRS: u32 = 20_000_000;
        for round in 0..3 {
            let native = NativeMutex::new(&STATS, 0u64);
            let start = Instant::now();
            for _ in 0..PAIRS {
                *std::hint::black_box(&native).lock().unwrap() += 1;
            }
            let ours = start.elapsed().as_secs_f64() * 1e9 / f64::from(PAIRS);
            let standard = Mutex::new(0u64);
            let start = Instant::now();
            for _ in 0..PAIRS {
                *std::hint::black_box(&standard).lock().unwrap() += 1;
            }
            let theirs = start.elapsed().as_secs_f64() * 1e9 / f64::from(PAIRS);
            let start = Instant::now();
            for _ in 0..PAIRS {
                if let Ok(mut held) = std::hint::black_box(&native).try_lock() {
                    *held += 1;
                }
            }
            let ours_try = start.elapsed().as_secs_f64() * 1e9 / f64::from(PAIRS);
            let start = Instant::now();
            for _ in 0..PAIRS {
                if let Ok(mut held) = std::hint::black_box(&standard).try_lock() {
                    *held += 1;
                }
            }
            let theirs_try = start.elapsed().as_secs_f64() * 1e9 / f64::from(PAIRS);
            println!("round {round}: free lock+unlock: system {ours:.1} ns, standard {theirs:.1} ns; try+unlock: system {ours_try:.1} ns, standard {theirs_try:.1} ns");

            let native = Arc::new(NativeMutex::new(&STATS, ()));
            let (ours, ours_99) = handover(Arc::new(move |f| {
                let _held = native.lock().unwrap();
                f();
            }));
            let standard = Arc::new(Mutex::new(()));
            let (theirs, theirs_99) = handover(Arc::new(move |f| {
                let _held = standard.lock().unwrap();
                f();
            }));
            println!("round {round}: handover to a sleeping waiter, median / 99th: system {ours} / {ours_99} ns, standard {theirs} / {theirs_99} ns");
        }
    }
}
