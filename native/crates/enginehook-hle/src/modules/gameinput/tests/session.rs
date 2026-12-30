// VINT, 2026-12-30. Keep merged keyboard and mouse coverage separate from pad-only isolation.
use super::*;

#[test]
fn ordinal_one_resolves_to_create() {
    let r = HleResolver::new(HostPolicy::none());
    assert_eq!(
        r.classify("GameInput.dll", &ImportSymbol::Ordinal(1)),
        Some(Provenance::Hle)
    );
    assert_eq!(r.classify("GameInput.dll", &ImportSymbol::Ordinal(2)), None);
}

#[test]
fn mouse_readings_connect_and_disconnect_in_both_pad_modes() {
    for one_pad in [false, true] {
        let (hub, host) = fake_with(one_pad);
        let log = Log::default();
        register(hub, MOUSE_KIND, 2, &log);
        assert!(log.lock().unwrap().is_empty());
        let sample = MouseState {
            position_x: 30,
            position_y: -12,
            buttons: 1,
            ..Default::default()
        };
        host.lock().unwrap().mouse = Some(sample);
        hub.poll();
        let r = current(hub, MOUSE_KIND, MOUSE).unwrap();
        let mut got = MouseState::default();
        let get = slot::<extern "system" fn(*const Reading, *mut MouseState) -> bool, _>(r, 0x80);
        assert!(get(r, &mut got));
        assert_eq!(got, sample);
        assert!(!get(r, std::ptr::null_mut()));
        release(r);
        host.lock().unwrap().mouse = None;
        hub.poll();
        assert_eq!(current(hub, MOUSE_KIND, MOUSE), Err(DEVICE_DISCONNECTED));
        assert_eq!(
            *log.lock().unwrap(),
            [(MOUSE, STATUS_CONNECTED, 0), (MOUSE, 0, STATUS_CONNECTED)]
        );
    }
}

#[test]
fn mouse_motion_turns_the_right_stick() {
    let config = LookConfig {
        on: true,
        sens: 0.1,
        floor: 0.25,
        invert_y: false,
    };
    let mut look = MouseLook::default();
    let at = |x, y, buttons| {
        Some(MouseState {
            position_x: x,
            position_y: y,
            buttons,
            ..Default::default()
        })
    };
    assert_eq!(look.pad(at(100, 100, 0), &config), PadState::default());
    let p = look.pad(at(120, 90, 0b01), &config);
    assert!(p.right_x > 0.25 && p.right_y > 0.25, "{p:?}");
    assert_eq!((p.right_trigger, p.left_trigger), (1.0, 0.0));
    for _ in 0..20 {
        look.pad(at(120, 90, 0), &config);
    }
    let p = look.pad(at(120, 90, 0b10), &config);
    assert_eq!((p.right_x, p.right_y, p.left_trigger), (0.0, 0.0, 1.0));
    assert_eq!(look.pad(None, &config), PadState::default());
    assert_eq!(look.pad(at(500, 500, 0), &config), PadState::default());
    let off = LookConfig {
        on: false,
        ..config
    };
    assert_eq!(
        MouseLook::default().pad(at(0, 0, 1), &off),
        PadState::default()
    );
}

#[test]
fn mouse_motion_and_buttons_are_suppressed_while_settings_menu_is_open() {
    let mut mouse = MouseState::default();
    let active = apply_mouse_sample(&mut mouse, (12, -5), 0b11, false);
    assert_eq!(
        active,
        MouseState {
            position_x: 12,
            position_y: -5,
            buttons: 0b11,
            ..Default::default()
        }
    );

    let paused = apply_mouse_sample(&mut mouse, (40, 25), 0b01, true);
    assert_eq!(
        paused,
        MouseState {
            position_x: 12,
            position_y: -5,
            buttons: 0,
            ..Default::default()
        }
    );

    let resumed = apply_mouse_sample(&mut mouse, (3, 4), 0b10, false);
    assert_eq!(
        resumed,
        MouseState {
            position_x: 15,
            position_y: -1,
            buttons: 0b10,
            ..Default::default()
        }
    );
}

