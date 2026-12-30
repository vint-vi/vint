use super::*;

pub(super) static HUB: LazyLock<&'static Hub> = LazyLock::new(|| Hub::start(host()));

pub(super) type This = *const Object;
pub(super) type Out = *mut *const c_void;

pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::info!("GameInputCreate");
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { out.write(&HUB.object) };
    S_OK
}

pub(super) fn hub(this: This) -> &'static Hub {
    unsafe { &*(*this).hub }
}

pub(super) fn fail(out: Out, hr: HRESULT) -> HRESULT {
    if !out.is_null() {
        unsafe { out.write(std::ptr::null()) };
    }
    hr
}

pub(super) fn hand(out: Out, reading: Option<&Ref>) -> HRESULT {
    match reading {
        _ if out.is_null() => E_INVALIDARG,
        Some(reading) => {
            enginehook_telemetry::count!(super::INPUT_READING);
            unsafe { out.write(reading.share().cast()) };
            S_OK
        }
        None => fail(out, READING_NOT_FOUND),
    }
}

pub(super) extern "system" fn no_interface(
    _: *const c_void,
    _iid: *const c_void,
    out: Out,
) -> HRESULT {
    tracing::warn!("input QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
pub(super) extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

pub(super) extern "system" fn timestamp(_: This) -> u64 {
    now()
}

pub(super) extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    let slots = hub.slots();
    let newest = |i: usize| slots[i].history.back().filter(|r| r.kind() & kind != 0);
    let found = if device.is_null() {
        (0..DEVICES)
            .filter(|&i| slots[i].connected)
            .filter_map(newest)
            .max_by_key(|r| r.timestamp)
    } else {
        match hub.index(device) {
            None => return fail(out, E_INVALIDARG),
            Some(i) if !slots[i].connected => return fail(out, DEVICE_DISCONNECTED),
            Some(i) => newest(i),
        }
    };
    tracing::trace!(
        kind = format_args!("{kind:#x}"),
        device = ?hub.index(device),
        sequence = found.map(|r| r.sequence),
        "current reading"
    );
    hand(out, found)
}

pub(super) fn relative(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
    forward: bool,
) -> HRESULT {
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    let reference = unsafe { &*reference };
    let Some(index) = hub.index(reference.device) else {
        return fail(out, E_INVALIDARG);
    };
    if !device.is_null() && !std::ptr::eq(device, reference.device) {
        return fail(out, E_INVALIDARG);
    }
    let slots = hub.slots();
    let history = &slots[index].history;
    if history
        .front()
        .is_none_or(|oldest| reference.sequence < oldest.sequence)
    {
        return fail(out, REFERENCE_TOO_OLD);
    }
    let wanted = |r: &&Ref| r.kind() & kind != 0;
    let found = if forward {
        history
            .iter()
            .filter(|r| r.sequence > reference.sequence)
            .find(wanted)
    } else {
        history
            .iter()
            .rev()
            .filter(|r| r.sequence < reference.sequence)
            .find(wanted)
    };
    hand(out, found)
}
pub(super) extern "system" fn next_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, true)
}
pub(super) extern "system" fn previous_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, false)
}
pub(super) extern "system" fn temporal_reading(
    this: This,
    time: u64,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let slots = hub.slots();
    let history = &slots[index].history;
    hand(out, history.iter().rev().find(|r| r.timestamp <= time))
}

pub(super) static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

