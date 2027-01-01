// VINT, 2026-12-30. Apply control restrictions before sampling host input and synthesizing a pad.
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Power::{
    ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, GetLastInputInfo, LASTINPUTINFO, MAPVK_VK_TO_VSC_EX,
    MapVirtualKeyExW, MapVirtualKeyW,
};
use windows_sys::Win32::UI::Input::XboxController::{
    XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE, XINPUT_GAMEPAD_RIGHT_THUMB_DEADZONE,
    XINPUT_GAMEPAD_TRIGGER_THRESHOLD,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::*;
use enginehook_keys::bindings::Action;

fn pad_active(pad: PadState) -> bool {
    let outside = |x: f32, y: f32, dead_zone: u16| {
        let radius = f32::from(dead_zone) / f32::from(i16::MAX);
        x * x + y * y > radius * radius
    };
    let trigger = f32::from(XINPUT_GAMEPAD_TRIGGER_THRESHOLD) / f32::from(u8::MAX);
    pad.buttons != 0
        || pad.left_trigger > trigger
        || pad.right_trigger > trigger
        || outside(pad.left_x, pad.left_y, XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE)
        || outside(
            pad.right_x,
            pad.right_y,
            XINPUT_GAMEPAD_RIGHT_THUMB_DEADZONE,
        )
}

#[derive(Default)]
struct PadActivity {
    last_reset: Option<Instant>,
}

impl PadActivity {
    fn first_pad(
        &mut self,
        pads: &[Option<PadState>; PADS],
        clock: impl FnOnce() -> Instant,
        is_foreground: impl FnOnce() -> bool,
        reset_idle: impl FnOnce(),
        scripted_keys: impl FnOnce() -> Vec<u8>,
    ) -> Option<PadState> {
        if pads.iter().flatten().copied().any(pad_active) {
            let now = clock();
            if self
                .last_reset
                .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(1))
                && is_foreground()
            {
                reset_idle();
                self.last_reset = Some(now);
            }
        }
        let mut pad = pads[0]?;
        for vk in scripted_keys() {
            if let Some(&(_, button)) = FALLBACK_BUTTONS.iter().find(|(key, _)| *key == vk) {
                pad.buttons |= button;
            }
        }
        Some(pad)
    }
}

fn reset_idle_timers() {
    unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
}

#[derive(Default)]
pub(super) struct Host {
    mouse: MouseState,
    pads: enginehook_pads::Pads,
    pad_activity: PadActivity,
    keyboard: KeyScan,
    /// How many of a poll's keys a tool presses: the first ones.
    scripted: usize,
    /// The right stick as the mouse holds it.
    stick: (f32, f32),
    /// In the order of [`super::FAMILIES`].
    scenes: [super::SceneHands; super::FAMILIES.len()],
    lights: super::TapOrHold,
    /// The key of the first person view was down in the last poll.
    first_person: bool,
    held_back: super::HeldBack,
    choice: super::ChoiceKeys,
    offered: super::OfferedKeys,
    /// Of this poll, for its keys and for what they do.
    sight: super::Sight,
    devices: super::Devices,
    /// A finger on a touchpad holds the map's cursor.
    touch_cursor: bool,
}

/// Longest time a key scan is reused while the system reports no input:
/// a bound in case an input event ever leaves the last-input time alone.
const KEY_SCAN_REUSE: u32 = 250;

/// The keyboard as last read key by key. Reading it costs one
/// `GetAsyncKeyState` per virtual key (about 240 system calls, ~350 µs), so a
/// poll reads it again only when the system saw input since.
#[derive(Default)]
struct KeyScan {
    /// Held keys with their scan code, in VK order.
    held: Vec<(u8, u32)>,
    /// The tick count the last scan started at; `None` forces a scan.
    at: Option<u32>,
    muted: Muted,
    /// The menu of F10 was open at the last poll.
    menu: bool,
    /// So was one of the title's, or its map.
    title_menu: bool,
    /// The phone was in the hand.
    phone: bool,
}

/// Keys that count again once let go: those held while the F10 menu was open
/// or as the window came to the front, and Enter once it was down with Alt.
/// Else the Esc that closes the menu would open the title's, and the Enter that
/// changed the window would confirm as Alt goes up before it.
#[derive(Default)]
pub(super) struct Muted([u64; 4]);