#[test]
fn pads_connect_report_and_disconnect() {
    let (hub, host) = fake();
    let log = Log::default();
    register(hub, GAMEPAD_KIND, 2, &log);
    assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

    host.lock().unwrap().pads[1] = Some(PadState {
        buttons: A,
        left_x: 0.5,
        ..Default::default()
    });
    hub.poll();
    assert_eq!(
        log.lock().unwrap()[1..],
        [(1, STATUS_CONNECTED, 0), (FALLBACK, 0, STATUS_CONNECTED)]
    );

    let first = current(hub, GAMEPAD_KIND, 1).unwrap();
    assert_eq!(pad(first).buttons, A);
    assert_eq!(pad(first).left_x, 0.5);
    hub.poll();
    let again = current(hub, GAMEPAD_KIND, 1).unwrap();
    assert_eq!(again, first);
    release(again);

    std::thread::sleep(Duration::from_millis(2));
    host.lock().unwrap().pads[1].as_mut().unwrap().buttons = B;
    hub.poll();
    let second = current(hub, GAMEPAD_KIND, 1).unwrap();
    assert_eq!(pad(second).buttons, B);
    let (t1, s1) = stamp(first);
    let (t2, s2) = stamp(second);
    assert!(t2 > t1 && s2 == s1 + 1);
    assert!(t2 <= now());

    assert_eq!(walk(hub, 0x30, second), Ok(first));
    assert_eq!(walk(hub, 0x28, first), Ok(second));
    assert_eq!(walk(hub, 0x28, second), Err(READING_NOT_FOUND));
    assert_eq!(walk(hub, 0x30, first), Err(READING_NOT_FOUND));
    for r in [first, first, second, second] {
        release(r);
    }

    host.lock().unwrap().pads[1] = None;
    hub.poll();
    assert_eq!(
        log.lock().unwrap()[3..],
        [(1, 0, STATUS_CONNECTED), (FALLBACK, STATUS_CONNECTED, 0)]
    );
    assert_eq!(current(hub, GAMEPAD_KIND, 1), Err(DEVICE_DISCONNECTED));
    let rest = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
    assert_eq!(pad(rest), PadState::default());
    release(rest);
}

#[test]
fn an_all_zero_pad_is_not_a_device_the_title_can_use() {
    let (hub, host) = fake();
    let log = Log::default();
    register(hub, GAMEPAD_KIND, 2, &log);
    assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

    host.lock().unwrap().pads[0] = Some(PadState::default());
    hub.poll();
    assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

    host.lock().unwrap().pads[0] = Some(PadState {
        buttons: A,
        ..Default::default()
    });
    hub.poll();
    assert_eq!(
        log.lock().unwrap()[1..],
        [(0, STATUS_CONNECTED, 0), (FALLBACK, 0, STATUS_CONNECTED)]
    );

    host.lock().unwrap().pads[0] = Some(PadState::default());
    hub.poll();
    assert_eq!(log.lock().unwrap().len(), 3);

    host.lock().unwrap().pads[0] = None;
    hub.poll();
    assert_eq!(
        log.lock().unwrap()[3..],
        [(0, 0, STATUS_CONNECTED), (FALLBACK, STATUS_CONNECTED, 0)]
    );
}

#[cfg(windows)]
#[test]
fn controller_prompts_unless_mouse_and_keyboard_is_on() {
    use super::{Controls, pads_only_for};
    assert!(
        pads_only_for(Controls::Auto, false),
        "AUTO with MOUSE AND KEYBOARD off"
    );
    assert!(
        !pads_only_for(Controls::Auto, true),
        "AUTO with MOUSE AND KEYBOARD on"
    );
    for mnk in [false, true] {
        assert!(pads_only_for(Controls::Gamepad, mnk));
        assert!(pads_only_for(Controls::DualSense, mnk));
        assert!(!pads_only_for(Controls::Keyboard, mnk));
    }
}

