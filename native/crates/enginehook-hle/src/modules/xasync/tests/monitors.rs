use super::*;

#[test]
pub(super) fn finished_preserves_the_completion_status() {
    const S_FALSE: HRESULT = 1;
    let identity = 0x79 as *const c_void;
    let mut block = AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let unwritten = usize::MAX;
    for (hr, expected_size) in [(S_FALSE, 0), (2, 0), (S_OK, 0), (E_ABORT, unwritten)] {
        assert_eq!(finished(&mut block, identity, hr), S_OK);
        assert_eq!(XAsyncGetStatus(&mut block, false), hr);
        let mut size = unwritten;
        assert_eq!(XAsyncGetResultSize(&mut block, &mut size), hr);
        assert_eq!(size, expected_size);
        let mut used = unwritten;
        assert_eq!(
            XAsyncGetResult(&mut block, identity, 0, std::ptr::null_mut(), &mut used),
            hr
        );
        assert_eq!(used, expected_size);
    }
}

#[test]
pub(super) fn unregister_monitor_waits_for_in_flight_callbacks() {
    struct State {
        entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
        proceed: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        destroyed: AtomicBool,
        saw_destroyed: AtomicBool,
        calls: AtomicU32,
    }
    extern "system" fn monitor(context: *mut c_void, _: *const Queue, _: u32) {
        let state = unsafe { &*context.cast::<State>() };
        state.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(tx) = lock(&state.entered).take() {
            let _ = tx.send(());
        }
        if let Some(rx) = lock(&state.proceed).take() {
            let _ = rx.recv();
        }
        if state.destroyed.load(Ordering::SeqCst) {
            state.saw_destroyed.store(true, Ordering::SeqCst);
        }
    }
    extern "system" fn noop(_: *mut c_void, _: bool) {}

    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
    let (tx_entered, rx_entered) = std::sync::mpsc::channel();
    let (tx_proceed, rx_proceed) = std::sync::mpsc::channel();
    let state = Box::new(State {
        entered: Mutex::new(Some(tx_entered)),
        proceed: Mutex::new(Some(rx_proceed)),
        destroyed: AtomicBool::new(false),
        saw_destroyed: AtomicBool::new(false),
        calls: AtomicU32::new(0),
    });
    let ctx = std::ptr::from_ref(state.as_ref()).cast_mut().cast();
    let mut token = 0u64;
    assert_eq!(
        XTaskQueueRegisterMonitor(q, ctx, Some(monitor), &mut token),
        S_OK
    );
    assert_ne!(token, 0);

    let q_addr = q as usize;
    let submitter = std::thread::spawn(move || {
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(
                q_addr as *const Queue,
                WORK,
                0,
                std::ptr::null_mut(),
                Some(noop)
            ),
            S_OK
        );
    });
    rx_entered
        .recv_timeout(Duration::from_secs(5))
        .expect("monitor must enter");

    let (tx_unreg, rx_unreg) = std::sync::mpsc::channel();
    let state_addr = ctx as usize;
    let unreg = std::thread::spawn(move || {
        XTaskQueueUnregisterMonitor(q_addr as *const Queue, token);
        unsafe { &*(state_addr as *const State) }
            .destroyed
            .store(true, Ordering::SeqCst);
        let _ = tx_unreg.send(());
    });

    let returned_early = rx_unreg.recv_timeout(Duration::from_millis(50)).is_ok();
    let _ = tx_proceed.send(());
    submitter.join().unwrap();
    if !returned_early {
        rx_unreg
            .recv_timeout(Duration::from_secs(5))
            .expect("unregister must return once the in-flight callback finishes");
    }
    unreg.join().unwrap();

    assert!(
        !returned_early && !state.saw_destroyed.load(Ordering::SeqCst),
        "XTaskQueueUnregisterMonitor returned before the in-flight monitor callback finished \
         (returned_early={returned_early}, saw_destroyed={})",
        state.saw_destroyed.load(Ordering::SeqCst)
    );
    assert_eq!(state.calls.load(Ordering::SeqCst), 1);

    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, std::ptr::null_mut(), Some(noop)),
        S_OK
    );
    assert_eq!(state.calls.load(Ordering::SeqCst), 1);
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn unregister_monitor_skips_unstarted_siblings_and_handles_reentrant_self_unregister() {
    use std::sync::Barrier;

    extern "system" fn noop(_: *mut c_void, _: bool) {}

    struct SiblingState {
        m2_token: AtomicU64,
        m2_destroyed: AtomicBool,
        m2_calls: AtomicU32,
        m1_calls: AtomicU32,
        m1_token: AtomicU64,
    }
    extern "system" fn m1_cb(context: *mut c_void, queue: *const Queue, _: u32) {
        let state = unsafe { &*context.cast::<SiblingState>() };
        if state.m1_calls.fetch_add(1, Ordering::SeqCst) == 0 {
            XTaskQueueUnregisterMonitor(queue, state.m2_token.load(Ordering::SeqCst));
            state.m2_destroyed.store(true, Ordering::SeqCst);
            type Unreg = extern "system" fn(This, *const Queue, u64);
            slot::<Unreg>(0xc0)(&OBJECT, queue, state.m1_token.load(Ordering::SeqCst));
            assert_eq!(
                XTaskQueueSubmitDelayedCallback(
                    queue,
                    WORK,
                    0,
                    std::ptr::null_mut(),
                    Some(noop)
                ),
                S_OK
            );
        }
    }
    extern "system" fn m2_cb(context: *mut c_void, _: *const Queue, _: u32) {
        let state = unsafe { &*context.cast::<SiblingState>() };
        state.m2_calls.fetch_add(1, Ordering::SeqCst);
    }

    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
    let state = SiblingState {
        m2_token: AtomicU64::new(0),
        m2_destroyed: AtomicBool::new(false),
        m2_calls: AtomicU32::new(0),
        m1_calls: AtomicU32::new(0),
        m1_token: AtomicU64::new(0),
    };
    let ctx = std::ptr::from_ref(&state).cast_mut().cast();
    let (mut tok1, mut tok2) = (0u64, 0u64);
    assert_eq!(
        XTaskQueueRegisterMonitor(q, ctx, Some(m1_cb), &mut tok1),
        S_OK
    );
    assert_eq!(
        XTaskQueueRegisterMonitor(q, ctx, Some(m2_cb), &mut tok2),
        S_OK
    );
    state.m1_token.store(tok1, Ordering::SeqCst);
    state.m2_token.store(tok2, Ordering::SeqCst);

    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, std::ptr::null_mut(), Some(noop)),
        S_OK
    );
    assert_eq!(state.m1_calls.load(Ordering::SeqCst), 1);
    assert!(state.m2_destroyed.load(Ordering::SeqCst));
    assert_eq!(
        state.m2_calls.load(Ordering::SeqCst),
        0,
        "unregistered sibling monitor must not run from a stale snapshot"
    );
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, std::ptr::null_mut(), Some(noop)),
        S_OK
    );
    assert_eq!(state.m1_calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.m2_calls.load(Ordering::SeqCst), 0);
    XTaskQueueCloseHandle(q);

    struct DualState {
        token: AtomicU64,
        both_in: Barrier,
        allow_exit: Barrier,
        finished: AtomicU32,
        ext_saw_finished: AtomicU32,
    }
    extern "system" fn dual_cb(context: *mut c_void, queue: *const Queue, _: u32) {
        let s = unsafe { &*context.cast::<DualState>() };
        s.both_in.wait();
        XTaskQueueUnregisterMonitor(queue, s.token.load(Ordering::SeqCst));
        s.allow_exit.wait();
        s.finished.fetch_add(1, Ordering::SeqCst);
    }

    let mut q2 = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q2), S_OK);
    let dual = DualState {
        token: AtomicU64::new(0),
        both_in: Barrier::new(3),
        allow_exit: Barrier::new(3),
        finished: AtomicU32::new(0),
        ext_saw_finished: AtomicU32::new(0),
    };
    let dual_ctx = std::ptr::from_ref(&dual).cast_mut().cast();
    let mut tok = 0u64;
    assert_eq!(
        XTaskQueueRegisterMonitor(q2, dual_ctx, Some(dual_cb), &mut tok),
        S_OK
    );
    dual.token.store(tok, Ordering::SeqCst);

    let q2_addr = q2 as usize;
    let dual_addr = dual_ctx as usize;
    let t1 = std::thread::spawn(move || {
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(
                q2_addr as *const Queue,
                WORK,
                0,
                std::ptr::null_mut(),
                Some(noop)
            ),
            S_OK
        );
    });
    let t2 = std::thread::spawn(move || {
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(
                q2_addr as *const Queue,
                WORK,
                0,
                std::ptr::null_mut(),
                Some(noop)
            ),
            S_OK
        );
    });

    dual.both_in.wait();
    let (tx_ext, rx_ext) = std::sync::mpsc::channel();
    let ext = std::thread::spawn(move || {
        XTaskQueueUnregisterMonitor(q2_addr as *const Queue, tok);
        let s = unsafe { &*(dual_addr as *const DualState) };
        s.ext_saw_finished
            .store(s.finished.load(Ordering::SeqCst), Ordering::SeqCst);
        let _ = tx_ext.send(());
    });
    let ext_early = rx_ext.recv_timeout(Duration::from_millis(50)).is_ok();
    dual.allow_exit.wait();
    t1.join().unwrap();
    t2.join().unwrap();
    if !ext_early {
        rx_ext
            .recv_timeout(Duration::from_secs(5))
            .expect("external unregister must unblock after both callbacks return");
    }
    ext.join().unwrap();

    assert!(
        !ext_early,
        "external unregister returned while callbacks were still active"
    );
    assert_eq!(
        dual.ext_saw_finished.load(Ordering::SeqCst),
        2,
        "external unregister must observe both concurrent callbacks finished"
    );
    XTaskQueueCloseHandle(q2);
}