impl Muted {
    /// Takes a poll's held keys; `all`: every one of them is muted.
    pub(super) fn update(&mut self, held: &[(u8, u32)], all: bool) {
        if !all && self.0 == [0; 4] {
            return;
        }
        let mut now = [0; 4];
        for &(vk, _) in held {
            now[usize::from(vk >> 6)] |= 1 << (vk & 63);
        }
        for (muted, now) in self.0.iter_mut().zip(now) {
            *muted = if all { now } else { *muted & now };
        }
    }

    /// Mutes the held keys that are no letters, as a menu of the title opens
    /// or closes: Esc opens it and goes back in it. Who walks goes on.
    fn at_the_title_menu(&mut self, held: &[(u8, u32)]) {
        self.those(held, |vk| !vk.is_ascii_uppercase());
    }

    /// Mutes the held keys that `which` names.
    fn those(&mut self, held: &[(u8, u32)], which: impl Fn(u8) -> bool) {
        for &(vk, _) in held.iter().filter(|&&(vk, _)| which(vk)) {
            self.0[usize::from(vk >> 6)] |= 1 << (vk & 63);
        }
    }

    /// Mutes what the window takes: also until the end if Alt goes up first.
    pub(super) fn at_the_window(&mut self, held: &[(u8, u32)]) {
        self.those(held, |vk| super::is_the_windows(held, vk));
    }

    pub(super) fn has(&self, vk: u8) -> bool {
        self.0[usize::from(vk >> 6)] & 1 << (vk & 63) != 0
    }
}

/// Whether a key scan started at tick `at` may be reused at tick `now` with
/// the system's last input at tick `input` (pure). Any key press or release
/// is an input event; an event in the scan's own millisecond rescans.
fn key_scan_reusable(at: Option<u32>, input: Option<u32>, now: u32) -> bool {
    let (Some(at), Some(input)) = (at, input) else {
        return false;
    };
    (input.wrapping_sub(at) as i32) < 0 && now.wrapping_sub(at) < KEY_SCAN_REUSE
}

fn last_input_tick() -> Option<u32> {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
}

impl Host {
    /// Finds a scene for the two triggers. One that has just ended leaves the
    /// player with its keys held: they count again once let go.
    fn find_triggers(&mut self) {
        let (hands, asked) = (&mut self.scenes[super::OF_TRIGGERS], super::asked_now());
        let here = super::for_triggers(crate::mousehook::vehicle_seat());
        let (family, before) = (here.unwrap_or(&super::TRIGGERS), hands.scene());
        if before.is_none() && family.find(&asked, None).is_none() {
            return;
        }
        let ours = super::typed_keys()
            && !matches!(controls(), Controls::Gamepad | Controls::DualSense)
            && super::last_used() != super::LastUsed::Pad
            && here.is_some();
        // The scene itself may count as a menu of the title.
        let paused = focused_window().is_none()
            || enginehook_settings::hub::menu_open()
            || crate::mousehook::is_pause_menu_open()
            || crate::mousehook::is_radial_wheel_active();
        if hands.find(family, ours, paused, &asked, super::now())
            && let Some(ended) = before
        {
            super::MUTED_BUTTONS.fetch_or(super::buttons_down(), Ordering::AcqRel);
            let bindings = super::bindings();
            let pulls = |vk: u8| {
                ended.scene.pulls().any(|a| bindings.keys(a).iter().any(|key| super::same_key(key, vk)))
            };
            self.keyboard.muted.those(&self.keyboard.held, pulls);
        }
    }
}

