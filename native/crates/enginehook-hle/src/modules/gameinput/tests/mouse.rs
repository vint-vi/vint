use super::*;

#[test]
fn shooter_keys_and_overlay_merge_into_pads() {
    let (hub, host) = fake_with(true);
    host.lock().unwrap().keys = vec![key(0x20), key(b'R'), key(0xA0), key(0xA2)];
    host.lock().unwrap().overlay = PadState {
        buttons: RIGHT_STICK,
        left_trigger: 1.0,
        right_trigger: 1.0,
        ..Default::default()
    };
    hub.poll();
    let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
    assert_eq!(
        pad(r),
        PadState {
            buttons: A | B | LEFT_STICK | RIGHT_STICK,
            left_trigger: 1.0,
            right_trigger: 1.0,
            ..Default::default()
        }
    );
    release(r);

    let (hub2, host2) = fake_with(false);
    host2.lock().unwrap().pads[1] = Some(PadState {
        buttons: X,
        ..Default::default()
    });
    host2.lock().unwrap().overlay = PadState {
        right_trigger: 1.0,
        ..Default::default()
    };
    hub2.poll();
    let r2 = current(hub2, GAMEPAD_KIND, 1).unwrap();
    assert_eq!(pad(r2).buttons, X);
    assert_eq!(pad(r2).right_trigger, 1.0);
    release(r2);
}

#[test]
fn mouse_delta_shares_across_blending_cameras_in_same_tick() {
    CAPTURED.store(false, Ordering::SeqCst);
    RAW_DX.store(12, Ordering::SeqCst);
    RAW_DY.store(-7, Ordering::SeqCst);
    assert_eq!(take_mouse_delta_at(0x1000, 10_000), (0, 0));

    CAPTURED.store(true, Ordering::SeqCst);
    RAW_DX.store(24, Ordering::SeqCst);
    RAW_DY.store(-9, Ordering::SeqCst);
    assert_eq!(take_mouse_delta_at(0x1000, 20_000), (24, -9));
    assert_eq!(take_mouse_delta_at(0x2000, 20_500), (24, -9));
    assert_eq!(take_mouse_delta_at(0x1000, 36_000), (0, 0));
    CAPTURED.store(false, Ordering::SeqCst);
}

#[test]
fn menu_and_pause_states_release_and_recapture_mouse() {
    assert!(should_capture_mouse(true, true, true, false));
    assert!(!should_capture_mouse(true, true, true, true));
    assert!(!should_capture_mouse(true, true, false, false));
    assert!(!should_capture_mouse(true, false, true, false));
    assert!(!should_capture_mouse(false, true, true, false));
}

#[test]
fn radial_wheel_cursor_selects_sectors_clamps_and_holds_steady() {
    let mut ws = WheelState::default();
    let ctx = |now_us| WheelStepCtx {
        now_us,
        ..Default::default()
    };
    assert_eq!(
        step_radial_wheel(&mut ws, true, 120, -80, 0.008, ctx(1_000)),
        RadialWheelOut::default()
    );
    assert!(ws.active && ws.cursor_initialized);

    assert_eq!(
        step_radial_wheel(&mut ws, true, 10, 0, 0.008, ctx(17_000)),
        RadialWheelOut::default()
    );

    let out = step_radial_wheel(&mut ws, true, 80, 0, 0.008, ctx(33_000));
    assert!(
        out.right_x >= 0.90
            && out.right_y.abs() < 1e-5
            && out.lt_override.is_none()
            && out.rt_override.is_none(),
        "got {out:?}"
    );

    let held = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(49_000));
    assert_eq!(held, out);

    let _ = step_radial_wheel(&mut ws, true, 500, 0, 0.008, ctx(65_000));
    assert!((ws.cx - 1.0).abs() < 1e-5);
    let up_left = step_radial_wheel(&mut ws, true, -160, -160, 0.008, ctx(81_000));
    assert!(
        up_left.right_x < 0.0 && up_left.right_y > 0.7,
        "expected upper-left switch, got {up_left:?}"
    );

    assert_eq!(
        step_radial_wheel(&mut ws, false, 50, 50, 0.008, ctx(97_000)),
        RadialWheelOut::default()
    );
    assert!(!ws.active && !ws.cursor_initialized && ws.cx == 0.0 && ws.cy == 0.0);
}

