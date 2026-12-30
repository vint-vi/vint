use super::*;

static STATS: LockStats = LockStats::new("test/lock");

#[test]
fn locks_like_a_mutex() {
    let m = TimedMutex::new(&STATS, 1u32);
    *m.lock().unwrap() += 1;
    assert_eq!(*m.lock().unwrap(), 2);
    assert!(m.try_lock().is_ok());
    assert_eq!(m.into_inner().unwrap(), 2);
}

#[test]
fn reads_and_writes_like_a_rwlock() {
    let l = TimedRwLock::new(&STATS, 1u32);
    *l.write().unwrap() += 1;
    let (a, b) = (l.read().unwrap(), l.read().unwrap());
    assert_eq!((*a, *b), (2, 2));
    assert!(l.try_write().is_err(), "readers hold it");
    drop((a, b));
    assert!(l.try_read().is_ok());
    assert_eq!(l.into_inner().unwrap(), 2);
}

#[cfg(not(feature = "enabled"))]
#[test]
fn off_build_keeps_nothing() {
    assert_eq!(std::mem::size_of::<LockStats>(), 0);
    assert_eq!(std::mem::size_of::<Hold>(), 0);
    assert_eq!(std::mem::size_of::<TimedMutex<u64>>(), std::mem::size_of::<Mutex<u64>>());
    assert_eq!(std::mem::size_of::<TimedRwLock<u64>>(), std::mem::size_of::<RwLock<u64>>());
}

#[cfg(feature = "enabled")]
#[test]
fn counts_acquires_and_contention() {
    static CONTENDED: LockStats = LockStats::new("test/contended");
    static M: TimedMutex<u32> = TimedMutex::new(&CONTENDED, 0);
    let guard = M.lock().unwrap();
    let other = std::thread::spawn(|| *M.lock().unwrap() += 1);
    std::thread::sleep(std::time::Duration::from_millis(20));
    drop(guard);
    other.join().unwrap();
    let row = snapshot().into_iter().find(|r| r.name == "test/contended").unwrap();
    assert_eq!(row.acquires, 2);
    assert_eq!(row.contended, 1);
    assert!(row.wait_ns > 0);
}

