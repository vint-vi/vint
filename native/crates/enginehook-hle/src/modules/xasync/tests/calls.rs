use super::*;

pub(super) static COMPLETED: AtomicU32 = AtomicU32::new(0);
pub(super) extern "system" fn completed(_: *mut AsyncBlock) {
    COMPLETED.fetch_add(1, Ordering::SeqCst);
}

#[test]
pub(super) fn a_new_block_where_a_result_was_left_begins_a_call() {
    static CLEANED: AtomicU32 = AtomicU32::new(0);
    extern "system" fn left(op: u32, data: *const ProviderData) -> HRESULT {
        match op {
            OP_BEGIN => XAsyncComplete(unsafe { (*data).block }, S_OK, 1),
            OP_CLEANUP => drop(CLEANED.fetch_add(1, Ordering::SeqCst)),
            _ => {}
        }
        S_OK
    }
    extern "system" fn idle(_: u32, _: *const ProviderData) -> HRESULT {
        S_OK
    }
    let fresh = || AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let (none, identity) = (std::ptr::null_mut(), 0x1e as *const c_void);
    let begin = |block: &mut AsyncBlock, provider: Provider| {
        XAsyncBegin(block, none, identity, std::ptr::null(), Some(provider))
    };

    let mut block = fresh();
    assert_eq!(begin(&mut block, left), S_OK);
    assert_eq!(XAsyncGetStatus(&mut block, false), S_OK);
    assert_eq!(begin(&mut block, left), E_INVALIDARG);
    assert_eq!(CLEANED.load(Ordering::SeqCst), 0);

    block = fresh();
    assert_eq!(finished_with(&mut block, identity, Ok(vec![9])), S_OK);
    assert_eq!(CLEANED.load(Ordering::SeqCst), 1, "the call left behind");
    let mut value = 0u8;
    assert_eq!(result(&mut block, identity, &mut value), S_OK);
    assert_eq!(value, 9);
    assert!(call(&mut block).is_none());

    let mut block = fresh();
    assert_eq!(begin(&mut block, idle), S_OK);
    block = fresh();
    assert_eq!(begin(&mut block, left), E_INVALIDARG);
    XAsyncComplete(&mut block, E_ABORT, 0);
    assert!(call(&mut block).is_none());
}

#[test]
pub(super) fn async_calls_complete_and_return_results() {
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(1, 0, &mut q), S_OK);
    let mut block = AsyncBlock {
        queue: q,
        context: std::ptr::null_mut(),
        callback: Some(completed),
        internal: [0; 4],
    };
    let identity = 0x1d as *const c_void;
    assert_eq!(
        XAsyncBegin(
            &mut block,
            42 as *mut c_void,
            identity,
            std::ptr::null(),
            Some(provider)
        ),
        S_OK
    );
    assert_eq!(XAsyncGetStatus(&mut block, true), S_OK);
    let mut size = 0;
    assert_eq!(XAsyncGetResultSize(&mut block, &mut size), S_OK);
    assert_eq!(size, 8);
    assert_eq!(COMPLETED.load(Ordering::SeqCst), 0, "completion is manual");
    assert!(XTaskQueueDispatch(q, COMPLETION, INFINITE));
    assert_eq!(COMPLETED.load(Ordering::SeqCst), 1);

    let mut value = 0u64;
    let mut small = 0u32;
    let out = (&mut small as *mut u32).cast();
    assert_eq!(
        XAsyncGetResult(&mut block, identity, 4, out, std::ptr::null_mut()),
        E_NOT_SUFFICIENT_BUFFER
    );
    let out = (&mut value as *mut u64).cast();
    let mut used = 0;
    assert_eq!(
        XAsyncGetResult(&mut block, identity, 8, out, &mut used),
        S_OK
    );
    assert_eq!((value, used), (42, 8));
    assert!(call(&mut block).is_none(), "the call ends with its result");
    XTaskQueueCloseHandle(q);
}

#[derive(Default)]
pub(super) struct Reuse {
    pub(super) completions: AtomicU32,
    pub(super) next_begun: AtomicBool,
    pub(super) next_worked: AtomicBool,
}

pub(super) fn reused_block(queue: *const Queue, reuse: &Reuse) -> AsyncBlock {
    AsyncBlock {
        queue,
        context: std::ptr::from_ref(reuse).cast_mut().cast(),
        callback: Some(begin_next),
        internal: [0; 4],
    }
}

pub(super) fn begin(block: *mut AsyncBlock, context: *mut c_void, provider: Provider) -> HRESULT {
    let none = std::ptr::null();
    XAsyncBegin(block, context, none, none.cast(), Some(provider))
}

