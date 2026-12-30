use super::*;

#[test]
pub(super) fn terminate_ends_a_waiting_dispatch() {
    static RAN: AtomicU32 = AtomicU32::new(0);
    extern "system" fn ran(_: *mut c_void, _: bool) {
        RAN.fetch_add(1, Ordering::SeqCst);
    }
    fn dispatcher(queue: *const Queue) -> std::sync::mpsc::Receiver<()> {
        let (done, ended) = std::sync::mpsc::channel();
        let queue = queue as usize;
        std::thread::spawn(move || {
            while XTaskQueueDispatch(queue as *const Queue, WORK, INFINITE) {}
            let _ = done.send(());
        });
        ended
    }
    let run_one = |queue, total| {
        let none = std::ptr::null_mut();
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(queue, WORK, 0, none, Some(ran)),
            S_OK
        );
        for _ in 0..500 {
            if RAN.load(Ordering::SeqCst) == total {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("callback {total} did not run");
    };
    let (long, short) = (Duration::from_secs(5), Duration::from_millis(200));
    let none = std::ptr::null_mut();

    let (mut a, mut b) = (std::ptr::null(), std::ptr::null());
    assert_eq!(XTaskQueueCreate(0, 0, &mut a), S_OK);
    let (mut work, mut completion) = (std::ptr::null(), std::ptr::null());
    assert_eq!(XTaskQueueGetPort(a, WORK, &mut work), S_OK);
    assert_eq!(XTaskQueueGetPort(a, COMPLETION, &mut completion), S_OK);
    assert_eq!(XTaskQueueCreateComposite(work, completion, &mut b), S_OK);

    let ended = dispatcher(a);
    run_one(a, 1);
    assert_eq!(XTaskQueueTerminate(b, false, none, None), S_OK);
    assert!(
        ended.recv_timeout(short).is_err(),
        "ended with another queue"
    );
    run_one(a, 2);
    assert_eq!(XTaskQueueTerminate(a, false, none, None), S_OK);
    assert!(
        ended.recv_timeout(long).is_ok(),
        "still waiting on a terminated queue"
    );
    assert!(!XTaskQueueDispatch(a, WORK, INFINITE));
    XTaskQueueCloseHandle(a);
    XTaskQueueCloseHandle(b);
}

#[test]
pub(super) fn terminate_cancels_what_is_queued() {
    static TERMINATED: AtomicBool = AtomicBool::new(false);
    extern "system" fn terminated(_: *mut c_void) {
        TERMINATED.store(true, Ordering::SeqCst);
    }
    extern "system" fn note(context: *mut c_void, canceled: bool) {
        unsafe { *context.cast::<bool>() = canceled };
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
    let mut canceled = false;
    let flag = (&mut canceled as *mut bool).cast();
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, flag, Some(note)),
        S_OK
    );
    assert_eq!(
        XTaskQueueTerminate(q, true, std::ptr::null_mut(), Some(terminated)),
        S_OK
    );
    assert!(canceled && TERMINATED.load(Ordering::SeqCst));
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, flag, Some(note)),
        E_ABORT
    );
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn terminate_cancels_delayed_callbacks() {
    static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    extern "system" fn delayed(_: *mut c_void, canceled: bool) {
        lock(&EVENTS).push(if canceled { "canceled" } else { "ran" });
    }
    extern "system" fn terminated(_: *mut c_void) {
        lock(&EVENTS).push("terminated");
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
    let none = std::ptr::null_mut();
    let hr = XTaskQueueSubmitDelayedCallback(q, WORK, 50, none, Some(delayed));
    assert_eq!(hr, S_OK);
    assert_eq!(XTaskQueueTerminate(q, true, none, Some(terminated)), S_OK);
    assert_eq!(*lock(&EVENTS), ["canceled", "terminated"]);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(*lock(&EVENTS), ["canceled", "terminated"]);
    XTaskQueueCloseHandle(q);
}

pub(super) const LONG: Duration = Duration::from_secs(10);

#[test]
pub(super) fn cleanup_waits_for_work_under_way() {
    use std::sync::mpsc::{Receiver, Sender, channel};
    struct Gate {
        entered: Sender<()>,
        go: Mutex<Receiver<()>>,
        cleaned: Sender<bool>,
        worked: AtomicBool,
    }
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        let (data, gate) = unsafe { (&*data, &*(*data).context.cast::<Gate>()) };
        match op {
            OP_BEGIN => return XAsyncSchedule(data.block, 0),
            OP_DO_WORK => {
                gate.entered.send(()).unwrap();
                let _ = lock(&gate.go).recv();
                gate.worked.store(true, Ordering::SeqCst);
            }
            OP_CLEANUP => gate.cleaned.send(gate.worked.load(Ordering::SeqCst)).unwrap(),
            _ => {}
        }
        S_OK
    }
    let (entered, entered_rx) = channel();
    let (go, go_rx) = channel();
    let (cleaned, cleaned_rx) = channel();
    let gate: &'static Gate = Box::leak(Box::new(Gate {
        entered,
        go: Mutex::new(go_rx),
        cleaned,
        worked: AtomicBool::new(false),
    }));
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
    let mut block = AsyncBlock {
        queue: q,
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let context = std::ptr::from_ref(gate).cast_mut().cast();
    assert_eq!(begin(&mut block, context, provider), S_OK);
    entered_rx.recv_timeout(LONG).unwrap();
    XAsyncCancel(&mut block);
    assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);
    assert!(cleaned_rx.try_recv().is_err(), "cleaned up under DoWork");
    go.send(()).unwrap();
    assert!(cleaned_rx.recv_timeout(LONG).unwrap(), "cleaned up before DoWork returned");
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn terminate_completes_once_running_callbacks_return() {
    use std::sync::mpsc::{Receiver, Sender, channel};
    struct Hold {
        entered: Sender<()>,
        go: Mutex<Receiver<()>>,
        release: Sender<()>,
        events: Mutex<Vec<&'static str>>,
        done: Sender<()>,
    }
    fn hold(context: *mut c_void) -> &'static Hold {
        unsafe { &*context.cast::<Hold>() }
    }
    extern "system" fn holds(context: *mut c_void, _: bool) {
        let hold = hold(context);
        hold.entered.send(()).unwrap();
        let _ = lock(&hold.go).recv();
        lock(&hold.events).push("ran");
    }
    extern "system" fn releases(context: *mut c_void, canceled: bool) {
        let hold = hold(context);
        lock(&hold.events).push(if canceled { "canceled" } else { "released" });
        hold.release.send(()).unwrap();
    }
    extern "system" fn terminated(context: *mut c_void) {
        let hold = hold(context);
        lock(&hold.events).push("terminated");
        hold.done.send(()).unwrap();
    }
    for wait in [true, false] {
        let (entered, entered_rx) = channel();
        let (release, go) = channel();
        let (done, done_rx) = channel();
        let hold: &'static Hold = Box::leak(Box::new(Hold {
            entered,
            go: Mutex::new(go),
            release,
            events: Mutex::default(),
            done,
        }));
        let context = std::ptr::from_ref(hold).cast_mut().cast();
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(1, 0, &mut q), S_OK);
        let submit = |port, callback: Callback| {
            XTaskQueueSubmitDelayedCallback(q, port, 0, context, Some(callback))
        };
        assert_eq!(submit(WORK, holds), S_OK);
        entered_rx.recv_timeout(LONG).unwrap();
        assert_eq!(submit(COMPLETION, releases), S_OK);
        assert_eq!(XTaskQueueTerminate(q, wait, context, Some(terminated)), S_OK);
        if !wait {
            done_rx.recv_timeout(LONG).unwrap();
        }
        assert_eq!(*lock(&hold.events), ["canceled", "ran", "terminated"], "wait: {wait}");
        XTaskQueueCloseHandle(q);
    }
}

