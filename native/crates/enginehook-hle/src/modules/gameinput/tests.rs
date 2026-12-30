mod choice;
mod classify;
mod concurrency;
mod flight;
mod goods;
mod last_used;
mod keys_file;
mod motors;
mod orders;
mod mouse;
mod offered;
mod own_keys;
mod session;
mod squeeze;
mod fishing;
mod recorded;
mod scenes;
mod theft;
mod typed;

use std::sync::Arc;

use super::*;

use crate::HleResolver;
use crate::HostPolicy;
use enginehook_loader::Provenance;
use enginehook_pe::ImportSymbol;

pub(super) fn assert_room<const N: usize>(table: &super::Table<N>, old_len: usize, reading: bool) {
    assert!(N >= old_len + 8, "{N} entries, {old_len} before");
    let spare = &table.0[old_len..old_len + 8];
    for (i, &entry) in spare.iter().enumerate() {
        assert!(!entry.is_null(), "entry {}", old_len + i);
        assert!(!spare[..i].contains(&entry), "entry {i} repeats");
        if reading {
            type Spare = extern "system" fn(*const std::ffi::c_void) -> usize;
            let spare: Spare = unsafe { std::mem::transmute(entry) };
            assert_eq!(spare(std::ptr::null()), 0);
        } else {
            type Spare = extern "system" fn(*const std::ffi::c_void) -> i32;
            let spare: Spare = unsafe { std::mem::transmute(entry) };
            assert_eq!(spare(std::ptr::null()), super::E_NOTIMPL);
        }
    }
}

#[test]
pub(super) fn the_input_table_has_room_after_its_last_method() {
    assert_room(&super::INPUT, 22, false);
}

#[test]
pub(super) fn the_device_table_has_room_after_its_last_method() {
    assert_room(&super::DEVICE, 21, false);
}

#[test]
pub(super) fn the_reading_table_has_room_after_its_last_method() {
    assert_room(&super::READING, 25, true);
}

#[derive(Default)]
pub(super) struct FakeHost {
    pub(super) mouse: Option<MouseState>,
    pub(super) pads: [Option<PadState>; PADS],
    pub(super) overlay: PadState,
    pub(super) lt_override: Option<f32>,
    pub(super) rt_override: Option<f32>,
    pub(super) seat: VehicleSeat,
    pub(super) keys: Vec<KeyState>,
    pub(super) rumble: Vec<(usize, u16, u16)>,
    /// Every write with its four motors.
    pub(super) motors: Vec<(usize, Motors)>,
    pub(super) quiet: bool,
    pub(super) battery: [Option<battery::Battery>; PADS],
    /// What each slot's pad was last handed.
    pub(super) orders: [Option<enginehook_pads::orders::Orders>; PADS],
}

pub(super) struct Fake(pub(super) Arc<Mutex<FakeHost>>);

impl Source for Fake {
    fn mouse(&mut self) -> Option<MouseState> {
        self.0.lock().unwrap().mouse
    }
    fn pad_overlay(&mut self) -> PadState {
        self.0.lock().unwrap().overlay
    }
    fn overlay(&mut self, _pads: &[Option<PadState>; PADS], _keys: &[KeyState]) -> PadOverlay {
        let h = self.0.lock().unwrap();
        PadOverlay {
            pad: h.overlay,
            lt_override: h.lt_override,
            rt_override: h.rt_override,
            seat: h.seat,
            typed: None,
        }
    }

    fn pad(&mut self, slot: usize) -> Option<PadState> {
        self.0.lock().unwrap().pads[slot]
    }
    fn keys(&mut self, out: &mut Vec<KeyState>) {
        out.extend_from_slice(&self.0.lock().unwrap().keys);
    }
    fn rumble(&mut self, slot: usize, motors: Motors) {
        let mut host = self.0.lock().unwrap();
        host.rumble.push((slot, motors.low, motors.high));
        host.motors.push((slot, motors));
    }
    fn quiet(&mut self) -> bool {
        self.0.lock().unwrap().quiet
    }
    fn battery(&mut self, slot: usize) -> Option<battery::Battery> {
        self.0.lock().unwrap().battery[slot]
    }
    fn orders(&mut self, slot: usize, orders: enginehook_pads::orders::Orders) {
        self.0.lock().unwrap().orders[slot] = Some(orders);
    }
}

pub(super) fn fake() -> (&'static Hub, Arc<Mutex<FakeHost>>) {
    fake_with(false)
}

pub(super) fn fake_with(one_pad: bool) -> (&'static Hub, Arc<Mutex<FakeHost>>) {
    let host = Arc::new(Mutex::new(FakeHost::default()));
    let hub = Hub::new(Box::new(Fake(Arc::clone(&host))), one_pad);
    hub.poll();
    (hub, host)
}

pub(super) fn key(virtual_key: u8) -> KeyState {
    KeyState {
        scan_code: letter_position(virtual_key).unwrap_or(u32::from(virtual_key) + 0x100),
        virtual_key,
        ..Default::default()
    }
}

