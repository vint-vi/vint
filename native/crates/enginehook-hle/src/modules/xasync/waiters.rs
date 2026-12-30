use super::*;

pub(super) static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[cfg(windows)]
pub(super) struct Waiter {
    pub(super) queue: Arc<Queue>,
    pub(super) port: u32,
    pub(super) context: usize,
    pub(super) callback: Callback,
}

#[cfg(windows)]
pub(super) static WAITERS: LazyLock<Mutex<HashMap<u64, (usize, usize)>>> = LazyLock::new(Default::default);

#[cfg(windows)]
pub(super) unsafe extern "system" fn waiter_signaled(waiter: *mut c_void, _timed_out: u8) {
    let w = unsafe { &*waiter.cast::<Waiter>() };
    let hr = w
        .queue
        .submit(w.port, 0, Task::new(w.context as *mut c_void, w.callback));
    if hr < 0 {
        tracing::warn!(
            hr = format_args!("{:#010x}", hr as u32),
            "a signaled waiter's callback was refused"
        );
    }
}

pub fn XTaskQueueRegisterWaiter(
    handle: *const Queue,
    port: u32,
    wait_on: *mut c_void,
    context: *mut c_void,
    callback: Option<Callback>,
    token: *mut u64,
) -> HRESULT {
    let (Some(queue), Some(callback)) = (queue(handle), callback) else {
        return E_INVALIDARG;
    };
    if token.is_null() || wait_on.is_null() || port > COMPLETION {
        return E_INVALIDARG;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            INFINITE, RegisterWaitForSingleObject, WT_EXECUTEONLYONCE,
        };
        let waiter = Box::into_raw(Box::new(Waiter {
            queue,
            port,
            context: context as usize,
            callback,
        }));
        let mut wait = std::ptr::null_mut();
        let ok = unsafe {
            RegisterWaitForSingleObject(
                &mut wait,
                wait_on,
                Some(waiter_signaled),
                waiter.cast(),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        };
        if ok == 0 {
            drop(unsafe { Box::from_raw(waiter) });
            return E_INVALIDARG;
        }
        let id = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        lock(&WAITERS).insert(id, (wait as usize, waiter as usize));
        unsafe { token.write(id) };
        S_OK
    }
    #[cfg(not(windows))]
    {
        let _ = (queue, context, callback);
        E_NOTIMPL
    }
}

pub fn XTaskQueueUnregisterWaiter(_handle: *const Queue, token: u64) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Threading::UnregisterWaitEx;
        let Some((wait, waiter)) = lock(&WAITERS).remove(&token) else {
            return;
        };
        unsafe {
            UnregisterWaitEx(wait as *mut c_void, INVALID_HANDLE_VALUE);
            drop(Box::from_raw(waiter as *mut Waiter));
        }
    }
    #[cfg(not(windows))]
    let _ = token;
}

pub fn XTaskQueueRegisterMonitor(
    handle: *const Queue,
    context: *mut c_void,
    callback: Option<MonitorCallback>,
    token: *mut u64,
) -> HRESULT {
    let (Some(queue), Some(callback)) = (queue(handle), callback) else {
        return E_INVALIDARG;
    };
    if token.is_null() {
        return E_INVALIDARG;
    }
    let id = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    unsafe { token.write(id) };
    queue
        .monitors
        .register(id, context as usize, callback as usize);
    S_OK
}

pub fn XTaskQueueUnregisterMonitor(handle: *const Queue, token: u64) {
    if let Some(queue) = queue(handle) {
        queue.monitors.unregister(token);
    }
}

pub fn XTaskQueueGetCurrentProcessTaskQueue(out: *mut *const Queue) -> bool {
    let found = process_queue();
    if !out.is_null() {
        unsafe { out.write(found.clone().map_or(std::ptr::null(), Arc::into_raw)) };
    }
    found.is_some()
}

pub fn XTaskQueueSetCurrentProcessTaskQueue(handle: *const Queue) {
    let new = if handle.is_null() {
        None
    } else {
        queue(handle)
    };
    *lock(&PROCESS_QUEUE) = Some(new);
}