#[test]
fn controller_only_rejects_keys_mouse_and_emulation_but_preserves_the_pad() {
    for one_pad in [false, true] {
        let (hub, _) = fake_with(one_pad);
        let hardware = PadState { buttons: A, left_x: -0.5, ..Default::default() };
        let mut mouse = MouseState::default();
        let pretend = PadState { buttons: B, left_y: 1.0, ..Default::default() };
        for connected in [false, true] {
            let sample = apply_mouse_sample(&mut mouse, (100, -80), 0b11, false);
            let overlay = PadOverlay {
                pad: pretend,
                typed: connected.then_some(pretend),
                lt_override: Some(1.0),
                rt_override: Some(1.0),
                ..Default::default()
            };
            let routing = InputRouting { one_pad, pads_only: true, menu_open: false, scripted: false };
            let pads = [connected.then_some(hardware), None, None, None];
            hub.publish(routing, pads, &[key(b'W'), key(0x0d)], Some(sample), overlay);
            assert_eq!(current(hub, MOUSE_KIND, MOUSE), Err(DEVICE_DISCONNECTED));
            assert_eq!(current(hub, KEYBOARD_KIND, KEYBOARD), Err(DEVICE_DISCONNECTED));
            let slot = if one_pad || !connected { FALLBACK } else { 0 };
            let reading = current(hub, GAMEPAD_KIND, slot).unwrap();
            assert_eq!(pad(reading), if connected { hardware } else { PadState::default() });
            release(reading);
        }
    }
}

#[test]
fn settings_menu_hides_keyboard_fallback_and_emulated_pads_even_in_merged_mode() {
    for one_pad in [false, true] {
        for pads_only in [false, true] {
            let (hub, _) = fake_with(one_pad);
            let routing = InputRouting { one_pad, pads_only, menu_open: true, scripted: false };
            // A resting device first appears to the game after real input.
            let active = PadState { buttons: B, ..Default::default() };
            hub.publish(
                InputRouting { one_pad, pads_only, menu_open: false, scripted: false },
                [Some(active), None, None, None],
                &[],
                None,
                PadOverlay::default(),
            );
            let pads = [Some(PadState::default()), None, None, None];
            let pretend = PadState { buttons: A | MENU, left_y: 1.0, ..Default::default() };
            let overlay = PadOverlay {
                pad: pretend,
                typed: Some(pretend),
                rt_override: Some(1.0),
                ..Default::default()
            };
            let click = MouseState { buttons: 1, position_x: 30, ..Default::default() };
            hub.publish(routing, pads, &[key(b'W'), key(0x0d)], Some(click), overlay);
            assert_eq!(hub.is_connected(MOUSE), !pads_only);
            if !pads_only {
                let r = current(hub, MOUSE_KIND, MOUSE).unwrap();
                let mut got = MouseState::default();
                let get = slot::<extern "system" fn(*const Reading, *mut MouseState) -> bool, _>(r, 0x80);
                assert!(get(r, &mut got));
                assert_eq!(got, MouseState { buttons: 0, ..click });
                release(r);
            }
            let slot = if one_pad { FALLBACK } else { 0 };
            let reading = current(hub, GAMEPAD_KIND, slot).unwrap();
            assert_eq!(pad(reading), PadState::default());
            release(reading);
            assert_eq!(hub.is_connected(KEYBOARD), !pads_only);
        }
    }
}