#[test]
pub(super) fn terminate_leaves_other_queues_on_the_port_alone() {
    extern "system" fn note(context: *mut c_void, canceled: bool) {
        unsafe { *context.cast::<u32>() = if canceled { 2 } else { 1 } };
    }
    let (mut a, mut b) = (std::ptr::null(), std::ptr::null());
    assert_eq!(XTaskQueueCreate(0, 0, &mut a), S_OK);
    let (mut work, mut completion) = (std::ptr::null(), std::ptr::null());
    assert_eq!(XTaskQueueGetPort(a, WORK, &mut work), S_OK);
    assert_eq!(XTaskQueueGetPort(a, COMPLETION, &mut completion), S_OK);
    assert_eq!(XTaskQueueCreateComposite(work, completion, &mut b), S_OK);
    let (mut of_a, mut of_b) = (0u32, 0u32);
    let (to_a, to_b) = ((&raw mut of_a).cast(), (&raw mut of_b).cast());
    assert_eq!(XTaskQueueSubmitDelayedCallback(a, WORK, 0, to_a, Some(note)), S_OK);
    assert_eq!(XTaskQueueSubmitDelayedCallback(b, WORK, 0, to_b, Some(note)), S_OK);
    assert_eq!(XTaskQueueTerminate(b, false, std::ptr::null_mut(), None), S_OK);
    assert_eq!((of_a, of_b), (0, 2));
    assert!(XTaskQueueDispatch(a, WORK, 0));
    assert_eq!(of_a, 1);
    XTaskQueueCloseHandle(a);
    XTaskQueueCloseHandle(b);
}

