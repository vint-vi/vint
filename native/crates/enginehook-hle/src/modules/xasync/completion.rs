use super::*;

pub fn finished(block: *mut AsyncBlock, identity: *const c_void, hr: HRESULT) -> HRESULT {
    finished_status(block, identity, hr, Vec::new())
}

pub fn finished_with(
    block: *mut AsyncBlock,
    identity: *const c_void,
    result: Result<Vec<u8>, HRESULT>,
) -> HRESULT {
    let (hr, bytes) = match result {
        Ok(bytes) => (S_OK, bytes),
        Err(hr) => (hr, Vec::new()),
    };
    finished_status(block, identity, hr, bytes)
}

pub(super) fn finished_status(
    block: *mut AsyncBlock,
    identity: *const c_void,
    hr: HRESULT,
    bytes: Vec<u8>,
) -> HRESULT {
    struct Data {
        hr: HRESULT,
        bytes: Vec<u8>,
    }

    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        let data = unsafe { &*data };
        let result = data.context.cast::<Data>();
        match op {
            OP_CLEANUP => drop(unsafe { Box::from_raw(result) }),
            OP_BEGIN => {
                let (hr, len) = unsafe {
                    let result = &*result;
                    (result.hr, result.bytes.len())
                };
                XAsyncComplete(data.block, hr, len);
            }
            OP_GET_RESULT => unsafe {
                let bytes = &(*result).bytes;
                data.buffer
                    .cast::<u8>()
                    .copy_from(bytes.as_ptr(), bytes.len());
            },
            _ => {}
        }
        S_OK
    }
    let context = Box::into_raw(Box::new(Data { hr, bytes }));
    let hr = XAsyncBegin(
        block,
        context.cast(),
        identity,
        std::ptr::null(),
        Some(provider),
    );
    if hr < 0 {
        drop(unsafe { Box::from_raw(context) });
    }
    hr
}

pub fn pending_with(
    block: *mut AsyncBlock,
    identity: *const c_void,
    work: impl FnOnce() -> Result<Vec<u8>, HRESULT> + Send + 'static,
) -> HRESULT {
    type Data = Mutex<(Option<Box<dyn FnOnce() -> Result<Vec<u8>, HRESULT> + Send>>, Vec<u8>)>;
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        let data = unsafe { &*data };
        let state = data.context.cast::<Data>();
        match op {
            OP_CLEANUP => drop(unsafe { Arc::from_raw(state) }),
            OP_BEGIN => {
                let Some(call) = call(data.block) else {
                    tracing::warn!(block = format_args!("{:p}", data.block), "async pending_with: no call registered for the block at begin, E_INVALIDARG");
                    return E_INVALIDARG;
                };
                let state = unsafe {
                    Arc::increment_strong_count(state);
                    Arc::from_raw(state)
                };
                let work = lock(&state).0.take();
                let block = data.block as usize;
                // The pool grows when a job blocks (title work may block), so a
                // job costs a queue push rather than a thread per completion.
                POOL.submit(Pooled::Job(Box::new(move || {
                    let result = work.map_or(Err(E_ABORT), |work| work());
                    let (hr, len) = match &result {
                        Ok(bytes) => (S_OK, bytes.len()),
                        Err(hr) => (*hr, 0),
                    };
                    if let Ok(bytes) = result {
                        lock(&state).1 = bytes;
                    }
                    complete_call(&call, block as *mut AsyncBlock, hr, len);
                })));
            }
            OP_GET_RESULT => unsafe {
                let state = lock(&*state);
                data.buffer
                    .cast::<u8>()
                    .copy_from(state.1.as_ptr(), state.1.len());
            },
            _ => {}
        }
        S_OK
    }
    let state: Arc<Data> = Arc::new(Mutex::new((Some(Box::new(work)), Vec::new())));
    let context = Arc::into_raw(state);
    let hr = XAsyncBegin(
        block,
        context.cast_mut().cast(),
        identity,
        std::ptr::null(),
        Some(provider),
    );
    if hr < 0 {
        drop(unsafe { Arc::from_raw(context) });
    }
    hr
}

pub fn result<T>(block: *mut AsyncBlock, identity: *const c_void, out: *mut T) -> HRESULT {
    XAsyncGetResult(
        block,
        identity,
        size_of::<T>(),
        out.cast(),
        std::ptr::null_mut(),
    )
}

pub fn bytes<T: Copy>(value: T) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts((&raw const value).cast::<u8>(), size_of::<T>()) }.to_vec()
}

pub(super) type Work = extern "system" fn(*mut AsyncBlock) -> HRESULT;

pub fn XAsyncRun(block: *mut AsyncBlock, work: Option<Work>) -> HRESULT {
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        let data = unsafe { &*data };
        match op {
            OP_BEGIN => XAsyncSchedule(data.block, 0),
            OP_DO_WORK => {
                let work = unsafe { std::mem::transmute::<*mut c_void, Work>(data.context) };
                work(data.block)
            }
            _ => S_OK,
        }
    }
    let Some(work) = work else {
        tracing::warn!(block = format_args!("{block:p}"), "XAsyncRun: no work callback, E_INVALIDARG");
        return E_INVALIDARG;
    };
    let identity = XAsyncRun as *const c_void;
    XAsyncBegin(
        block,
        work as *mut c_void,
        identity,
        std::ptr::null(),
        Some(provider),
    )
}