pub(super) fn slot<F: Copy, T>(object: *const T, offset: usize) -> F {
    let f = unsafe { *(*(object as *const *const *const ())).add(offset / 8) };
    unsafe { std::mem::transmute_copy(&f) }
}

pub(super) type Log = Mutex<Vec<(usize, u32, u32)>>;

pub(super) extern "system" fn record(
    _token: u64,
    context: *mut c_void,
    device: *const Device,
    _timestamp: u64,
    current: u32,
    previous: u32,
) {
    let (log, index) = unsafe { (&*(context as *const Log), (*device).index) };
    log.lock().unwrap().push((index, current, previous));
}

pub(super) fn register(hub: &Hub, kind: u32, enumeration: u32, log: &Log) -> u64 {
    type Register = extern "system" fn(
        This,
        *const Device,
        u32,
        u32,
        u32,
        *mut c_void,
        Option<DeviceCallback>,
        *mut u64,
    ) -> HRESULT;
    let mut token = 0;
    let context = log as *const Log as *mut c_void;
    let register = slot::<Register, _>(&hub.object, 0x48);
    let hr = register(
        &hub.object,
        std::ptr::null(),
        kind,
        1,
        enumeration,
        context,
        Some(record),
        &mut token,
    );
    assert_eq!(hr, S_OK);
    assert_ne!(token, 0);
    token
}

pub(super) fn result(hr: HRESULT, out: *const c_void) -> Result<*const Reading, HRESULT> {
    if hr == S_OK {
        Ok(out.cast())
    } else {
        assert!(out.is_null());
        Err(hr)
    }
}

pub(super) fn current(hub: &Hub, kind: u32, device: usize) -> Result<*const Reading, HRESULT> {
    type Current = extern "system" fn(This, u32, *const Device, Out) -> HRESULT;
    let mut out = std::ptr::null();
    let hr =
        slot::<Current, _>(&hub.object, 0x20)(&hub.object, kind, &hub.devices[device], &mut out);
    result(hr, out)
}

pub(super) fn walk(
    hub: &Hub,
    offset: usize,
    from: *const Reading,
) -> Result<*const Reading, HRESULT> {
    type Walk = extern "system" fn(This, *const Reading, u32, *const Device, Out) -> HRESULT;
    let mut out = std::ptr::null();
    let device = reading(from).device;
    let hr =
        slot::<Walk, _>(&hub.object, offset)(&hub.object, from, GAMEPAD_KIND, device, &mut out);
    result(hr, out)
}

pub(super) fn pad(reading: *const Reading) -> PadState {
    let mut state = PadState::default();
    let get = slot::<extern "system" fn(*const Reading, *mut PadState) -> bool, _>(reading, 0xb0);
    assert!(get(reading, &mut state));
    state
}

pub(super) fn stamp(reading: *const Reading) -> (u64, u64) {
    let time = slot::<extern "system" fn(*const Reading) -> u64, _>(reading, 0x28);
    let sequence = slot::<extern "system" fn(*const Reading, u32) -> u64, _>(reading, 0x20);
    (time(reading), sequence(reading, GAMEPAD_KIND))
}

pub(super) fn release(reading: *const Reading) {
    slot::<extern "system" fn(*const Reading) -> u32, _>(reading, 0x10)(reading);
}

/// A confirm press edge (Enter, Space, pad A or Start going down) is input
/// for the stall watchdog; other keys and buttons, releases, sticks and
/// mouse samples are not.
#[test]
fn only_a_confirm_key_or_button_going_down_is_a_press() {
    let key = |vk: u8| KeyState { virtual_key: vk, ..Default::default() };
    let pad = |buttons: u32| PadState { buttons, left_x: 0.5, ..Default::default() };
    let (enter, enter_space, letter) = ([key(0x0D)], [key(0x0D), key(0x20)], [key(0x41)]);
    assert!(Sample::Keys(&enter).pressed(None));
    assert!(!Sample::Keys(&letter).pressed(None));
    assert!(!Sample::Keys(&[]).pressed(None));
    assert!(Sample::Keys(&enter_space).pressed(Some(&Value::Keys(enter.to_vec()))));
    assert!(!Sample::Keys(&enter).pressed(Some(&Value::Keys(enter_space.to_vec()))));
    let enter_letter = [key(0x0D), key(0x41)];
    assert!(!Sample::Keys(&enter_letter).pressed(Some(&Value::Keys(enter.to_vec()))));
    assert!(Sample::Pad(pad(A)).pressed(Some(&Value::Pad(pad(B)))));
    assert!(Sample::Pad(pad(MENU)).pressed(None));
    assert!(!Sample::Pad(pad(A | X)).pressed(Some(&Value::Pad(pad(A)))));
    assert!(!Sample::Pad(pad(B | VIEW)).pressed(None));
    assert!(!Sample::Pad(pad(0)).pressed(None));
    assert!(!Sample::Mouse(MouseState::default()).pressed(None));
}
