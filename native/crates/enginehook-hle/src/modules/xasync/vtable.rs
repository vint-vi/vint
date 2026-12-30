use super::*;

pub static OBJECT: Object = Object::new("task queue", &VTABLE);

pub const INTERFACES: &[Interface] = &[(PROVIDER, PROVIDER, &OBJECT)];

pub(super) type This = *const Object;
pub(super) extern "system" fn m_get_status(_: This, b: *mut AsyncBlock, wait: u8) -> HRESULT {
    XAsyncGetStatus(b, wait != 0)
}
pub(super) extern "system" fn m_get_result_size(_: This, b: *mut AsyncBlock, out: *mut usize) -> HRESULT {
    XAsyncGetResultSize(b, out)
}
pub(super) extern "system" fn m_cancel(_: This, b: *mut AsyncBlock) {
    XAsyncCancel(b)
}
pub(super) extern "system" fn m_run(_: This, b: *mut AsyncBlock, work: Option<Work>) -> HRESULT {
    XAsyncRun(b, work)
}
pub(super) extern "system" fn m_begin(
    _: This,
    b: *mut AsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    name: *const u8,
    provider: Option<Provider>,
) -> HRESULT {
    XAsyncBegin(b, context, identity, name, provider)
}
pub(super) extern "system" fn m_schedule(_: This, b: *mut AsyncBlock, delay: u32) -> HRESULT {
    XAsyncSchedule(b, delay)
}
pub(super) extern "system" fn m_complete(_: This, b: *mut AsyncBlock, hr: HRESULT, size: usize) {
    XAsyncComplete(b, hr, size)
}
pub(super) extern "system" fn m_get_result(
    _: This,
    b: *mut AsyncBlock,
    identity: *const c_void,
    size: usize,
    buffer: *mut c_void,
    used: *mut usize,
) -> HRESULT {
    XAsyncGetResult(b, identity, size, buffer, used)
}
pub(super) extern "system" fn m_create(
    _: This,
    work: u32,
    completion: u32,
    out: *mut *const Queue,
) -> HRESULT {
    XTaskQueueCreate(work, completion, out)
}
pub(super) extern "system" fn m_create_composite(
    _: This,
    work: *const c_void,
    completion: *const c_void,
    out: *mut *const Queue,
) -> HRESULT {
    XTaskQueueCreateComposite(work, completion, out)
}
pub(super) extern "system" fn m_get_port(
    _: This,
    q: *const Queue,
    port: u32,
    out: *mut *const c_void,
) -> HRESULT {
    XTaskQueueGetPort(q, port, out)
}
pub(super) extern "system" fn m_duplicate(_: This, q: *const Queue, out: *mut *const Queue) -> HRESULT {
    XTaskQueueDuplicateHandle(q, out)
}
pub(super) extern "system" fn m_dispatch(_: This, q: *const Queue, port: u32, timeout: u32) -> bool {
    XTaskQueueDispatch(q, port, timeout)
}
pub(super) extern "system" fn m_close(_: This, q: *const Queue) {
    XTaskQueueCloseHandle(q)
}
pub(super) extern "system" fn m_submit(
    _: This,
    q: *const Queue,
    port: u32,
    context: *mut c_void,
    callback: Option<Callback>,
) -> HRESULT {
    XTaskQueueSubmitDelayedCallback(q, port, 0, context, callback)
}
pub(super) extern "system" fn m_submit_delayed(
    _: This,
    q: *const Queue,
    port: u32,
    delay: u32,
    context: *mut c_void,
    callback: Option<Callback>,
) -> HRESULT {
    XTaskQueueSubmitDelayedCallback(q, port, delay, context, callback)
}
pub(super) extern "system" fn m_terminate(
    _: This,
    q: *const Queue,
    wait: u8,
    context: *mut c_void,
    callback: Option<TerminatedCallback>,
) -> HRESULT {
    XTaskQueueTerminate(q, wait != 0, context, callback)
}
pub(super) extern "system" fn m_register_monitor(
    _: This,
    q: *const Queue,
    context: *mut c_void,
    callback: Option<MonitorCallback>,
    token: *mut u64,
) -> HRESULT {
    XTaskQueueRegisterMonitor(q, context, callback, token)
}
pub(super) extern "system" fn m_register_waiter(
    _: This,
    q: *const Queue,
    port: u32,
    wait_on: *mut c_void,
    context: *mut c_void,
    callback: Option<Callback>,
    token: *mut u64,
) -> HRESULT {
    XTaskQueueRegisterWaiter(q, port, wait_on, context, callback, token)
}
pub(super) extern "system" fn m_unregister_waiter(_: This, q: *const Queue, token: u64) {
    XTaskQueueUnregisterWaiter(q, token)
}
pub(super) extern "system" fn m_unregister_monitor(_: This, q: *const Queue, token: u64) {
    XTaskQueueUnregisterMonitor(q, token)
}
pub(super) extern "system" fn m_get_process_queue(_: This, out: *mut *const Queue) -> bool {
    XTaskQueueGetCurrentProcessTaskQueue(out)
}
pub(super) extern "system" fn m_set_process_queue(_: This, q: *const Queue) {
    XTaskQueueSetCurrentProcessTaskQueue(q)
}
pub(super) extern "system" fn m_check_thread(_: This) {}

thread_local! {
    static TIME_SENSITIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) extern "system" fn m_set_time_sensitive(_: This, sensitive: bool) -> HRESULT {
    TIME_SENSITIVE.with(|s| s.set(sensitive));
    S_OK
}

pub(super) extern "system" fn m_is_time_sensitive(_: This) -> bool {
    TIME_SENSITIVE.with(std::cell::Cell::get)
}

pub(super) static VTABLE: Methods<39> = with_spare([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    m_get_status as *const (),
    m_get_result_size as *const (),
    m_cancel as *const (),
    m_run as *const (),
    m_begin as *const (),
    missing::<8> as *const (),
    m_schedule as *const (),
    m_complete as *const (),
    m_get_result as *const (),
    m_create as *const (),
    m_create_composite as *const (),
    m_get_port as *const (),
    m_duplicate as *const (),
    m_dispatch as *const (),
    m_close as *const (),
    m_submit as *const (),
    m_submit_delayed as *const (),
    m_register_waiter as *const (),
    m_unregister_waiter as *const (),
    m_terminate as *const (),
    m_register_monitor as *const (),
    m_unregister_monitor as *const (),
    m_get_process_queue as *const (),
    m_set_process_queue as *const (),
    m_set_time_sensitive as *const (),
    missing::<28> as *const (),
    m_check_thread as *const (),
    m_is_time_sensitive as *const (),
]);