#[test]
pub(super) fn terminate_waiting_from_its_own_callback_returns() {
    struct Own {
        queue: usize,
        events: Mutex<Vec<&'static str>>,
        done: std::sync::mpsc::Sender<()>,
    }
    fn own(context: *mut c_void) -> &'static Own {
        unsafe { &*context.cast::<Own>() }
    }
    extern "system" fn terminates(context: *mut c_void, _: bool) {
        let own = own(context);
        let queue = own.queue as *const Queue;
        assert_eq!(XTaskQueueTerminate(queue, true, context, Some(terminated)), S_OK);
        lock(&own.events).push("returned");
    }
    extern "system" fn terminated(context: *mut c_void) {
        let own = own(context);
        lock(&own.events).push("terminated");
        own.done.send(()).unwrap();
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
    let (done, done_rx) = std::sync::mpsc::channel();
    let own: &'static Own = Box::leak(Box::new(Own {
        queue: q as usize,
        events: Mutex::default(),
        done,
    }));
    let context = std::ptr::from_ref(own).cast_mut().cast();
    assert_eq!(XTaskQueueSubmitDelayedCallback(q, WORK, 0, context, Some(terminates)), S_OK);
    done_rx.recv_timeout(LONG).expect("the termination never completed");
    let deadline = std::time::Instant::now() + LONG;
    while !lock(&own.events).contains(&"returned") {
        assert!(std::time::Instant::now() < deadline, "the terminate never returned");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(*lock(&own.events), ["terminated", "returned"]);
    XTaskQueueCloseHandle(q);
}

pub(super) fn until(done: impl Fn() -> bool) -> bool {
    (0..5000).any(|_| {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
        false
    })
}

#[test]
pub(super) fn terminating_a_composite_queue_leaves_its_ports_other_queues_alone() {
    static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    extern "system" fn first(_: *mut c_void, canceled: bool) {
        lock(&EVENTS).push(if canceled {
            "first canceled"
        } else {
            "first ran"
        });
    }
    extern "system" fn composite(_: *mut c_void, canceled: bool) {
        lock(&EVENTS).push(if canceled {
            "composite canceled"
        } else {
            "composite ran"
        });
    }
    let none = std::ptr::null_mut();
    let mut a = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut a), S_OK);
    let (mut work, mut done) = (std::ptr::null(), std::ptr::null());
    assert_eq!(XTaskQueueGetPort(a, WORK, &mut work), S_OK);
    assert_eq!(XTaskQueueGetPort(a, COMPLETION, &mut done), S_OK);
    let mut b = std::ptr::null();
    assert_eq!(XTaskQueueCreateComposite(work, done, &mut b), S_OK);
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(a, WORK, 0, none, Some(first)),
        S_OK
    );
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(b, WORK, 0, none, Some(composite)),
        S_OK
    );

    assert_eq!(XTaskQueueTerminate(b, true, none, None), S_OK);
    assert_eq!(*lock(&EVENTS), ["composite canceled"]);
    assert!(
        XTaskQueueDispatch(a, WORK, 0),
        "the other queue's callback is still queued"
    );
    assert_eq!(*lock(&EVENTS), ["composite canceled", "first ran"]);
    XTaskQueueCloseHandle(b);
    XTaskQueueCloseHandle(a);
}

#[test]
pub(super) fn the_termination_callback_waits_for_a_running_callback() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    static RELEASE: AtomicBool = AtomicBool::new(false);
    static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    extern "system" fn work(_: *mut c_void, _: bool) {
        STARTED.store(true, Ordering::SeqCst);
        until(|| RELEASE.load(Ordering::SeqCst));
        lock(&EVENTS).push("work done");
    }
    extern "system" fn terminated(_: *mut c_void) {
        lock(&EVENTS).push("terminated");
    }
    let none = std::ptr::null_mut();
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, none, Some(work)),
        S_OK
    );
    assert!(until(|| STARTED.load(Ordering::SeqCst)));

    assert_eq!(XTaskQueueTerminate(q, false, none, Some(terminated)), S_OK);
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        lock(&EVENTS).is_empty(),
        "ended before its running callback"
    );
    RELEASE.store(true, Ordering::SeqCst);
    assert!(until(|| lock(&EVENTS).len() == 2));
    assert_eq!(*lock(&EVENTS), ["work done", "terminated"]);
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn terminate_with_wait_returns_after_its_running_callback_and_its_end() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    extern "system" fn work(_: *mut c_void, _: bool) {
        STARTED.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        lock(&EVENTS).push("work done");
    }
    extern "system" fn terminated(_: *mut c_void) {
        lock(&EVENTS).push("terminated");
    }
    let none = std::ptr::null_mut();
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, none, Some(work)),
        S_OK
    );
    assert!(until(|| STARTED.load(Ordering::SeqCst)));

    assert_eq!(XTaskQueueTerminate(q, true, none, Some(terminated)), S_OK);
    assert_eq!(*lock(&EVENTS), ["work done", "terminated"]);
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn a_callback_may_terminate_its_own_queue_and_wait() {
    static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    extern "system" fn terminated(_: *mut c_void) {
        lock(&EVENTS).push("terminated");
    }
    extern "system" fn work(queue: *mut c_void, _: bool) {
        let queue = queue.cast_const().cast::<Queue>();
        let hr = XTaskQueueTerminate(queue, true, std::ptr::null_mut(), Some(terminated));
        assert_eq!(hr, S_OK);
        lock(&EVENTS).push("returned");
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
    let context = q.cast_mut().cast();
    assert_eq!(
        XTaskQueueSubmitDelayedCallback(q, WORK, 0, context, Some(work)),
        S_OK
    );
    assert!(XTaskQueueDispatch(q, WORK, 0));
    assert_eq!(*lock(&EVENTS), ["terminated", "returned"]);
    XTaskQueueCloseHandle(q);
}