impl Source for Host {
    fn mouse(&mut self) -> Option<MouseState> {
        if !typed_keys() {
            return None;
        }
        let menu_open = no_input();
        if menu_open {
            super::mute_held_mouse();
        }
        let delta = crate::modules::lifecycle::captured_mouse_delta(menu_open)?;
        let buttons = if menu_open {
            0
        } else {
            let down = super::buttons_down() & !super::MUTED_BUTTONS.load(Ordering::Acquire);
            [1, 2, 4, 5, 6].into_iter().enumerate().fold(0, |bits, (i, vk)| bits | (down >> vk & 1) << i)
        };
        Some(super::apply_mouse_sample(
            &mut self.mouse,
            delta,
            buttons,
            menu_open,
        ))
    }
    fn overlay(&mut self, pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> PadOverlay {
        let menu_open = enginehook_settings::hub::menu_open();
        let focused = focused_window();
        if let Some(hwnd) = focused {
            super::GAME_HWND.store(hwnd as usize, Ordering::Relaxed);
        }
        let map_active = crate::mousehook::is_map_active();
        // A scene for the triggers has the mouse, also where the title counts it
        // as a menu.
        let triggers = self.scenes[super::OF_TRIGGERS].runs();
        let in_menu = triggers.is_none() && crate::mousehook::is_menu_or_paused();
        let want = super::should_capture_mouse(
            super::native_mouse_enabled(),
            super::USER_WANT_CAPTURE.load(Ordering::Relaxed),
            focused.is_some() && !crate::modules::lifecycle::mouse_dragging(),
            in_menu || menu_open,
        );
        super::apply_effective_capture(focused.unwrap_or(std::ptr::null_mut()), want, false);
        let captured = super::mouse_captured();
        let seat = crate::mousehook::vehicle_seat();
        let wheel_active = crate::mousehook::is_radial_wheel_active();
        let mode = super::resolve_input_mode(menu_open, map_active, in_menu, wheel_active, captured);
        let ui_mode = if focused.is_some() {
            super::resolve_ui_mode(menu_open, super::menu_mouse_enabled(), map_active, in_menu)
        } else {
            super::UiMode::None
        };

        let typed_on = super::typed_keys();
        let physical = if typed_on { super::buttons_down() } else { 0 };
        let down = |key: u32| physical & 1 << key != 0;
        let muted = super::MUTED_BUTTONS.fetch_and(physical, Ordering::AcqRel);
        // Free in the world, the mouse presses nothing in the title.
        let buttons = if captured { physical & !muted } else { 0 };

        let (scripted, held) = keys.split_at(self.scripted.min(keys.len()));
        let (moved, notched) = super::take_mouse();
        let mut hands = super::Hands { moved, notched, here: typed_on && focused.is_some(), ..Default::default() };
        // Free in the world, the mouse is not the title's; over a menu it is.
        hands.down[0] = u64::from(if ui_mode == super::UiMode::None { buttons } else { physical });
        for key in held {
            hands.down[usize::from(key.virtual_key >> 6)] |= 1 << (key.virtual_key & 63);
        }
        // Do not let replay, menu filtering or synthesized key presses pick
        // the controller family. These slots came from this poll's host read.
        let physical_pads = std::array::from_fn(|slot| self.pads.pad(slot));
        let changed = super::note_used(self.devices.step(super::last_used(), &hands, &physical_pads, super::now()));
        super::note_pad_family(self.devices.active_slot.is_some_and(|slot| self.pads.is_playstation(slot)));
        let pad_last = super::last_used() == super::LastUsed::Pad;
        // A finger's way over a touchpad moves the map's cursor as the mouse
        // does; off the map it is taken and dropped.
        let finger = enginehook_pads::touch::take();
        let on_map = ui_mode == super::UiMode::Map;
        let pad_moves = pads.iter().flatten().any(|pad| {
            pad.buttons & (super::UP | super::DOWN | super::LEFT | super::RIGHT) != 0
                || pad.left_x.abs().max(pad.left_y.abs()) > 0.5
        });
        self.touch_cursor = super::touchpad::holds(self.touch_cursor, on_map, finger.is_some(), pad_moves);
        if self.touch_cursor && let Some((dx, dy)) = finger {
            super::nudge_map_cursor(dx, dy);
        }
        if pad_last && on_map && !self.touch_cursor {
            // The map's cursor is the pad's again.
            super::set_map_mouse_cursor_active(false);
        }
        if changed && !captured && let Some(hwnd) = focused {
            super::notify_window_cursor(hwnd);
        }

        let ui_pad = {
            let mut ui = super::ui_state();
            let left_map = ui.sync_mode(ui_mode, down(1), down(2), down(4));
            if ui_mode != super::UiMode::Map {
                super::set_map_mouse_cursor_active(false);
                super::clear_map_inputs();
            }
            let phys = super::PhysMouseButtons { lmb: down(1), rmb: down(2), mmb: down(4), xb1: down(5), xb2: down(6) };
            let asked = super::asked_now();
            // A pause over a shop is a menu like others.
            ui.at_goods(asked.goods() && !crate::mousehook::is_pause_screen_shown());
            let (mut pad, drag_ended) = ui.step(ui_mode, super::ui_step_ctx(), phys);
            let turned = ui.goods.turn(super::wheel_sensitivity(), super::now());
            drop(ui);
            super::hold(asked.looks_with(), turned, &mut pad);
            if (left_map || drag_ended) && let Some(hwnd) = focused {
                super::notify_window_cursor(hwnd);
            }
            pad
        };

        let bindings = super::bindings();
        let gameplay = matches!(mode, super::InputMode::Gameplay | super::InputMode::RadialWheel);
        let is_down =
            |key: u8| if super::is_mouse_button(key) { buttons & 1 << key != 0 } else { super::key_down(held, key) };
        let sight = self.sight;
        let mut notches = 0;
        let wheel_key = if triggers.is_some_and(|running| running.scene.wheel.is_some()) && gameplay {
            notches = super::lock(&super::WHEEL_KEYS).notches();
            None
        } else if gameplay && !wheel_active {
            // On foot the wheel zooms while the player aims.
            let zooms = sight != super::Sight::None || seat == VehicleSeat::None && bindings.keys(Action::Aim).iter().any(is_down);
            super::lock(&super::WHEEL_KEYS).held(zooms, super::now())
        } else {
            *super::lock(&super::WHEEL_KEYS) = super::WheelKeys::default();
            None
        };
        let is_held = |key: u8| match key {
            super::WHEEL_UP_KEY | super::WHEEL_DOWN_KEY => wheel_key == Some(key),
            _ => is_down(key),
        };
        let choice = super::Choice {
            shown: typed_on && gameplay && !wheel_active && !(map_active || in_menu) && bindings.keys(Action::SwitchCharacter).iter().any(is_held),
            partner: super::partner(),
        };
        self.choice.step(&bindings, choice.shown, is_held);
        // The phone has the keys while it is in the hand.
        let offered = if gameplay && sight != super::Sight::Phone { super::offered_now() } else { super::Offered::default() };
        let offered = self.offered.step(&bindings, offered, is_held);
        let choice_keys = &self.choice;
        let is_held = |key: u8| is_held(key) && !choice_keys.waits(key);
        let in_title_menu = map_active || in_menu;
        // The mouse on the right stick is for a task of the hands: the keys
        // are then those of a player on foot.
        let playing = typed_on && gameplay && !wheel_active;
        // The locks of a car need no key held; a pad does them itself.
        self.scenes[super::OF_LOCKS].find(&super::LOCKS, playing && !pad_last, false, &super::asked_now(), super::now());
        // The title may count a task as a menu of its own.
        let at_the_rod = typed_on
            && !pad_last
            && focused.is_some()
            && !(menu_open || map_active || wheel_active || crate::mousehook::is_pause_menu_open());
        self.scenes[super::OF_RODS].find(&super::RODS, at_the_rod, false, &super::asked_now(), super::now());
        let scenes = self.scenes.each_ref().map(super::SceneHands::runs);
        let sticks = scenes.into_iter().flatten().find(|running| running.mouse.is_some() || running.keys.is_some());
        let on_stick = sticks.is_some() || playing && bindings.keys(Action::MouseStick).iter().any(is_held);
        if on_stick {
            if !super::STICK_HAS_MOUSE.swap(true, Ordering::AcqRel) {
                self.stick = (0.0, 0.0);
            }
            let moved = (super::RAW_DX.swap(0, Ordering::AcqRel), super::RAW_DY.swap(0, Ordering::AcqRel));
            // A step of the keys alone: the mouse rests.
            if sticks.is_none_or(|running| running.mouse.is_some()) {
                self.stick = super::push_stick(self.stick, moved, super::wheel_sensitivity());
            }
        } else {
            super::STICK_HAS_MOUSE.store(false, Ordering::Release);
        }
        let mut radio_wheel = false;
        let doing = super::Doing {
            seat: if on_stick { VehicleSeat::None } else { seat },
            wheel: wheel_active,
            menu: in_title_menu,
            sight,
            choice,
            offered,
            layout: super::pad_layout(),
            scenes,
        };
        // A pinned keyboard layout still needs the current labels. Processing
        // physical keys and synthesizing pad actions remain separately gated.
        if super::key_prompts() {
            super::picture_keys(&bindings, super::Doing { sight: super::Sight::None, ..doing });
        }
        let typed = typed_on.then(|| {
            let mut does = super::typed(&bindings, is_held, doing);
            radio_wheel = does.radio_wheel;
            let hands = super::HandsNow {
                held: &|action| bindings.keys(action).iter().any(is_held),
                mouse: self.stick,
                notches,
                southpaw: doing.layout.southpaw,
                now: super::now(),
            };
            for scene in &mut self.scenes {
                scene.put(&hands, &mut does);
            }
            super::steer(does.steer);
            let super::Typed { mut pad, mut pressed, held_back, lights, first_person, .. } = does;
            if !std::mem::replace(&mut self.first_person, first_person) && first_person {
                super::first_person_key();
            }
            match self.lights.step(lights, super::now()) {
                Some(super::Tapped::Tap) => pressed.add(&[super::VEH_LIGHTS]),
                Some(super::Tapped::Hold) => pressed.add(&[super::VEH_ROOF]),
                None => {}
            }
            let held_back = self.held_back.step(&held_back, &pressed, pad.buttons, super::now());
            super::say(&pressed, &held_back);
            if on_stick && sticks.is_none() {
                super::hold(super::Stick::Right, self.stick, &mut pad);
            }
            super::merged(pad, super::fallback_for_seat(scripted, seat))
        });

        let mut overlay = PadOverlay { pad: ui_pad, seat, typed, ..Default::default() };
        if mode == super::InputMode::Map && !crate::mousehook::map_drag_hook_active() {
            let (dx, dy) = super::take_map_drag_delta();
            (overlay.pad.left_x, overlay.pad.left_y) =
                super::map_drag_stick_fallback(dx, dy, super::map_drag_sensitivity(), super::map_drag_invert());
        }
        if gameplay {
            let mut ws = super::wheel_state();
            if wheel_active || ws.active {
                let dx = super::RAW_DX.swap(0, Ordering::AcqRel);
                let dy = super::RAW_DY.swap(0, Ordering::AcqRel);
                *super::lock(&super::BLEND_LATCH) = (0, 0, 0, 0);
                let base = typed.unwrap_or_else(|| super::fallback_for_seat(keys, seat));
                let (base_lt, base_rt) = super::effective_base_triggers(super::one_pad(), pads, base, 0.0, 0.0);
                let ctx = super::WheelStepCtx { base_lt, base_rt, ..super::ui_step_ctx() };
                if radio_wheel {
                    ws.rest((dx, dy) != (0, 0), ctx.now_us);
                }
                let wheel =
                    super::step_radial_wheel(&mut ws, wheel_active, dx, dy, super::wheel_sensitivity(), ctx);
                (overlay.pad.right_x, overlay.pad.right_y) = (wheel.right_x, wheel.right_y);
                (overlay.lt_override, overlay.rt_override) = (wheel.lt_override, wheel.rt_override);
            }
        }
        overlay
    }

    fn pad(&mut self, slot: usize) -> Option<PadState> {
        if controls() == Controls::Keyboard {
            return None;
        }
        if slot == 0 {
            let pads = self.pads.read(controls() == Controls::DualSense);
            return self.pad_activity.first_pad(
                pads,
                Instant::now,
                focused,
                reset_idle_timers,
                || if typed_keys() { scripted() } else { Vec::new() },
            );
        }
        self.pads.pad(slot)
    }

    fn keys(&mut self, out: &mut Vec<KeyState>) {
        self.scripted = 0;
        self.sight = super::sight();
        self.find_triggers();
        if !typed_keys() {
            return;
        }
        // Scripted keys first (their scan code is the letter's position, as
        // a console keyboard reports it), then the held keys in VK order.
        // `scripted` allocates nothing while no script runs; `out` is the
        // hub's buffer, so a poll costs no allocation.
        let scripted = scripted();
        let key = |vk: u8, scan_code: Option<u32>| KeyState {
            scan_code: scan_code
                .unwrap_or_else(|| unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) }),
            virtual_key: vk,
            ..Default::default()
        };
        out.extend(
            scripted
                .iter()
                .map(|&vk| key(vk, super::letter_position(vk))),
        );
        self.scripted = scripted.len();
        let Some(window) = focused_window() else {
            self.keyboard.at = None;
            return;
        };
        let came_to_front = self.keyboard.at.is_none();
        let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
        if !key_scan_reusable(self.keyboard.at, last_input_tick(), now) {
            enginehook_telemetry::count!(super::INPUT_KEY_SCAN);
            self.keyboard.at = Some(now);
            self.keyboard.held.clear();
            // The window's layout names its keys, not this thread's: the
            // window may have switched to the US one.
            let layout = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(window, std::ptr::null_mut())) };
            for vk in 0x08..=0xFE_u8 {
                // Shift, Ctrl and Alt are read through their left/right keys.
                if !(0x10..=0x12).contains(&vk) && unsafe { GetAsyncKeyState(i32::from(vk)) } < 0 {
                    let scan = unsafe { MapVirtualKeyExW(u32::from(vk), MAPVK_VK_TO_VSC_EX, layout) };
                    self.keyboard.held.push((vk, scan));
                }
            }
        }
        // A key held as the menu closes stays muted: the poll after the close
        // still sees `menu`.
        let menu = no_input();
        let was_menu = std::mem::replace(&mut self.keyboard.menu, menu);
        self.keyboard.muted.update(&self.keyboard.held, menu || was_menu || came_to_front);
        self.keyboard.muted.at_the_window(&self.keyboard.held);
        let title_menu = crate::mousehook::is_map_active() || crate::mousehook::is_menu_or_paused();
        if std::mem::replace(&mut self.keyboard.title_menu, title_menu) != title_menu {
            self.keyboard.muted.at_the_title_menu(&self.keyboard.held);
        }
        let phone = self.sight == super::Sight::Phone;
        if std::mem::replace(&mut self.keyboard.phone, phone) && !phone {
            // The key that put the phone away would open the pause next.
            let bindings = super::bindings();
            let back = |vk: u8| bindings.keys(Action::MenuBack).iter().any(|key| super::same_key(key, vk));
            self.keyboard.muted.those(&self.keyboard.held, back);
        }
        for &(vk, scan) in &self.keyboard.held {
            if !scripted.contains(&vk) && !self.keyboard.muted.has(vk) && !enginehook_settings::hub::hides_polled_key(u32::from(vk)) {
                out.push(key(vk, Some(scan)));
            }
        }
    }

    fn rumble(&mut self, slot: usize, motors: Motors) {
        self.pads.motors(slot, motors, xinput_written());
    }

    fn orders(&mut self, slot: usize, orders: enginehook_pads::orders::Orders) {
        self.pads.carry(slot, orders, xinput_written());
    }

    fn battery(&mut self, slot: usize) -> Option<super::battery::Battery> {
        self.pads.battery(slot, xinput_written())
    }

    fn quiet(&mut self) -> bool {
        focused_window().is_none() || crate::mousehook::is_pause_menu_open()
    }
}