#[test]
fn captured_mouse_drives_the_pad_when_keyboard_and_mouse_are_enabled() {
    let (hub, _) = fake_with(true);
    let mut raw_mouse = MouseState::default();
    let poll = |sample, menu_open, pads, one_pad| {
        let routing = InputRouting {
            one_pad,
            pads_only: false,
            menu_open,
            scripted: false,
        };
        hub.publish(routing, pads, &[key(b'W')], sample, PadOverlay::default());
        assert_eq!(hub.is_connected(MOUSE), sample.is_some());
        assert!(hub.is_connected(KEYBOARD));
        let slot = if one_pad { FALLBACK } else { 0 };
        let reading = current(hub, GAMEPAD_KIND, slot).unwrap();
        let state = pad(reading);
        release(reading);
        state
    };

    let no_pads = [None; PADS];
    let neutral_look = |pad: PadState| {
        assert_eq!(
            (
                pad.right_x,
                pad.right_y,
                pad.left_trigger,
                pad.right_trigger
            ),
            (0.0, 0.0, 0.0, 0.0)
        );
    };
    neutral_look(poll(None, false, no_pads, true));
    neutral_look(poll(Some(raw_mouse), false, no_pads, true));

    let physical_pad = PadState {
        buttons: A,
        left_x: -0.5,
        ..Default::default()
    };
    let physical = Some(physical_pad);
    let pads = std::array::from_fn(|slot| if slot == 0 { physical } else { None });
    let moved = apply_mouse_sample(&mut raw_mouse, (12, -8), 0b01, false);
    let pad = poll(Some(moved), false, pads, true);
    assert!(pad.right_x > 0.25 && pad.right_y > 0.25, "{pad:?}");
    assert_eq!(
        (pad.buttons, pad.left_x, pad.left_y, pad.right_trigger),
        (A, -0.5, 1.0, 1.0)
    );

    let menu = apply_mouse_sample(&mut raw_mouse, (1000, 1000), 0b11, true);
    assert_eq!(
        (menu.position_x, menu.position_y),
        (moved.position_x, moved.position_y)
    );
    neutral_look(poll(Some(menu), true, no_pads, true));
    neutral_look(poll(Some(menu), false, no_pads, true));
    let resumed = apply_mouse_sample(&mut raw_mouse, (-12, 8), 0b10, false);
    let pad = poll(Some(resumed), false, no_pads, true);
    assert!(pad.right_x < -0.25 && pad.right_y < -0.25, "{pad:?}");
    assert_eq!(pad.left_trigger, 1.0);

    neutral_look(poll(None, false, no_pads, true));
    let reacquired = apply_mouse_sample(&mut raw_mouse, (1000, 1000), 0, false);
    neutral_look(poll(Some(reacquired), false, no_pads, true));

    let moved = apply_mouse_sample(&mut raw_mouse, (12, -8), 0b11, false);
    assert_eq!(poll(Some(moved), false, pads, false), physical_pad);
    assert_eq!(
        current(hub, GAMEPAD_KIND, FALLBACK),
        Err(DEVICE_DISCONNECTED)
    );
}

#[test]
fn keys_feed_the_keyboard_and_the_stand_in_pad() {
    let (hub, host) = fake();
    let log = Log::default();
    register(hub, KEYBOARD_KIND, 2, &log);
    assert_eq!(*log.lock().unwrap(), [(KEYBOARD, STATUS_CONNECTED, 0)]);

    let keys = vec![key(b'W'), key(0x0D), key(b'L'), key(b'C')];
    host.lock().unwrap().keys = keys.clone();
    hub.poll();
    let r = current(hub, KEYBOARD_KIND, KEYBOARD).unwrap();
    let count = slot::<extern "system" fn(*const Reading) -> u32, _>(r, 0x70);
    let state = slot::<extern "system" fn(*const Reading, u32, *mut KeyState) -> u32, _>(r, 0x78);
    assert_eq!(count(r), 4);
    let mut got = [KeyState::default(); 8];
    assert_eq!(state(r, 8, got.as_mut_ptr()), 4);
    assert_eq!(got[..4], keys[..]);
    release(r);

    let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
    assert_eq!(
        pad(r),
        PadState {
            buttons: A,
            left_y: 1.0,
            right_x: 1.0,
            right_trigger: 1.0,
            ..Default::default()
        }
    );
    release(r);
    assert_eq!(current(hub, GAMEPAD_KIND, KEYBOARD), Err(READING_NOT_FOUND));
}