#[test]
fn the_radio_wheel_steps_on_only_while_the_mouse_moves() {
    let mut ws = WheelState { cx: 0.9, ..Default::default() };
    ws.rest(true, 1_000_000);
    ws.rest(false, 1_099_000);
    assert_eq!(ws.cx, 0.9);
    ws.rest(false, 1_100_000);
    assert_eq!((ws.cx, ws.cy), (0.0, 0.0));
}

#[test]
fn radial_wheel_scroll_down_pulses_rt_and_up_pulses_lt_with_invert() {
    let mut ws = WheelState::default();
    let ctx = |now_us| WheelStepCtx {
        now_us,
        ..Default::default()
    };
    let _ = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(10_000));

    queue_wheel_scroll(&mut ws, -120, false);
    let p1 = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(20_000));
    assert_eq!((p1.lt_override, p1.rt_override), (None, Some(1.0)));
    assert_eq!(
        step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(50_000)).rt_override,
        Some(1.0)
    );
    assert_eq!(
        step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(70_000)).rt_override,
        Some(0.0)
    );
    let idle = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(120_000));
    assert_eq!((idle.lt_override, idle.rt_override), (None, None));

    queue_wheel_scroll(&mut ws, 120, false);
    let up = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(130_000));
    assert_eq!((up.lt_override, up.rt_override), (Some(1.0), None));
    assert_eq!(
        step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(180_000)).lt_override,
        Some(0.0)
    );
    assert_eq!(
        step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(230_000)).lt_override,
        None
    );

    queue_wheel_scroll(&mut ws, -120, true);
    let inv = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx(240_000));
    assert_eq!((inv.lt_override, inv.rt_override), (Some(1.0), None));
}

#[test]
fn radial_wheel_scroll_inserts_pre_release_when_trigger_held_by_throttle() {
    let mut ws = WheelState::default();
    let ctx_held = |now_us, engine_time_ms, pad_delivered_ts| WheelStepCtx {
        now_us,
        engine_time_ms: Some(engine_time_ms),
        pad_delivered_ts,
        base_lt: 0.0,
        base_rt: 1.0,
    };
    let idle = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(10_000, 100, 10_000));
    assert_eq!((idle.lt_override, idle.rt_override), (None, None));

    queue_wheel_scroll(&mut ws, -240, false);
    let pre = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(20_000, 100, 10_000));
    assert_eq!(pre.rt_override, Some(0.0));
    let pre_wait = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(28_000, 100, 20_000));
    assert_eq!(pre_wait.rt_override, Some(0.0));

    let pulse1 = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(36_000, 116, 20_000));
    assert_eq!(pulse1.rt_override, Some(1.0));
    let pulse1_early = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(60_000, 133, 36_000));
    assert_eq!(pulse1_early.rt_override, Some(1.0));
    let pulse1_slow = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(85_000, 116, 36_000));
    assert_eq!(pulse1_slow.rt_override, Some(1.0));
    let gap1 = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(90_000, 166, 36_000));
    assert_eq!(gap1.rt_override, Some(0.0));

    let pulse2 = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(140_000, 216, 90_000));
    assert_eq!(pulse2.rt_override, Some(1.0));
    let gap2 = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(190_000, 266, 140_000));
    assert_eq!(gap2.rt_override, Some(0.0));
    let done = step_radial_wheel(&mut ws, true, 0, 0, 0.008, ctx_held(240_000, 316, 190_000));
    assert_eq!(done.rt_override, None);
}

#[test]
fn radial_wheel_scroll_before_first_poll_does_not_pollute_cursor() {
    let mut ws = WheelState {
        active: true,
        ..Default::default()
    };
    queue_wheel_scroll(&mut ws, -120, false);

    let first = step_radial_wheel(
        &mut ws,
        true,
        500,
        -300,
        0.008,
        WheelStepCtx {
            now_us: 10_000,
            ..Default::default()
        },
    );
    assert_eq!(first.right_x, 0.0);
    assert_eq!(first.right_y, 0.0);
    assert_eq!(first.rt_override, Some(1.0));
    assert_eq!((ws.cx, ws.cy), (0.0, 0.0));
    assert!(ws.cursor_initialized);
}