fn key_code(name: &str) -> Option<u8> {
    Some(match name.trim() {
        "Enter" => 0x0D,
        "Esc" => 0x1B,
        "Tab" => 0x09,
        "Back" => 0x08,
        "Up" => 0x26,
        "Down" => 0x28,
        "Left" => 0x25,
        "Right" => 0x27,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
            k.as_bytes()[0].to_ascii_uppercase()
        }
        _ => return None,
    })
}

fn scripted() -> Vec<u8> {
    static SCRIPT: LazyLock<(Instant, Vec<(Duration, Duration, u8)>)> = LazyLock::new(|| {
        let list = std::env::var("ENGINEHOOK_KEYS").unwrap_or_default();
        let keys = list.split(',').filter_map(|entry| {
            let (at, key) = entry.split_once(':')?;
            let vk = key_code(key)?;
            let time = |t: &str| Duration::try_from_secs_f64(t.trim().parse().ok()?).ok();
            let (from, to) = match at.split_once('-') {
                Some((from, to)) => (time(from)?, time(to)?),
                None => (time(at)?, time(at)? + Duration::from_millis(200)),
            };
            Some((from, to, vk))
        });
        (Instant::now(), keys.collect())
    });
    let (start, keys) = &*SCRIPT;
    let mut down: Vec<u8> = match Some(*start) {
        Some(base) => {
            let now = base.elapsed();
            keys.iter()
                .filter(|&&(from, to, _)| (from..to).contains(&now))
                .map(|&(_, _, vk)| vk)
                .collect()
        }
        None => Vec::new(),
    };
    for vk in live() {
        if !down.contains(&vk) {
            down.push(vk);
        }
    }
    down
}