#[test]
fn a_reading_callback_registration_is_refused_like_the_platform_does() {
    let (hub, _host) = fake();
    type Register = extern "system" fn(
        This,
        *const c_void,
        u32,
        f32,
        *mut c_void,
        *const c_void,
        *mut u64,
    ) -> HRESULT;
    let register = slot::<Register, _>(&hub.object, 0x40);
    let mut token = 0xdead_beef_u64;
    assert_eq!(
        register(
            &hub.object,
            std::ptr::null(),
            0,
            0.0,
            std::ptr::null_mut(),
            std::ptr::null(),
            &mut token
        ),
        E_NOTIMPL
    );
    assert_eq!(token, 0, "the token is cleared");
}

#[test]
fn the_stand_in_pad_reads_letters_by_their_place() {
    let at = |scan_code, virtual_key| KeyState {
        scan_code,
        virtual_key,
        ..Default::default()
    };
    let pad = fallback(&[at(0x11, b'Z'), at(0x1E, b'Q')]);
    assert_eq!((pad.left_x, pad.left_y, pad.left_trigger), (-1.0, 1.0, 0.0));
    let pad = fallback(&[at(0x2C, b'W'), at(0x10, b'A')]);
    assert_eq!((pad.left_x, pad.left_y, pad.left_trigger), (0.0, 0.0, 1.0));
    assert_eq!(pad.buttons, LEFT_SHOULDER);
    assert_eq!(fallback(&[at(0x27, b'S')]), PadState::default());
    assert_eq!(fallback(&[at(0x1C, 0x0D)]).buttons, A);
}

#[test]
fn a_host_pad_feeds_the_one_pad_which_never_goes() {
    let (hub, host) = fake_with(true);
    let log = Log::default();
    register(hub, GAMEPAD_KIND, 2, &log);
    assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);
    let pad = |hub: &Hub| match &hub.slots()[FALLBACK].history.back().unwrap().value {
        Value::Pad(p) => *p,
        _ => unreachable!(),
    };
    host.lock().unwrap().keys = vec![key(b'D')];
    hub.poll();
    assert_eq!(pad(hub).left_x, 1.0);
    host.lock().unwrap().pads[2] = Some(PadState {
        buttons: A,
        left_y: -0.5,
        ..Default::default()
    });
    hub.poll();
    let p = pad(hub);
    assert_eq!((p.buttons, p.left_x, p.left_y), (A, 1.0, -0.5));
    let device: *const Device = &hub.devices[FALLBACK];
    set_rumble(device, &[1.0, 0.0, 0.0, 0.0]);
    assert!(
        host.lock().unwrap().rumble.is_empty(),
        "rumble waits for the poll thread"
    );
    hub.poll();
    assert_eq!(host.lock().unwrap().rumble, [(2, u16::MAX, 0)]);
    host.lock().unwrap().pads[2] = None;
    host.lock().unwrap().keys.clear();
    hub.poll();
    assert_eq!(pad(hub), PadState::default());
    assert_eq!(log.lock().unwrap().len(), 1);
    assert!(!hub.slots()[2].connected);
}