#[test]
fn driver_vs_passenger_seat_remaps_throttle_and_pitch() {
    let keys = vec![key(b'W'), key(b'F'), key(0x20), key(0xA0), key(0xA2)];
    let on_foot = fallback_for_seat(&keys, VehicleSeat::None);
    assert_eq!(on_foot.left_y, 1.0);
    assert_eq!(on_foot.right_trigger, 0.0);
    assert_eq!(on_foot.buttons, A | LEFT_STICK | RIGHT_STICK);

    let passenger = fallback_for_seat(&keys, VehicleSeat::Passenger);
    assert_eq!(passenger, on_foot);

    let driver = fallback_for_seat(&[key(b'W'), key(b'F'), key(0x20)], VehicleSeat::Driver);
    assert_eq!(driver.right_trigger, 1.0);
    assert_eq!(driver.left_trigger, 0.0);
    assert_eq!(driver.left_y, 0.0);
    assert_eq!(driver.buttons, A | LEFT_STICK);

    let driver_brake = fallback_for_seat(&[key(b'S'), key(0xA2)], VehicleSeat::Driver);
    assert_eq!(driver_brake.left_trigger, 1.0);
    assert_eq!(driver_brake.left_y, -1.0);
    assert_eq!(driver_brake.buttons, 0);

    let driver_pitch = fallback_for_seat(&[key(0xA0), key(0xA1), key(0xA3)], VehicleSeat::Driver);
    assert_eq!(driver_pitch.left_y, 1.0);
    assert_eq!(driver_pitch.buttons, 0);

    let pilot = fallback_for_seat(&keys, VehicleSeat::AircraftPilot);
    assert_eq!(pilot, on_foot);
    let pilot_pitch_down = fallback_for_seat(
        &[key(b'S'), key(b'Z'), key(b'C')],
        VehicleSeat::AircraftPilot,
    );
    assert_eq!(pilot_pitch_down.left_y, -1.0);
    assert_eq!(pilot_pitch_down.left_trigger, 1.0);
    assert_eq!(pilot_pitch_down.right_trigger, 1.0);
}

#[test]
fn state_poll_applies_trigger_overrides_over_held_throttle() {
    let (hub, host) = fake_with(true);
    {
        let mut h = host.lock().unwrap();
        h.seat = VehicleSeat::Driver;
        h.keys = vec![key(b'W')];
        h.rt_override = Some(0.0);
        h.lt_override = Some(1.0);
    }
    hub.poll();
    let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
    let p = pad(r);
    assert_eq!(p.right_trigger, 0.0);
    assert_eq!(p.left_trigger, 1.0);
    assert_eq!(p.left_y, 0.0);
    release(r);
}

#[test]
fn effective_base_triggers_matches_one_pad_and_multi_pad_poll_rules() {
    let typed = fallback_for_seat(&[key(b'W')], VehicleSeat::Driver);
    let pad0 = PadState::default();
    let pads_with_real = [Some(pad0), None, None, None];
    let no_pads = [None, None, None, None];

    assert_eq!(
        effective_base_triggers(true, &pads_with_real, typed, 0.0, 0.0),
        (0.0, 1.0)
    );
    assert_eq!(
        effective_base_triggers(false, &pads_with_real, typed, 0.0, 0.0),
        (0.0, 0.0)
    );
    assert_eq!(
        effective_base_triggers(false, &no_pads, typed, 0.0, 0.0),
        (0.0, 1.0)
    );
}

#[test]
fn input_mode_priority_respects_f1_map_menu_wheel_gameplay() {
    assert_eq!(
        resolve_input_mode(true, true, true, true, true),
        InputMode::F1Menu
    );
    assert_eq!(
        resolve_input_mode(false, true, true, true, true),
        InputMode::Map
    );
    assert_eq!(
        resolve_input_mode(false, false, true, true, true),
        InputMode::Menu
    );
    assert_eq!(
        resolve_input_mode(false, false, false, true, true),
        InputMode::RadialWheel
    );
    assert_eq!(
        resolve_input_mode(false, false, false, false, true),
        InputMode::Gameplay
    );
    assert_eq!(
        resolve_input_mode(false, false, false, true, false),
        InputMode::Idle
    );

    assert_eq!(resolve_ui_mode(true, true, true, true), UiMode::None);
    assert_eq!(resolve_ui_mode(false, false, true, true), UiMode::None);
    assert_eq!(resolve_ui_mode(false, true, true, true), UiMode::Map);
    assert_eq!(resolve_ui_mode(false, true, false, true), UiMode::Menu);
    assert_eq!(resolve_ui_mode(false, true, false, false), UiMode::None);
}