struct LiveKey {
    from: Instant,
    hold: Duration,
    vk: u8,
}

fn live_line(line: &str, read: Instant) -> Option<LiveKey> {
    let mut words = line.split_whitespace();
    let vk = key_code(words.next()?)?;
    let mut seconds = || {
        words
            .next()
            .and_then(|w| w.parse::<f64>().ok())
            .and_then(|s| Duration::try_from_secs_f64(s).ok())
    };
    let hold = seconds()
        .unwrap_or(Duration::from_millis(200))
        .min(Duration::from_secs(60));
    let after = seconds().unwrap_or_default().min(Duration::from_secs(600));
    Some(LiveKey {
        from: read + after,
        hold,
        vk,
    })
}

fn live() -> Vec<u8> {
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::Mutex;
    static KEYS: Mutex<Vec<LiveKey>> = Mutex::new(Vec::new());
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let Some(path) = std::env::var_os("ENGINEHOOK_KEYS_FILE") else { return };
        tracing::info!("keys are read from a file as it grows (ENGINEHOOK_KEYS_FILE)");
        let _ = std::thread::Builder::new().name("eh-keys-file".into()).spawn(move || {
            let mut at = std::fs::metadata(&path).map_or(0, |m| m.len());
            let mut rest = String::new();
            loop {
                std::thread::sleep(Duration::from_millis(50));
                let Ok(mut file) = std::fs::File::open(&path) else { continue };
                let len = file.metadata().map_or(0, |m| m.len());
                if len < at {
                    at = 0;
                    rest.clear();
                }
                if len == at || file.seek(SeekFrom::Start(at)).is_err() {
                    continue;
                }
                let mut bytes = Vec::new();
                let Ok(n) = file.read_to_end(&mut bytes) else { continue };
                at += n as u64;
                rest.push_str(&String::from_utf8_lossy(&bytes));
                let read = Instant::now();
                let Some(end) = rest.rfind('\n') else { continue };
                let lines: String = rest.drain(..=end).collect();
                let mut keys = KEYS.lock().unwrap_or_else(crate::modules::gameinput::kept);
                for line in lines.lines().filter(|l| !l.trim().is_empty()) {
                    match live_line(line, read) {
                        Some(key) => keys.push(key),
                        None => tracing::warn!(line, "ENGINEHOOK_KEYS_FILE: not a key line"),
                    }
                }
            }
        });
    });
    let now = Instant::now();
    let mut keys = KEYS.lock().unwrap_or_else(crate::modules::gameinput::kept);
    keys.retain(|k| now < k.from + k.hold);
    keys.iter()
        .filter(|k| k.from <= now)
        .map(|k| k.vk)
        .collect()
}

