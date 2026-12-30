use super::*;

#[repr(C)]
pub struct AsyncBlock {
    pub queue: *const Queue,
    pub context: *mut c_void,
    pub callback: Option<CompletionRoutine>,
    pub internal: [usize; 4],
}

#[repr(C)]
pub struct ProviderData {
    pub block: *mut AsyncBlock,
    pub buffer_size: usize,
    pub buffer: *mut c_void,
    pub context: *mut c_void,
}

pub const OP_BEGIN: u32 = 0;
pub(super) const OP_DO_WORK: u32 = 1;
pub(super) const OP_GET_RESULT: u32 = 2;
pub(super) const OP_CANCEL: u32 = 3;
pub const OP_CLEANUP: u32 = 4;

/// One live async operation. `busy` is (providers running, cleanup requested):
/// the provider's `OP_CLEANUP` must run exactly once and only after the last
/// in-flight provider call returns, so cleanup is deferred while `busy.0 > 0`.
pub(super) struct Call {
    pub(super) provider: Provider,
    pub(super) context: usize,
    pub(super) identity: usize,
    /// Its completion has begun: every later one is ignored.
    pub(super) completing: AtomicBool,
    /// The result, once the block holds it too and the title may free the
    /// block or begin another call on it.
    pub(super) done: Mutex<Option<HRESULT>>,
    pub(super) finished: Condvar,
    pub(super) busy: Mutex<(usize, bool)>,
    pub(super) logged: u64,
}

impl Call {
    pub(super) fn run(
        &self,
        op: u32,
        block: *mut AsyncBlock,
        size: usize,
        buffer: *mut c_void,
    ) -> Option<HRESULT> {
        {
            let mut busy = lock(&self.busy);
            if busy.1 {
                return None;
            }
            busy.0 += 1;
        }
        let hr = self.provider(op, block, size, buffer);
        let last = {
            let mut busy = lock(&self.busy);
            busy.0 -= 1;
            busy.0 == 0 && busy.1
        };
        if last {
            self.provider(OP_CLEANUP, block, 0, std::ptr::null_mut());
        }
        Some(hr)
    }

    pub(super) fn cleanup(&self, block: *mut AsyncBlock) {
        let now = {
            let mut busy = lock(&self.busy);
            if busy.1 {
                return;
            }
            busy.1 = true;
            busy.0 == 0
        };
        if now {
            self.provider(OP_CLEANUP, block, 0, std::ptr::null_mut());
        }
    }

    pub(super) fn provider(
        &self,
        op: u32,
        block: *mut AsyncBlock,
        size: usize,
        buffer: *mut c_void,
    ) -> HRESULT {
        let data = ProviderData {
            block,
            buffer_size: size,
            buffer,
            context: self.context as *mut c_void,
        };
        (self.provider)(op, &data)
    }
}

/// Live calls by block address. Every Begin/Complete/GetStatus looks one up, from
/// the title's threads and the pool at once, so the map is split in shards by
/// block address: two blocks rarely share a lock. Blocks are at least 8-byte
/// aligned, hence the shift before the modulo.
const SHARDS: usize = 16;
pub(super) static CALLS: LazyLock<[Mutex<HashMap<usize, Arc<Call>>>; SHARDS]> =
    LazyLock::new(|| std::array::from_fn(|_| Mutex::default()));

pub(super) fn calls_of(block: *mut AsyncBlock) -> &'static Mutex<HashMap<usize, Arc<Call>>> {
    &CALLS[(block as usize >> 4) % SHARDS]
}

pub(super) fn call(block: *mut AsyncBlock) -> Option<Arc<Call>> {
    lock(calls_of(block)).get(&(block as usize)).cloned()
}

pub(super) fn pending_call(block: *mut AsyncBlock) -> Option<Arc<Call>> {
    call(block).filter(|call| !call.completing.load(Ordering::Acquire))
}

pub(super) fn words(block: *mut AsyncBlock) -> (&'static AtomicUsize, &'static AtomicUsize) {
    unsafe {
        let internal = std::ptr::addr_of_mut!((*block).internal).cast::<AtomicUsize>();
        (&*internal.add(1), &*internal.add(2))
    }
}

pub(super) fn status(block: *mut AsyncBlock) -> HRESULT {
    words(block).0.load(Ordering::Acquire) as u32 as i32
}