pub(super) fn token(out: *mut u64) -> HRESULT {
    if !out.is_null() {
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

pub(super) extern "system" fn register_reading(
    _: This,
    _device: *const c_void,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    if !out.is_null() {
        unsafe { out.write(0) };
    }
    E_NOTIMPL
}

pub(super) extern "system" fn register_device(
    this: This,
    device: *const Device,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> HRESULT {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hub = hub(this);
    let registration = Registration {
        token: NEXT_TOKEN.fetch_add(1, Ordering::Relaxed),
        device: device as usize,
        kind,
        status,
        context: context as usize,
        callback,
    };
    let mut found = Vec::new();
    {
        let mut state = hub.state();
        if enumeration != 0 && status & STATUS_CONNECTED != 0 {
            let now = now();
            let slots = hub.slots();
            found = (0..DEVICES)
                .filter(|&i| slots[i].connected && registration.matches(&hub.devices, i))
                .map(|i| registration.event(i, now, STATUS_CONNECTED, 0))
                .collect();
        }
        tracing::info!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input device callback"
        );
        state.callbacks.push(registration);
        if enumeration == ASYNC_ENUMERATION {
            state.pending.append(&mut found);
        }
    }
    if !out.is_null() {
        unsafe { out.write(registration.token) };
    }
    hub.deliver(found);
    S_OK
}
pub(super) extern "system" fn register_button(
    _: This,
    _device: *const c_void,
    _button: u32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

pub(super) extern "system" fn register_layout(
    _: This,
    _device: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

pub(super) fn forget(this: This, token: u64) {
    let mut state = hub(this).state();
    state.callbacks.retain(|r| r.token != token);
    state.pending.retain(|e| e.registration.token != token);
}
pub(super) extern "system" fn stop_callback(this: This, token: u64) {
    forget(this, token);
}
pub(super) extern "system" fn unregister_callback(this: This, token: u64, timeout: u64) -> bool {
    forget(this, token);
    let hub = hub(this);
    let me = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut state = hub.state();
    loop {
        let running = state.running.iter().filter(|r| r.0 == token);
        if running.clone().any(|r| r.1 == me) {
            return false;
        }
        if running.count() == 0 {
            return true;
        }
        state = match deadline {
            None => hub
                .returned
                .wait(state)
                .unwrap_or_else(crate::modules::gameinput::kept),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let waited = hub.returned.wait_timeout(state, left);
                waited.unwrap_or_else(crate::modules::gameinput::kept).0
            }
        };
    }
}

pub(super) extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
pub(super) extern "system" fn create_aggregate(_: This, _kind: u32, out: Out) -> HRESULT {
    tracing::warn!("aggregate input device not implemented");
    fail(out, E_NOTIMPL)
}
pub(super) extern "system" fn find_by_id(this: This, id: *const [u8; 32], out: Out) -> HRESULT {
    if id.is_null() || out.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let id = unsafe { &*id };
    match hub(this)
        .devices
        .iter()
        .find(|d| d.info.id == *id && (d.index != MOUSE || hub(this).is_connected(MOUSE)))
    {
        Some(device) => {
            unsafe { out.write((device as *const Device).cast()) };
            S_OK
        }
        None => fail(out, DEVICE_NOT_FOUND),
    }
}
pub(super) extern "system" fn find_device(_: This, _value: *const c_void, out: Out) -> HRESULT {
    fail(out, DEVICE_NOT_FOUND)
}
pub(super) extern "system" fn enable_oem_device(
    _: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> HRESULT {
    S_OK
}
pub(super) extern "system" fn set_focus_policy(_: This, _policy: u32) {}

pub(super) static INPUT: Table<30> = Table([
    no_interface as *const (),
    add_ref as *const (),
    add_ref as *const (),
    timestamp as *const (),
    current_reading as *const (),
    next_reading as *const (),
    previous_reading as *const (),
    temporal_reading as *const (),
    register_reading as *const (),
    register_device as *const (),
    register_button as *const (),
    register_layout as *const (),
    stop_callback as *const (),
    unregister_callback as *const (),
    create_dispatcher as *const (),
    create_aggregate as *const (),
    find_by_id as *const (),
    find_device as *const (),
    find_device as *const (),
    find_device as *const (),
    enable_oem_device as *const (),
    set_focus_policy as *const (),
    beyond_input::<0xb0> as *const (),
    beyond_input::<0xb8> as *const (),
    beyond_input::<0xc0> as *const (),
    beyond_input::<0xc8> as *const (),
    beyond_input::<0xd0> as *const (),
    beyond_input::<0xd8> as *const (),
    beyond_input::<0xe0> as *const (),
    beyond_input::<0xe8> as *const (),
]);