#[test]
fn map_drag_threshold_distinguishes_click_vs_drag_and_mmb() {
    let mut ui = UiState::default();
    let ctx = |now_us| WheelStepCtx {
        now_us,
        ..Default::default()
    };
    let phys = |lmb, rmb, mmb, xb1, xb2| PhysMouseButtons {
        lmb,
        rmb,
        mmb,
        xb1,
        xb2,
    };
    let idle_phys = PhysMouseButtons::default();
    ui.sync_mode(UiMode::Map, false, false, false);

    ui.on_lmb_down(UiMode::Map, 100, 100, ctx(1_000));
    let (dx, dy, started) = ui.on_mouse_move(UiMode::Map, 102, 102);
    assert_eq!((dx, dy, started), (0, 0, false));
    assert!(!ui.is_map_dragging());
    let (during_press, _) = ui.step(
        UiMode::Map,
        ctx(5_000),
        phys(true, false, false, false, false),
    );
    assert_eq!(during_press.buttons, 0);

    let ended = ui.on_lmb_up(UiMode::Map, ctx(10_000));
    assert!(!ended);
    let (after_click, _) = ui.step(UiMode::Map, ctx(20_000), idle_phys);
    assert_eq!(after_click.buttons, A);
    let (expired, _) = ui.step(
        UiMode::Map,
        WheelStepCtx {
            now_us: 25_000,
            pad_delivered_ts: 20_000,
            ..Default::default()
        },
        idle_phys,
    );
    assert_eq!(expired.buttons, 0);

    ui.on_lmb_down(UiMode::Map, 200, 200, ctx(80_000));
    let (dx1, dy1, started1) = ui.on_mouse_move(UiMode::Map, 204, 200);
    assert_eq!((dx1, dy1, started1), (4, 0, true));
    assert!(ui.is_map_dragging());
    let (dx2, dy2, started2) = ui.on_mouse_move(UiMode::Map, 210, 205);
    assert_eq!((dx2, dy2, started2), (6, 5, false));
    let ended = ui.on_lmb_up(UiMode::Map, ctx(90_000));
    assert!(ended);
    assert!(!ui.is_map_dragging());
    let (after_drag, _) = ui.step(UiMode::Map, ctx(95_000), idle_phys);
    assert_eq!(after_drag.buttons, 0);

    ui.on_mmb_down(UiMode::Map, 300, 300);
    let _ = ui.on_mouse_move(UiMode::Map, 301, 301);
    assert!(!ui.on_mmb_up(UiMode::Map, ctx(100_000)));
    let (mmb_click, _) = ui.step(UiMode::Map, ctx(110_000), idle_phys);
    assert_eq!(mmb_click.buttons, X);
    let _ = ui.step(
        UiMode::Map,
        WheelStepCtx {
            now_us: 120_000,
            pad_delivered_ts: 110_000,
            ..Default::default()
        },
        idle_phys,
    );

    ui.on_mmb_down(UiMode::Map, 300, 300);
    let (mdx, mdy, mstart) = ui.on_mouse_move(UiMode::Map, 300, 305);
    assert_eq!((mdx, mdy, mstart), (0, 5, true));
    assert!(ui.on_mmb_up(UiMode::Map, ctx(170_000)));
    let (mmb_drag_done, _) = ui.step(UiMode::Map, ctx(175_000), idle_phys);
    assert_eq!(mmb_drag_done.buttons, 0);
}

#[test]
fn a_map_click_survives_a_poll_that_sees_the_button_up_first() {
    let mut ui = UiState::default();
    let ctx = |now_us| WheelStepCtx { now_us, ..Default::default() };
    let up = PhysMouseButtons::default();
    ui.sync_mode(UiMode::Map, false, false, false);
    ui.on_lmb_down(UiMode::Map, 100, 100, ctx(1_000));
    assert_eq!(ui.step(UiMode::Map, ctx(2_000), up).0.buttons, 0);
    ui.on_lmb_up(UiMode::Map, ctx(3_000));
    assert_eq!(ui.step(UiMode::Map, ctx(4_000), up).0.buttons, A);

    // Let go outside the window: the next move ends the drag, and no click.
    ui.on_lmb_down(UiMode::Map, 100, 100, ctx(200_000));
    ui.on_mouse_move(UiMode::Map, 150, 100);
    assert!(ui.is_map_dragging());
    ui.lose_buttons(false, false);
    assert!(!ui.is_map_dragging() && !ui.is_map_button_held());
    ui.on_lmb_up(UiMode::Map, ctx(300_000));
    assert_eq!(ui.step(UiMode::Map, ctx(301_000), up).0.buttons, 0);
}

