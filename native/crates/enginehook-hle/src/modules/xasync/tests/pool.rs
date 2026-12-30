use super::*;

#[test]
pub(super) fn pool_callbacks_may_wait_for_each_other() {
    static SECOND: AtomicBool = AtomicBool::new(false);
    static FIRST: AtomicBool = AtomicBool::new(false);
    extern "system" fn waits(_: *mut c_void, _: bool) {
        let start = std::time::Instant::now();
        while !SECOND.load(Ordering::SeqCst) && start.elapsed().as_secs() < 5 {
            std::thread::yield_now();
        }
        FIRST.store(SECOND.load(Ordering::SeqCst), Ordering::SeqCst);
    }
    extern "system" fn releases(_: *mut c_void, _: bool) {
        SECOND.store(true, Ordering::SeqCst);
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
    let none = std::ptr::null_mut();
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, none, Some(waits)),
        S_OK
    );
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, none, Some(releases)),
        S_OK
    );
    let start = std::time::Instant::now();
    while !FIRST.load(Ordering::SeqCst) && start.elapsed().as_secs() < 10 {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(FIRST.load(Ordering::SeqCst));
    XTaskQueueCloseHandle(q);
}

pub(super) fn eventually(done: impl Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    while !done() && start.elapsed().as_secs() < 10 {
        std::thread::sleep(Duration::from_millis(1));
    }
    done()
}

#[test]
pub(super) fn idle_pool_workers_park_and_are_reused() {
    static PAUSE: Pool = Pool::new(4);
    static RAN: AtomicU32 = AtomicU32::new(0);
    let pause = || {
        Pooled::Job(Box::new(|| {
            std::thread::sleep(Duration::from_millis(20));
            RAN.fetch_add(1, Ordering::SeqCst);
        }))
    };
    for _ in 0..3 {
        PAUSE.submit(pause());
    }
    assert_eq!(lock(&PAUSE.state).workers, 3);
    assert!(eventually(|| RAN.load(Ordering::SeqCst) == 3));
    assert!(eventually(|| lock(&PAUSE.state).idle == 3));
    PAUSE.submit(pause());
    assert!(eventually(|| RAN.load(Ordering::SeqCst) == 4));
    assert_eq!(lock(&PAUSE.state).workers, 3, "a parked worker took the job");
}

#[test]
pub(super) fn a_burst_starts_no_more_workers_than_the_cap() {
    static CAPPED: Pool = Pool::new(2);
    static NOW: AtomicU32 = AtomicU32::new(0);
    static MOST: AtomicU32 = AtomicU32::new(0);
    static RAN: AtomicU32 = AtomicU32::new(0);
    for _ in 0..40 {
        CAPPED.submit(Pooled::Job(Box::new(|| {
            let now = NOW.fetch_add(1, Ordering::SeqCst) + 1;
            MOST.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(2));
            NOW.fetch_sub(1, Ordering::SeqCst);
            RAN.fetch_add(1, Ordering::SeqCst);
        })));
    }
    assert!(eventually(|| RAN.load(Ordering::SeqCst) == 40));
    assert_eq!(MOST.load(Ordering::SeqCst), 2);
}

#[test]
pub(super) fn a_stalled_pool_grows_past_its_cap() {
    static CAPPED: Pool = Pool::new(2);
    static RELEASED: AtomicBool = AtomicBool::new(false);
    static WAITED: AtomicU32 = AtomicU32::new(0);
    for _ in 0..2 {
        CAPPED.submit(Pooled::Job(Box::new(|| {
            let start = std::time::Instant::now();
            while !RELEASED.load(Ordering::SeqCst) && start.elapsed().as_secs() < 10 {
                std::thread::sleep(Duration::from_millis(1));
            }
            if RELEASED.load(Ordering::SeqCst) {
                WAITED.fetch_add(1, Ordering::SeqCst);
            }
        })));
    }
    CAPPED.submit(Pooled::Job(Box::new(|| {
        RELEASED.store(true, Ordering::SeqCst)
    })));
    assert!(eventually(|| WAITED.load(Ordering::SeqCst) == 2));
    assert!(lock(&CAPPED.state).workers > 2, "started past the cap");
}

#[test]
pub(super) fn delayed_callbacks_do_not_start_a_thread_each() {
    static THREADS: LazyLock<Mutex<std::collections::HashSet<std::thread::ThreadId>>> =
        LazyLock::new(Default::default);
    static RAN: AtomicU32 = AtomicU32::new(0);
    extern "system" fn note(_: *mut c_void, canceled: bool) {
        assert!(!canceled);
        lock(&THREADS).insert(std::thread::current().id());
        RAN.fetch_add(1, Ordering::SeqCst);
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(3, 3, &mut q), S_OK);
    let none = std::ptr::null_mut();
    for _ in 0..200 {
        let hr = XTaskQueueSubmitDelayedCallback(q, WORK, 20, none, Some(note));
        assert_eq!(hr, S_OK);
    }
    assert!(eventually(|| RAN.load(Ordering::SeqCst) == 200));
    let threads = lock(&THREADS).len();
    assert!(
        threads <= POOL.cap() + 4,
        "{threads} threads for 200 callbacks"
    );
    XTaskQueueCloseHandle(q);
}