#[test]
fn async_enumeration_waits_for_the_poll_and_unregistering_stops_callbacks() {
    let (hub, host) = fake();
    let log = Log::default();
    let token = register(hub, GAMEPAD_KIND, ASYNC_ENUMERATION, &log);
    assert!(log.lock().unwrap().is_empty());
    hub.poll();
    assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

    let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
    assert!(unregister(&hub.object, token, 5000));
    host.lock().unwrap().pads[0] = Some(PadState::default());
    hub.poll();
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[test]
fn unregistering_waits_for_a_running_callback() {
    use std::sync::atomic::AtomicBool;
    static INSIDE: AtomicBool = AtomicBool::new(false);
    static LEAVE: AtomicBool = AtomicBool::new(false);
    static FROM_INSIDE: AtomicU32 = AtomicU32::new(0);
    extern "system" fn slow(
        token: u64,
        context: *mut c_void,
        _: *const Device,
        _: u64,
        _: u32,
        _: u32,
    ) {
        let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(context, 0x68);
        if !unregister(context.cast(), token, 0) {
            FROM_INSIDE.fetch_add(1, Ordering::SeqCst);
        }
        INSIDE.store(true, Ordering::SeqCst);
        while !LEAVE.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let (hub, host) = fake();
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
    let register = slot::<Register, _>(&hub.object, 0x48);
    let mut token = 0;
    let context = (&raw const hub.object).cast_mut().cast();
    assert_eq!(
        register(
            &hub.object,
            std::ptr::null(),
            GAMEPAD_KIND,
            1,
            0,
            context,
            Some(slow),
            &mut token
        ),
        S_OK
    );
    host.lock().unwrap().pads[1] = Some(PadState {
        buttons: A,
        ..Default::default()
    });
    let poller = std::thread::spawn(|| hub.poll());
    while !INSIDE.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
    assert!(
        !unregister(&hub.object, token, 5000),
        "times out while it runs"
    );
    let leave = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(50));
        LEAVE.store(true, Ordering::SeqCst);
    });
    let start = Instant::now();
    assert!(unregister(&hub.object, token, u64::MAX), "waits for it");
    assert!(start.elapsed() >= Duration::from_millis(40));
    assert_eq!(FROM_INSIDE.load(Ordering::SeqCst), 1);
    poller.join().unwrap();
    leave.join().unwrap();
}

#[test]
fn devices_are_found_by_id_and_rumble_reaches_the_host() {
    let (hub, host) = fake();
    host.lock().unwrap().pads[2] = Some(PadState::default());
    hub.poll();
    let device = &hub.devices[2] as *const Device;
    let info = slot::<extern "system" fn(*const Device) -> *const u8, _>(device, 0x18);
    let id = unsafe { *(info(device).add(0x20) as *const [u8; 32]) };
    assert_ne!(id, [0; 32]);

    type Find = extern "system" fn(This, *const [u8; 32], Out) -> HRESULT;
    let find = slot::<Find, _>(&hub.object, 0x80);
    let mut out = std::ptr::null();
    assert_eq!(find(&hub.object, &id, &mut out), S_OK);
    assert_eq!(out, device.cast());
    assert_eq!(find(&hub.object, &[1; 32], &mut out), DEVICE_NOT_FOUND);
    assert!(out.is_null());

    type Rumble = extern "system" fn(*const Device, *const [f32; 4]);
    let rumble = slot::<Rumble, _>(device, 0x50);
    rumble(device, &[0.5, 1.0, 1.0, 1.0]);
    hub.poll();
    rumble(&hub.devices[FALLBACK], &[1.0; 4]);
    rumble(device, &[1.0; 4]);
    rumble(device, std::ptr::null());
    hub.poll();
    hub.poll();
    assert_eq!(host.lock().unwrap().rumble, [(2, 32767, 65535), (2, 0, 0)]);
}

#[test]
fn a_system_button_registration_writes_its_token_and_not_the_callback() {
    let (hub, _host) = fake();
    type Register = extern "system" fn(
        This,
        *const Device,
        u32,
        *mut c_void,
        *const c_void,
        *mut u64,
    ) -> HRESULT;
    let register = slot::<Register, _>(&hub.object, 0x50);
    let callback = [0xa5u8; 8];
    let mut token = 0;
    let hr = register(
        &hub.object,
        std::ptr::null(),
        1,
        std::ptr::null_mut(),
        callback.as_ptr().cast(),
        &mut token,
    );
    assert_eq!(hr, S_OK);
    assert_ne!(token, 0, "the token out is written");
    assert_eq!(callback, [0xa5u8; 8], "the callback is not written over");
}