pub(super) extern "system" fn begin_next(block: *mut AsyncBlock) {
    let context = unsafe { (*block).context };
    let reuse = unsafe { &*context.cast::<Reuse>() };
    if reuse.completions.fetch_add(1, Ordering::SeqCst) == 0 {
        let hr = begin(block, context, next_call);
        reuse.next_begun.store(hr == S_OK, Ordering::SeqCst);
    }
}

pub(super) extern "system" fn next_call(op: u32, data: *const ProviderData) -> HRESULT {
    let reuse = unsafe { &*(*data).context.cast::<Reuse>() };
    if op == OP_DO_WORK {
        reuse.next_worked.store(true, Ordering::SeqCst);
        return E_PENDING;
    }
    S_OK
}

pub(super) extern "system" fn ends_itself(op: u32, data: *const ProviderData) -> HRESULT {
    let block = unsafe { (*data).block };
    match op {
        OP_DO_WORK => XAsyncComplete(block, S_OK, 0),
        OP_CANCEL => XAsyncComplete(block, E_ABORT, 0),
        _ => {}
    }
    S_OK
}

#[test]
pub(super) fn a_finished_calls_work_result_leaves_the_next_call_alone() {
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
    let reuse = Reuse::default();
    let mut block = reused_block(q, &reuse);
    assert_eq!(begin(&mut block, std::ptr::null_mut(), ends_itself), S_OK);
    assert_eq!(XAsyncSchedule(&mut block, 0), S_OK);
    assert!(XTaskQueueDispatch(q, WORK, 0));
    assert!(reuse.next_begun.load(Ordering::SeqCst));
    assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
    assert_eq!(reuse.completions.load(Ordering::SeqCst), 1);

    XAsyncCancel(&mut block);
    assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);
    XTaskQueueCloseHandle(q);
}