#[test]
fn keys_held_as_the_menu_closes_count_once_let_go() {
    let (esc, w) = ((0x1B, 1), (b'W', 0x11));
    let mut muted = Muted::default();
    muted.update(&[esc], true);
    muted.update(&[esc, w], false);
    assert!(muted.has(0x1B) && !muted.has(b'W'));
    muted.update(&[w], false);
    muted.update(&[esc, w], false);
    assert!(!muted.has(0x1B));
}

#[test]
fn the_keys_held_as_a_task_ends_count_once_let_go() {
    let (t, shift, w) = ((b'T', 0x14), (0xA0, 0x2A), (b'W', 0x11));
    let mut muted = Muted::default();
    muted.those(&[t, shift, w], |vk| vk == b'T');
    muted.update(&[t, shift, w], false);
    assert!(muted.has(b'T') && !muted.has(0xA0) && !muted.has(b'W'), "who runs goes on");
    muted.update(&[shift, w], false);
    assert!(!muted.has(b'T'));
}

#[test]
fn the_esc_that_opens_the_titles_menu_does_not_close_it() {
    let (esc, w) = ((0x1B, 1), (b'W', 0x11));
    let mut muted = Muted::default();
    muted.at_the_title_menu(&[esc, w]);
    muted.update(&[esc, w], false);
    assert!(muted.has(0x1B) && !muted.has(b'W'), "who walks goes on");
    muted.update(&[w], false);
    assert!(!muted.has(0x1B));
}

