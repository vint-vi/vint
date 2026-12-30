use super::*;

pub(super) fn reading<'a>(this: *const Reading) -> &'a Reading {
    unsafe { &*this }
}
pub(super) extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    reading(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
pub(super) extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = reading(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
pub(super) extern "system" fn input_kind(this: *const Reading) -> u32 {
    reading(this).kind()
}
pub(super) extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    let reading = reading(this);
    if reading.kind() & kind != 0 {
        reading.sequence
    } else {
        0
    }
}
pub(super) extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    reading(this).timestamp
}
pub(super) extern "system" fn reading_device(this: *const Reading, out: *mut *const Device) {
    if !out.is_null() {
        unsafe { out.write(reading(this).device) };
    }
}
pub(super) extern "system" fn key_count(this: *const Reading) -> u32 {
    match &reading(this).value {
        Value::Keys(keys) => keys.len() as u32,
        _ => 0,
    }
}
pub(super) extern "system" fn key_state(
    this: *const Reading,
    count: u32,
    out: *mut KeyState,
) -> u32 {
    let Value::Keys(keys) = &reading(this).value else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let n = keys.len().min(count as usize);
    unsafe { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n) };
    n as u32
}
pub(super) extern "system" fn gamepad_state(this: *const Reading, out: *mut PadState) -> bool {
    let r = reading(this);
    match &r.value {
        Value::Pad(state) if !out.is_null() => {
            unsafe { out.write(*state) };
            PAD_DELIVERED_TS.fetch_max(r.timestamp, Ordering::Relaxed);
            true
        }
        _ => false,
    }
}
pub(super) extern "system" fn mouse_state(this: *const Reading, out: *mut MouseState) -> bool {
    if let Value::Mouse(state) = &reading(this).value
        && !out.is_null()
    {
        unsafe { out.write(*state) };
        return true;
    }
    false
}
pub(super) extern "system" fn raw_report(_: *const c_void, out: *mut *mut c_void) -> bool {
    if !out.is_null() {
        unsafe { out.write(std::ptr::null_mut()) };
    }
    false
}

pub(super) extern "system" fn nothing(_: *const c_void) -> usize {
    0
}

pub(super) static READING: Table<33> = Table([
    no_interface as *const (),
    reading_add_ref as *const (),
    reading_release as *const (),
    input_kind as *const (),
    sequence_number as *const (),
    reading_timestamp as *const (),
    reading_device as *const (),
    raw_report as *const (),
    nothing as *const (),
    nothing as *const (),
    nothing as *const (),
    nothing as *const (),
    nothing as *const (),
    nothing as *const (),
    key_count as *const (),
    key_state as *const (),
    mouse_state as *const (),
    nothing as *const (),
    nothing as *const (),
    nothing as *const (),
    nothing as *const (),
    nothing as *const (),
    gamepad_state as *const (),
    nothing as *const (),
    nothing as *const (),
    beyond_reading::<0xc8> as *const (),
    beyond_reading::<0xd0> as *const (),
    beyond_reading::<0xd8> as *const (),
    beyond_reading::<0xe0> as *const (),
    beyond_reading::<0xe8> as *const (),
    beyond_reading::<0xf0> as *const (),
    beyond_reading::<0xf8> as *const (),
    beyond_reading::<0x100> as *const (),
]);