#[cfg(windows)]
#[test]
pub(super) fn a_signaled_waiter_submits_its_callback() {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
    static RAN: AtomicUsize = AtomicUsize::new(0);
    extern "system" fn ran(context: *mut c_void, canceled: bool) {
        assert!(!canceled);
        RAN.fetch_add(context as usize, Ordering::SeqCst);
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
    let (event, other) = unsafe {
        (
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()),
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()),
        )
    };
    let (mut token, mut gone) = (0, 0);
    let (one, hundred) = (
        std::ptr::without_provenance_mut(1),
        std::ptr::without_provenance_mut(100),
    );
    assert_eq!(
        XTaskQueueRegisterWaiter(q, WORK, event, one, Some(ran), &mut token),
        S_OK
    );
    assert_eq!(
        XTaskQueueRegisterWaiter(q, WORK, other, hundred, Some(ran), &mut gone),
        S_OK
    );
    assert_ne!(token, gone);
    XTaskQueueUnregisterWaiter(q, gone);
    unsafe {
        SetEvent(event);
        SetEvent(other);
    }
    assert!(XTaskQueueDispatch(q, WORK, 5000));
    assert_eq!(RAN.load(Ordering::SeqCst), 1);
    unsafe { SetEvent(event) };
    assert!(!XTaskQueueDispatch(q, WORK, 50));
    assert_eq!(RAN.load(Ordering::SeqCst), 1);
    XTaskQueueUnregisterWaiter(q, token);
    let mut none = 0;
    assert_eq!(
        XTaskQueueRegisterWaiter(
            q,
            WORK,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            Some(ran),
            &mut none
        ),
        E_INVALIDARG
    );
    unsafe {
        CloseHandle(event);
        CloseHandle(other);
    }
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn a_canceled_call_leaves_the_next_call_alone() {
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
    let reuse = Reuse::default();
    let mut block = reused_block(q, &reuse);
    assert_eq!(begin(&mut block, std::ptr::null_mut(), ends_itself), S_OK);
    assert_eq!(XAsyncSchedule(&mut block, 0), S_OK);
    XAsyncCancel(&mut block);
    assert!(reuse.next_begun.load(Ordering::SeqCst));
    assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
    assert!(XTaskQueueDispatch(q, WORK, 0));
    assert!(!reuse.next_worked.load(Ordering::SeqCst));
    assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
    assert_eq!(reuse.completions.load(Ordering::SeqCst), 1);

    XAsyncCancel(&mut block);
    assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn a_nonnegative_completion_still_returns_its_payload() {
    const S_FALSE: HRESULT = 1;
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        let data = unsafe { &*data };
        match op {
            OP_BEGIN => XAsyncSchedule(data.block, 0),
            OP_DO_WORK => {
                XAsyncComplete(data.block, S_FALSE, 8);
                S_OK
            }
            OP_GET_RESULT => {
                unsafe { data.buffer.cast::<u64>().write(0x1234) };
                S_OK
            }
            _ => S_OK,
        }
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
    let mut block = AsyncBlock {
        queue: q,
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let identity = 0x77 as *const c_void;
    assert_eq!(
        XAsyncBegin(&mut block, std::ptr::null_mut(), identity, std::ptr::null(), Some(provider)),
        S_OK
    );
    assert!(XTaskQueueDispatch(q, WORK, 0));
    assert_eq!(XAsyncGetStatus(&mut block, false), S_FALSE);
    let mut size = 0;
    assert_eq!(XAsyncGetResultSize(&mut block, &mut size), S_FALSE);
    assert_eq!(size, 8);
    let mut value = 0u64;
    let mut used = 0;
    assert_eq!(
        XAsyncGetResult(&mut block, identity, 8, (&mut value as *mut u64).cast(), &mut used),
        S_OK
    );
    assert_eq!((value, used), (0x1234, 8));
    assert!(call(&raw mut block).is_none(), "the call ends with its result");
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn canceling_a_completed_call_leaves_it_alone() {
    static CANCELS: AtomicU32 = AtomicU32::new(0);
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        let data = unsafe { &*data };
        match op {
            OP_BEGIN => {
                XAsyncComplete(data.block, S_OK, 1);
                S_OK
            }
            OP_CANCEL => {
                CANCELS.fetch_add(1, Ordering::SeqCst);
                S_OK
            }
            OP_GET_RESULT => {
                unsafe { data.buffer.cast::<u8>().write(0x5a) };
                S_OK
            }
            _ => S_OK,
        }
    }
    let mut q = std::ptr::null();
    assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
    let mut block = AsyncBlock {
        queue: q,
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let identity = 0x78 as *const c_void;
    assert_eq!(
        XAsyncBegin(
            &mut block,
            std::ptr::null_mut(),
            identity,
            std::ptr::null(),
            Some(provider),
        ),
        S_OK
    );
    assert_eq!(XAsyncGetStatus(&mut block, false), S_OK);
    XAsyncCancel(&mut block);
    assert_eq!(CANCELS.load(Ordering::SeqCst), 0);
    assert_eq!(XAsyncGetStatus(&mut block, false), S_OK);
    let mut byte = 0u8;
    let mut used = 0;
    assert_eq!(
        XAsyncGetResult(
            &mut block,
            identity,
            1,
            (&mut byte as *mut u8).cast(),
            &mut used,
        ),
        S_OK
    );
    assert_eq!((byte, used), (0x5a, 1));
    XTaskQueueCloseHandle(q);
}

#[test]
pub(super) fn a_canceled_pending_call_cannot_complete_the_next_call_on_its_block() {
    extern "system" fn idle(_: u32, _: *const ProviderData) -> HRESULT {
        S_OK
    }
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let mut block = AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let first = 0x91 as *const c_void;
    assert_eq!(
        pending_with(&mut block, first, move || {
            let _ = gate.recv();
            Ok(vec![1, 2])
        }),
        S_OK
    );
    XAsyncCancel(&mut block);
    assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);

    block.internal = [0; 4];
    let second = 0x92 as *const c_void;
    assert_eq!(
        XAsyncBegin(
            &mut block,
            std::ptr::null_mut(),
            second,
            std::ptr::null(),
            Some(idle)
        ),
        S_OK
    );
    assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);

    assert!(release.send(()).is_ok());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        XAsyncGetStatus(&mut block, false),
        E_PENDING,
        "the second call is still pending"
    );
    XAsyncComplete(&mut block, S_OK, 0);
}

#[test]
pub(super) fn a_pending_call_hands_out_what_its_work_returns() {
    let mut block = AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let identity = 0x93 as *const c_void;
    assert_eq!(
        pending_with(&mut block, identity, || Ok(vec![7, 8, 9])),
        S_OK
    );
    assert_eq!(XAsyncGetStatus(&mut block, true), S_OK);
    let mut size = 0;
    assert_eq!(XAsyncGetResultSize(&mut block, &mut size), S_OK);
    assert_eq!(size, 3);
    let mut out = [0u8; 3];
    assert_eq!(
        XAsyncGetResult(
            &mut block,
            identity,
            out.len(),
            out.as_mut_ptr().cast(),
            std::ptr::null_mut()
        ),
        S_OK
    );
    assert_eq!(out, [7, 8, 9]);
}