#[cfg(feature = "enabled")]
#[test]
fn the_longest_measured_hold_is_kept() {
    static HELD: LockStats = LockStats::new("test/held");
    static M: TimedMutex<u32> = TimedMutex::new(&HELD, 0);
    let max = || snapshot().into_iter().find(|r| r.name == "test/held").unwrap().max_hold_ns;
    *M.lock().unwrap() += 1;
    assert_eq!(max(), 0, "a hold nobody measured");
    for ms in [20, 0] {
        let _guard = M.lock().unwrap();
        let _hold = HELD.hold();
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    assert!(max() >= 19_000_000, "the longest one, not the last");
}

#[cfg(feature = "enabled")]
#[test]
fn a_read_waits_only_behind_a_writer() {
    static RW: LockStats = LockStats::new("test/rw");
    static L: TimedRwLock<u32> = TimedRwLock::new(&RW, 0);
    let reader = L.read().unwrap();
    // A second reader is not contention.
    std::thread::spawn(|| *L.read().unwrap()).join().unwrap();
    let writer = std::thread::spawn(|| *L.write().unwrap() += 1);
    std::thread::sleep(std::time::Duration::from_millis(20));
    drop(reader);
    writer.join().unwrap();
    let row = snapshot().into_iter().find(|r| r.name == "test/rw").unwrap();
    assert_eq!(row.acquires, 3);
    assert_eq!(row.contended, 1);
}

#[cfg(feature = "enabled")]
#[test]
fn acquisitions_of_every_thread_are_summed_and_stay_after_the_thread() {
    static MANY: LockStats = LockStats::new("test/many-threads");
    static M: TimedMutex<u64> = TimedMutex::new(&MANY, 0);
    static L: TimedRwLock<u64> = TimedRwLock::new(&MANY, 0);
    let acquires = || snapshot().into_iter().find(|r| r.name == "test/many-threads").map_or(0, |r| r.acquires);
    for round in 1..=3u64 {
        let before = acquires();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..1000 {
                        *M.lock().unwrap() += 1;
                        let _ = *L.read().unwrap();
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        // Threads that ended keep their counts; a later thread adds to them.
        assert_eq!(acquires(), before + 16_000);
        assert_eq!(*M.lock().unwrap(), round * 8000);
        assert_eq!(acquires(), before + 16_001);
    }
}

/// The long waits of lock kind `name` kept so far by this test's calls.
#[cfg(feature = "enabled")]
fn waits_of(name: &str) -> Vec<LongWait> {
    long_waits().0.into_iter().filter(|w| w.lock == name).collect()
}

// The one test that takes the kept waits: another would take them from it.
#[cfg(all(feature = "enabled", windows))]
#[test]
fn a_long_wait_names_the_holder_and_tells_whether_it_ran() {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};
    static SLOW: LockStats = LockStats::new("test/long-wait");
    static M: TimedMutex<u32> = TimedMutex::new(&SLOW, 0);
    static L: TimedRwLock<u32> = TimedRwLock::new(&SLOW, 0);
    let own = crate::perf::thread_id();

    // A wait under the limit is not kept.
    let guard = M.lock().unwrap();
    let other = std::thread::spawn(|| drop(M.lock().unwrap()));
    drop(guard);
    other.join().unwrap();

    // The holder works for the whole wait, then sleeps for the whole wait.
    let mut ran = Vec::new();
    for busy in [true, false] {
        let (tell, told) = channel();
        let (end, ended) = channel::<()>();
        let holder = std::thread::spawn(move || {
            let guard = M.lock().unwrap();
            tell.send(crate::perf::thread_id()).unwrap();
            let until = Instant::now() + Duration::from_millis(60);
            if busy {
                while Instant::now() < until {
                    std::hint::spin_loop();
                }
            } else {
                std::thread::sleep(Duration::from_millis(60));
            }
            drop(guard);
            // Alive until the waiter has its lock and its record.
            let _ = ended.recv();
        });
        let tid = told.recv().unwrap();
        drop(M.lock().unwrap());
        drop(end);
        holder.join().unwrap();
        let waits: Vec<_> = waits_of("test/long-wait").into_iter().filter(|w| w.wait_ns >= 20_000_000).collect();
        assert_eq!(waits.len(), 1, "{waits:?}");
        let wait = waits[0];
        assert_eq!((wait.waiter, wait.holder, wait.passed, wait.shared), (own, tid, 0, false));
        assert!(wait.wait_ns >= LONG_WAIT_NS && wait.end != 0, "{wait:?}");
        assert_eq!(wait.holder_priority, Some(0));
        ran.push(wait.holder_ran.expect("the holder's time was read"));
        let was = wait.holder_was.expect("the holder's state was read");
        if busy {
            assert!(matches!(was.state, 1 | 2 | 3 | 7), "a holder that works runs or is ready: {was:?}");
        } else {
            // A sleep is a wait for a timer object.
            assert_eq!((was.state, was.text().as_str()), (5, "waiting:object"), "{was:?}");
            assert!(wait.holder_switches.expect("read twice") >= 1, "it came back to give the lock");
        }
    }
    // Against each other, not against the wait's own ticks: a virtual
    // machine's time stamp counter is not one clock for all its processors.
    assert!(ran[0] > 4 * ran[1] && ran[0] > 1_000_000, "worked, then slept: {ran:?}");

    // A lock taken by a try names its holder too.
    let (tell, told) = channel();
    let (end, ended) = channel::<()>();
    let holder = std::thread::spawn(move || {
        let guard = M.try_lock().unwrap();
        tell.send(crate::perf::thread_id()).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        drop(guard);
        let _ = ended.recv();
        let guard = L.try_write().unwrap();
        tell.send(0).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        drop(guard);
        let _ = ended.recv();
    });
    let tid = told.recv().unwrap();
    drop(M.lock().unwrap());
    end.send(()).unwrap();
    told.recv().unwrap();
    drop(L.read().unwrap());
    drop(end);
    holder.join().unwrap();
    let waits = waits_of("test/long-wait");
    assert_eq!(waits.iter().map(|w| (w.holder, w.shared, w.passed)).collect::<Vec<_>>(), [(tid, false, 0), (tid, true, 0)]);

    // A reader behind a writer names the writer; a writer behind readers
    // knows no holder.
    let guard = L.write().unwrap();
    let reader = std::thread::spawn(|| (*L.read().unwrap(), crate::perf::thread_id()).1);
    std::thread::sleep(Duration::from_millis(20));
    drop(guard);
    let reader = reader.join().unwrap();
    let guard = L.read().unwrap();
    let writer = std::thread::spawn(|| (*L.write().unwrap() += 1, crate::perf::thread_id()).1);
    std::thread::sleep(Duration::from_millis(20));
    drop(guard);
    let writer = writer.join().unwrap();
    let waits = waits_of("test/long-wait");
    let by = |tid: u32| waits.iter().find(|w| w.waiter == tid).copied().expect("kept");
    assert_eq!((by(reader).holder, by(reader).shared, by(reader).passed), (own, true, 0));
    assert_eq!((by(writer).holder, by(writer).holder_ran, by(writer).shared), (0, None, false));
}