#[test]
fn menu_mouse_entry_swallow_clicks_tabs_and_wheel_handshake() {
    let mut ui = UiState::default();
    let ctx = |now_us, engine_ms, delivered| WheelStepCtx {
        now_us,
        engine_time_ms: Some(engine_ms),
        pad_delivered_ts: delivered,
        ..Default::default()
    };
    let phys = |lmb, rmb, mmb, xb1, xb2| PhysMouseButtons {
        lmb,
        rmb,
        mmb,
        xb1,
        xb2,
    };
    let idle_phys = PhysMouseButtons::default();

    ui.sync_mode(UiMode::Menu, true, true, false);
    ui.on_lmb_down(UiMode::Menu, 10, 10, ctx(1_000, 10, 0));
    ui.on_rmb_down(UiMode::Menu, ctx(1_000, 10, 0));
    let (held_entry, _) = ui.step(
        UiMode::Menu,
        ctx(2_000, 10, 0),
        phys(true, true, false, false, false),
    );
    assert_eq!(held_entry.buttons, 0);

    let _ = ui.on_lmb_up(UiMode::Menu, ctx(5_000, 10, 0));
    ui.on_rmb_up();
    ui.on_lmb_down(UiMode::Menu, 10, 10, ctx(10_000, 10, 0));
    let (a_pad, _) = ui.step(
        UiMode::Menu,
        ctx(20_000, 10, 0),
        phys(true, false, false, false, false),
    );
    assert_eq!(a_pad.buttons, A);
    let _ = ui.on_lmb_up(UiMode::Menu, ctx(25_000, 10, 0));
    let (a_settled, _) = ui.step(UiMode::Menu, ctx(80_000, 30, 20_000), idle_phys);
    assert_eq!(a_settled.buttons, 0);

    ui.on_rmb_down(UiMode::Menu, ctx(90_000, 40, 80_000));
    ui.on_xbutton_down(UiMode::Menu, 1, ctx(90_000, 40, 80_000));
    ui.on_xbutton_down(UiMode::Menu, 2, ctx(90_000, 40, 80_000));
    let (btns, _) = ui.step(
        UiMode::Menu,
        ctx(100_000, 40, 80_000),
        phys(false, true, false, true, true),
    );
    assert_eq!(btns.buttons, B | LEFT_SHOULDER | RIGHT_SHOULDER);
    ui.on_rmb_up();
    ui.on_xbutton_up(1);
    ui.on_xbutton_up(2);
    let _ = ui.step(UiMode::Menu, ctx(160_000, 60, 100_000), idle_phys);

    ui.queue_wheel(UiMode::Menu, -240, false);
    let (p1, _) = ui.step(UiMode::Menu, ctx(200_000, 100, 160_000), idle_phys);
    assert_eq!(p1.buttons, DOWN);
    let (p1_early, _) = ui.step(UiMode::Menu, ctx(208_000, 100, 200_000), idle_phys);
    assert_eq!(p1_early.buttons, DOWN);
    let (p1_undelivered, _) = ui.step(UiMode::Menu, ctx(220_000, 100, 160_000), idle_phys);
    assert_eq!(p1_undelivered.buttons, DOWN);
    let (gap1, _) = ui.step(UiMode::Menu, ctx(222_000, 100, 200_000), idle_phys);
    assert_eq!(gap1.buttons, 0);
    let (p2, _) = ui.step(UiMode::Menu, ctx(238_000, 100, 222_000), idle_phys);
    assert_eq!(p2.buttons, DOWN);
    let (gap2, _) = ui.step(UiMode::Menu, ctx(320_000, 100, 222_000), idle_phys);
    assert_eq!(gap2.buttons, 0);
    let (idle, _) = ui.step(UiMode::Menu, ctx(340_000, 100, 320_000), idle_phys);
    assert_eq!(idle.buttons, 0);

    ui.sync_mode(UiMode::Map, false, false, false);
    ui.queue_wheel(UiMode::Map, 120, true);
    let (zoom_out, _) = ui.step(UiMode::Map, ctx(350_000, 100, 340_000), idle_phys);
    assert_eq!((zoom_out.left_trigger, zoom_out.right_trigger), (1.0, 0.0));
}