thread_local! {
    static RESUME_CLEANUP: std::cell::Cell<Option<Arc<std::sync::Barrier>>> =
        const { std::cell::Cell::new(None) };
}

pub(in crate::modules::xasync) fn resume_cleanup_if_waiting() {
    if let Some(resume) = RESUME_CLEANUP.take() {
        resume.wait();
    }
}

#[test]
pub(super) fn status_waits_for_cleanup_to_publish_the_result() {
    use std::sync::Barrier;

    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        if op == OP_CLEANUP {
            let gate = unsafe { &*(*data).context.cast::<Barrier>() };
            gate.wait();
            gate.wait();
        }
        S_OK
    }

    let gate = Arc::new(Barrier::new(2));
    let context = Arc::as_ptr(&gate).cast_mut().cast();
    let mut block = AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    assert_eq!(begin(&raw mut block, context, provider), S_OK);
    let address = (&raw mut block) as usize;
    let (poll, waited) = std::thread::scope(|scope| {
        scope.spawn(move || XAsyncComplete(address as *mut AsyncBlock, E_ABORT, 0));
        gate.wait();
        let poll = XAsyncGetStatus(address as *mut AsyncBlock, false);
        RESUME_CLEANUP.set(Some(gate.clone()));
        let result = XAsyncGetStatus(address as *mut AsyncBlock, true);
        // The block holds the result when the waiter returns: the title may
        // read it, or free the block, at once.
        assert_eq!(XAsyncGetStatus(address as *mut AsyncBlock, false), result);
        resume_cleanup_if_waiting();
        (poll, result)
    });
    assert_eq!(poll, E_PENDING);
    assert_eq!(waited, E_ABORT);
}

#[test]
pub(super) fn a_block_is_in_use_until_its_cleanup_is_over() {
    use std::sync::Barrier;
    static CLEANUPS: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn first(op: u32, data: *const ProviderData) -> HRESULT {
        if op == OP_CLEANUP && CLEANUPS.fetch_add(1, Ordering::SeqCst) == 0 {
            let gate = unsafe { &*(*data).context.cast::<Barrier>() };
            gate.wait();
            gate.wait();
        }
        S_OK
    }
    extern "system" fn second(_: u32, _: *const ProviderData) -> HRESULT {
        S_OK
    }

    let gate = Arc::new(Barrier::new(2));
    let context = Arc::as_ptr(&gate).cast_mut().cast();
    let mut block = AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    assert_eq!(begin(&raw mut block, context, first), S_OK);
    let address = (&raw mut block) as usize;
    std::thread::scope(|scope| {
        scope.spawn(move || XAsyncComplete(address as *mut AsyncBlock, E_ABORT, 0));
        gate.wait();
        assert_eq!(XAsyncGetStatus(address as *mut AsyncBlock, false), E_PENDING);
        assert_eq!(begin(address as *mut AsyncBlock, std::ptr::null_mut(), second), E_INVALIDARG);
        XAsyncComplete(address as *mut AsyncBlock, S_OK, 0);
        assert_eq!(XAsyncGetStatus(address as *mut AsyncBlock, false), E_PENDING, "one completion counts");
        gate.wait();
        assert_eq!(XAsyncGetStatus(address as *mut AsyncBlock, true), E_ABORT);
    });
    unsafe { (*(address as *mut AsyncBlock)).internal = [0; 4] };
    assert_eq!(begin(address as *mut AsyncBlock, std::ptr::null_mut(), second), S_OK);
    assert_eq!(CLEANUPS.load(Ordering::SeqCst), 1, "the first call is cleaned up once");
    assert_eq!(XAsyncGetStatus(&raw mut block, false), E_PENDING, "the new call is still in flight");
    assert!(call(&raw mut block).is_some(), "and still filed");
    XAsyncComplete(&raw mut block, E_ABORT, 0);
    assert!(call(&raw mut block).is_none());
}

#[test]
pub(super) fn run_returns_the_work_result() {
    extern "system" fn work(_: *mut AsyncBlock) -> HRESULT {
        E_ABORT
    }
    let mut block = AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    assert_eq!(
        slot::<extern "system" fn(This, *mut AsyncBlock, Option<Work>) -> HRESULT>(0x30)(
            &OBJECT,
            &mut block,
            Some(work)
        ),
        S_OK
    );
    assert_eq!(XAsyncGetStatus(&mut block, true), E_ABORT);
}