pub(super) fn zeroed(block: *mut AsyncBlock) -> bool {
    unsafe { std::ptr::addr_of!((*block).internal).read_volatile() == [0; 4] }
}

pub(super) fn release(block: *mut AsyncBlock) {
    let removed = lock(calls_of(block)).remove(&(block as usize));
    if let Some(call) = removed {
        call.cleanup(block);
    }
}

pub fn XAsyncBegin(
    block: *mut AsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    identity_name: *const u8,
    provider: Option<Provider>,
) -> HRESULT {
    let Some(provider) = provider else {
        tracing::warn!(block = format_args!("{block:p}"), "XAsyncBegin: no provider, E_INVALIDARG");
        return E_INVALIDARG;
    };
    if block.is_null() {
        tracing::warn!("XAsyncBegin: null block, E_INVALIDARG");
        return E_INVALIDARG;
    }
    if let Some(left) = call(block) {
        // A block may be reused only after its call finished and the title
        // zeroed it; anything else is a second Begin on a live operation.
        let over = lock(&left.done).is_some();
        if !(over && zeroed(block)) {
            tracing::warn!(block = format_args!("{block:p}"), finished = over, "XAsyncBegin: block still in use, E_INVALIDARG");
            return E_INVALIDARG;
        }
        release(block);
    }
    let (status, size) = words(block);
    status.store(E_PENDING as u32 as usize, Ordering::Release);
    size.store(0, Ordering::Release);
    let call = Arc::new(Call {
        provider,
        context: context as usize,
        identity: identity as usize,
        completing: AtomicBool::new(false),
        done: Mutex::new(None),
        finished: Condvar::new(),
        busy: Mutex::default(),
        logged: log::begun(block, identity, identity_name, provider),
    });
    lock(calls_of(block)).insert(block as usize, call.clone());
    let hr = call.run(OP_BEGIN, block, 0, std::ptr::null_mut());
    if let Some(hr) = hr.filter(|hr| *hr < 0) {
        complete_call(&call, block, hr, 0);
    }
    S_OK
}

pub fn XAsyncSchedule(block: *mut AsyncBlock, delay_ms: u32) -> HRESULT {
    struct Work {
        call: Arc<Call>,
        block: *mut AsyncBlock,
    }
    extern "system" fn work(context: *mut c_void, canceled: bool) {
        let Work { call, block } = *unsafe { Box::from_raw(context.cast::<Work>()) };
        if !pending_call(block).is_some_and(|current| Arc::ptr_eq(&call, &current)) {
            return;
        }
        let hr = if canceled {
            E_ABORT
        } else {
            match call.run(OP_DO_WORK, block, 0, std::ptr::null_mut()) {
                Some(hr) => hr,
                None => return,
            }
        };
        complete_call(&call, block, hr, 0);
    }
    if block.is_null() {
        tracing::warn!("XAsyncSchedule: null block, E_INVALIDARG");
        return E_INVALIDARG;
    }
    let Some(call) = pending_call(block) else {
        tracing::warn!(block = format_args!("{block:p}"), "XAsyncSchedule: no pending call on this block, E_INVALIDARG");
        return E_INVALIDARG;
    };
    let handle = unsafe { (*block).queue };
    let Some(queue) = queue(handle) else {
        tracing::warn!(block = format_args!("{block:p}"), "XAsyncSchedule: the block's queue is gone, E_INVALIDARG");
        return E_INVALIDARG;
    };
    let context = Box::into_raw(Box::new(Work { call, block }));
    let hr = queue.submit(WORK, delay_ms, Task::new(context.cast(), work));
    if hr < 0 {
        drop(unsafe { Box::from_raw(context) });
    }
    hr
}

pub fn XAsyncComplete(block: *mut AsyncBlock, result: HRESULT, required_size: usize) {
    if let Some(call) = call(block) {
        complete_call(&call, block, result, required_size);
    }
}