#[test]
fn ui_cursor_hover_seq_and_map_drag_step_tracking() {
    let mut ui = UiState::default();
    let ctx = WheelStepCtx {
        now_us: 10_000,
        engine_time_ms: Some(100),
        pad_delivered_ts: 0,
        ..Default::default()
    };
    ui.sync_mode(UiMode::Map, false, false, false);
    ui.on_lmb_down(UiMode::Map, 500, 400, ctx);

    let (dx0, dy0, started0, _) = ui.on_mouse_move_with_norm(UiMode::Map, 502, 401, [0.502, 0.501]);
    assert_eq!((dx0, dy0, started0), (0, 0, false));

    let (dx1, dy1, started1, prev1) =
        ui.on_mouse_move_with_norm(UiMode::Map, 510, 408, [0.51, 0.51]);
    assert_eq!((dx1, dy1, started1), (10, 8, true));
    assert!((prev1[0] - 0.5).abs() < 1e-6 && (prev1[1] - 0.5).abs() < 1e-6);

    let (dx2, dy2, started2, prev2) =
        ui.on_mouse_move_with_norm(UiMode::Map, 520, 412, [0.52, 0.515]);
    assert_eq!((dx2, dy2, started2), (10, 4, false));
    assert!((prev2[0] - 0.51).abs() < 1e-6 && (prev2[1] - 0.51).abs() < 1e-6);

    let raw_oob = raw_ui_norm(-100, 900, Some((1000, 800)));
    assert!((raw_oob[0] - (-0.1)).abs() < 1e-6 && (raw_oob[1] - 1.125).abs() < 1e-6);
    set_map_mouse_cursor_active(true);
    assert!(map_mouse_cursor_active());
    set_map_mouse_cursor_active(false);
    assert!(!map_mouse_cursor_active());

    // A finger's way: from the middle when the pad had the cursor, from
    // where it is afterwards, never off the screen.
    assert_eq!(nudge_map_cursor(0.25, -0.125), [0.75, 0.375]);
    assert!(map_mouse_cursor_active());
    assert_eq!(ui_cursor_norm(), [0.75, 0.375]);
    assert_eq!(nudge_map_cursor(0.5, 0.125), [1.0, 0.5]);
    set_map_mouse_cursor_active(false);
    assert_eq!(nudge_map_cursor(0.0, -0.75), [0.5, 0.0]);
    set_map_mouse_cursor_active(false);

    let first = update_ui_cursor(200, 150, Some((1000, 600)), true);
    assert!((first[0] - 0.2).abs() < 1e-6 && (first[1] - 0.25).abs() < 1e-6);
    let hovered = take_menu_hover_cursor_seq_if_moved().expect("moved cursor");
    assert!((hovered[0] - 0.2).abs() < 1e-6 && (hovered[1] - 0.25).abs() < 1e-6);
    let _ = update_ui_cursor(200, 150, Some((1000, 600)), true);
    assert_eq!(take_menu_hover_cursor_seq_if_moved(), None);
    let _ = update_ui_cursor(250, 300, Some((1000, 600)), true);
    let hovered2 = take_menu_hover_cursor_seq_if_moved().expect("moved cursor again");
    assert!((hovered2[0] - 0.25).abs() < 1e-6 && (hovered2[1] - 0.5).abs() < 1e-6);

    MAP_ZOOM_WHEEL_DELTA.store(240, Ordering::Relaxed);
    assert_eq!(take_map_zoom_wheel_delta(), 240);
    assert_eq!(take_map_zoom_wheel_delta(), 0);

    *lock(&MAP_DRAG_STEP) = Some(MapDragStep {
        prev_norm: [0.5, 0.5],
        cur_norm: [0.55, 0.52],
        dx_px: 50,
        dy_px: 20,
    });
    let step = take_map_drag_step().expect("drag step");
    assert_eq!((step.dx_px, step.dy_px), (50, 20));
    assert!(take_map_drag_step().is_none());
}

#[test]
fn the_map_drag_fallback_scales() {
    let (lx, ly) = map_drag_stick_fallback(10, -20, 2.5, false);
    assert!(lx < 0.0 && ly < 0.0);
    let (lx_inv, ly_inv) = map_drag_stick_fallback(10, -20, 2.5, true);
    assert!((lx_inv + lx).abs() < 1e-6 && (ly_inv + ly).abs() < 1e-6);
}