#[test]
fn a_key_scan_is_reused_only_without_input_since_it_started() {
    assert!(!key_scan_reusable(None, Some(10), 20));
    assert!(!key_scan_reusable(Some(10), None, 20));
    assert!(key_scan_reusable(Some(10), Some(9), 20));
    // Input in the scan's own millisecond or after it: read again.
    assert!(!key_scan_reusable(Some(10), Some(10), 20));
    assert!(!key_scan_reusable(Some(10), Some(15), 20));
    // The tick count wraps after 49.7 days.
    assert!(key_scan_reusable(Some(5), Some(u32::MAX - 3), 7));
    assert!(!key_scan_reusable(Some(u32::MAX - 3), Some(2), 7));
    // Reused at most KEY_SCAN_REUSE ms.
    assert!(!key_scan_reusable(Some(10), Some(9), 10 + KEY_SCAN_REUSE));
}

#[test]
fn live_key_lines() {
    let t = Instant::now();
    let k = live_line("Enter", t).unwrap();
    assert_eq!(
        (k.vk, k.from, k.hold),
        (0x0D, t, Duration::from_millis(200))
    );
    let k = live_line("  w 3  ", t).unwrap();
    assert_eq!((k.vk, k.hold), (b'W', Duration::from_secs(3)));
    let k = live_line("Up 0.5 2", t).unwrap();
    assert_eq!(
        (k.vk, k.from, k.hold),
        (0x26, t + Duration::from_secs(2), Duration::from_millis(500))
    );
    assert_eq!(live_line("S 999", t).unwrap().hold, Duration::from_secs(60));
    assert_eq!(
        live_line("D x", t).unwrap().hold,
        Duration::from_millis(200)
    );
    assert!(live_line("Shift", t).is_none());
    assert!(live_line("", t).is_none());
}