/// Finishes a call once: publishes status/size into the block, wakes waiters and
/// queues the title's completion routine. A failed or empty result also drops
/// the call (nothing to fetch); a successful one with data stays until
/// `XAsyncGetResult` collects it. The second completion of a call is ignored.
/// The block is written before a waiter returns: the title may free it then.
pub(super) fn complete_call(call: &Call, block: *mut AsyncBlock, result: HRESULT, required_size: usize) {
    extern "system" fn complete(block: *mut c_void, _canceled: bool) {
        let block = block.cast::<AsyncBlock>();
        let logged = log::routine_runs(block);
        if let Some(routine) = unsafe { (*block).callback } {
            routine(block);
        }
        log::routine_ran(logged);
    }
    if result == E_PENDING {
        return;
    }
    if call.completing.swap(true, Ordering::AcqRel) {
        return;
    }
    let (handle, routine) = unsafe { ((*block).queue, (*block).callback) };
    let over = result < 0 || required_size == 0;
    if over {
        call.cleanup(block);
    }
    {
        // Under the shard lock: who finds no call on the block finds its status.
        let mut calls = lock(calls_of(block));
        let mut done = lock(&call.done);
        if over {
            calls.remove(&(block as usize));
        }
        let (status, size) = words(block);
        size.store(required_size, Ordering::Release);
        status.store(result as u32 as usize, Ordering::Release);
        *done = Some(result);
    }
    call.finished.notify_all();
    log::completed(call.logged, block, handle, result, routine.is_some());
    if routine.is_some() {
        let task = Task::new(block.cast(), complete);
        match queue(handle) {
            Some(queue) if queue.submit(COMPLETION, 0, task.clone()) == S_OK => {}
            _ => task.run(true),
        }
    }
}

pub fn XAsyncGetStatus(block: *mut AsyncBlock, wait: bool) -> HRESULT {
    if block.is_null() {
        tracing::warn!("XAsyncGetStatus: null block, E_INVALIDARG");
        return E_INVALIDARG;
    }
    if wait && let Some(call) = call(block) {
        let mut done = lock(&call.done);
        #[cfg(test)]
        tests::resume_cleanup_if_waiting();
        loop {
            if let Some(result) = *done {
                return result;
            }
            done = call.finished.wait(done).unwrap_or_else(|e| poisoned("call done", e));
        }
    }
    status(block)
}

pub fn XAsyncGetResultSize(block: *mut AsyncBlock, out: *mut usize) -> HRESULT {
    if block.is_null() || out.is_null() {
        tracing::warn!(block_null = block.is_null(), out_null = out.is_null(), "XAsyncGetResultSize: null argument, E_INVALIDARG");
        return E_INVALIDARG;
    }
    let hr = status(block);
    if hr >= 0 {
        unsafe { out.write(words(block).1.load(Ordering::Acquire)) };
    }
    hr
}

pub fn XAsyncCancel(block: *mut AsyncBlock) {
    if let Some(call) = call(block) {
        if call.completing.load(Ordering::Acquire) {
            return;
        }
        call.run(OP_CANCEL, block, 0, std::ptr::null_mut());
        complete_call(&call, block, E_ABORT, 0);
    }
}

pub fn XAsyncGetResult(
    block: *mut AsyncBlock,
    identity: *const c_void,
    buffer_size: usize,
    buffer: *mut c_void,
    used: *mut usize,
) -> HRESULT {
    if block.is_null() {
        tracing::warn!("XAsyncGetResult: null block, E_INVALIDARG");
        return E_INVALIDARG;
    }
    let hr = status(block);
    let size = words(block).1.load(Ordering::Acquire);
    if hr < 0 || size == 0 {
        if hr >= 0 && !used.is_null() {
            unsafe { used.write(0) };
        }
        return hr;
    }
    let Some(call) = call(block) else {
        tracing::warn!(block = format_args!("{block:p}"), "XAsyncGetResult: no call on this block (already collected?), E_ILLEGAL_METHOD_CALL");
        return E_ILLEGAL_METHOD_CALL;
    };
    if call.identity != identity as usize {
        tracing::warn!(block = format_args!("{block:p}"), "XAsyncGetResult: identity differs from the one XAsyncBegin got, E_INVALIDARG");
        return E_INVALIDARG;
    }
    if buffer_size < size || buffer.is_null() {
        tracing::warn!(block = format_args!("{block:p}"), buffer_size, size, "XAsyncGetResult: buffer null or too small, E_NOT_SUFFICIENT_BUFFER");
        return E_NOT_SUFFICIENT_BUFFER;
    }
    let Some(hr) = call.run(OP_GET_RESULT, block, buffer_size, buffer) else {
        tracing::warn!(block = format_args!("{block:p}"), "XAsyncGetResult: the call was already cleaned up, E_ILLEGAL_METHOD_CALL");
        return E_ILLEGAL_METHOD_CALL;
    };
    if !used.is_null() {
        unsafe { used.write(size) };
    }
    release(block);
    hr
}