/// VINT, 2027-01-01. Whether the player's keys and mouse are not the title's
/// now: the F10 menu is open, or the main menu waits for the pipelines.
fn no_input() -> bool {
    enginehook_settings::hub::menu_open() || enginehook_contract::menu_hold::held()
}

/// Whether Backspace is down and the game's window is in front.
pub(super) fn skip_key_down() -> bool {
    focused() && unsafe { GetAsyncKeyState(i32::from(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_BACK)) } < 0
}

fn focused() -> bool {
    focused_window().is_some()
}

/// Whether the player's choice of controls lets XInput pads be written to
/// and asked.
pub(super) fn xinput_written() -> bool {
    !matches!(controls(), Controls::Keyboard | Controls::DualSense)
}

fn focused_window() -> Option<HWND> {
    let mut process = 0;
    unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, &mut process);
        (process == GetCurrentProcessId()).then_some(window)
    }
}

#[test]
fn all_physical_pad_slots_share_one_idle_reset_per_second() {
    let mut activity = PadActivity::default();
    let start = Instant::now();
    let pressed = Some(PadState {
        buttons: A,
        ..Default::default()
    });
    let pads = [None, pressed, pressed, None];
    let mut resets = 0;
    for (ms, expected) in [(0, 1), (999, 1), (1000, 2)] {
        let first = activity.first_pad(
            &pads,
            || start + Duration::from_millis(ms),
            || true,
            || resets += 1,
            Vec::new,
        );
        assert_eq!(first, None);
        assert_eq!(resets, expected);
    }
}

#[test]
fn pad_idle_reset_uses_normalized_xinput_thresholds() {
    let quiet = PadState {
        left_x: 7848.0 / 32767.0,
        right_y: -8689.0 / 32767.0,
        left_trigger: 30.0 / 255.0,
        right_trigger: 29.0 / 255.0,
        ..Default::default()
    };
    let mut activity = PadActivity::default();
    for pads in [[None; PADS], [Some(quiet); PADS]] {
        assert_eq!(
            activity.first_pad(
                &pads,
                Instant::now,
                || true,
                || panic!("idle input reset the timers"),
                Vec::new,
            ),
            pads[0]
        );
    }
    for pad in [
        PadState {
            left_x: 7850.0 / 32767.0,
            ..quiet
        },
        PadState {
            right_y: -8690.0 / 32767.0,
            ..quiet
        },
        PadState {
            left_trigger: 31.0 / 255.0,
            ..quiet
        },
        PadState {
            right_trigger: 31.0 / 255.0,
            ..quiet
        },
        PadState {
            left_x: 0.2,
            left_y: 0.2,
            ..quiet
        },
    ] {
        assert!(pad_active(pad));
    }
}

#[test]
fn a_background_pad_does_not_reset_idle_or_delay_the_first_foreground_reset() {
    let mut activity = PadActivity::default();
    let now = Instant::now();
    let pad = Some(PadState {
        buttons: B,
        ..Default::default()
    });
    let pads = [pad, None, None, None];
    let mut resets = 0;
    for (foreground, expected) in [(false, 0), (true, 1)] {
        let first = activity.first_pad(&pads, || now, || foreground, || resets += 1, Vec::new);
        assert_eq!(first, pad);
        assert_eq!(resets, expected);
    }
}

#[test]
fn scripted_buttons_are_delivered_without_resetting_idle() {
    let mut activity = PadActivity::default();
    let pads = [Some(PadState::default()), None, None, None];
    let first = activity.first_pad(
        &pads,
        Instant::now,
        || true,
        || panic!("a scripted button reset the timers"),
        || vec![0x0D],
    );
    assert_eq!(
        first,
        Some(PadState {
            buttons: A,
            ..Default::default()
        })
    );
    assert_eq!(pads[0], Some(PadState::default()));
}
