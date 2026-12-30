//! XInput pads: the pads Windows itself reads.

pub(crate) mod battery;
mod shim;
mod trigger_motors;
mod writer;

use std::time::{Duration, Instant};

use windows_sys::Win32::UI::Input::XboxController::{
    XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
    XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
    XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
    XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
    XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION, XInputGetState,
    XInputSetState,
};

use crate::motors::Motors;
use crate::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, PadState, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, UP, VIEW, X, Y,
};

const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);

/// What reading the four slots leaves behind: for the next read, and for
/// writing to the API that read.
#[derive(Default)]
pub(crate) struct Slots {
    empty_until: [Option<Instant>; PADS],
    shim: [bool; PADS],
}

impl Slots {
    pub(crate) fn read(&mut self, slot: usize) -> Option<PadState> {
        if self.empty_until[slot].is_some_and(|until| Instant::now() < until) {
            return None;
        }
        let mut state = XINPUT_STATE::default();
        let through_shim =
            shim::api().is_some_and(|(get, _)| unsafe { get(slot as u32, &mut state) } == 0);
        self.shim[slot] = through_shim;
        if crate::settings::xinput_log() {
            use std::sync::atomic::{AtomicU8, Ordering};
            static SAID: AtomicU8 = AtomicU8::new(0);
            if SAID.load(Ordering::Relaxed) & (1 << slot) == 0 {
                let system = unsafe { XInputGetState(slot as u32, &mut state) };
                SAID.fetch_or(1 << slot, Ordering::Relaxed);
                if through_shim || system == 0 {
                    tracing::info!(
                        slot,
                        through = if through_shim {
                            "Microsoft GameInput's XInput"
                        } else {
                            "the system XInput"
                        },
                        buttons = format_args!("{:#x}", state.Gamepad.wButtons),
                        left_x = state.Gamepad.sThumbLX,
                        right_x = state.Gamepad.sThumbRX,
                        "ENGINEHOOK_GAMEPAD_LOG: a pad answered this slot"
                    );
                } else {
                    tracing::info!(
                        slot,
                        system = system,
                        gameinput = "no pad in this slot either",
                        "ENGINEHOOK_GAMEPAD_LOG: no pad answered this slot"
                    );
                }
            }
        }
        if !self.shim[slot] && unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
            self.empty_until[slot] = Some(Instant::now() + EMPTY_SLOT_RECHECK);
            writer::gone(slot);
            return None;
        }
        self.empty_until[slot] = None;
        Some(convert(&state.Gamepad))
    }

    /// The pad of `slot` was last read through Microsoft GameInput's XInput.
    pub(crate) fn through_shim(&self, slot: usize) -> bool {
        self.shim[slot]
    }

    /// Has the motors of the pad in `slot` set, which reads `pad` now;
    /// `slots`: how many XInput slots hold a pad. Returns before it is done.
    pub(crate) fn write(&self, slot: usize, motors: Motors, pad: Option<&PadState>, slots: usize) {
        writer::order(slot, writer::Order { motors, pad: pad.copied(), slots, shim: self.shim[slot] });
    }
}

/// Does one job of the writing thread. `pads`: the pads it has matched.
fn carry_out(pads: &mut trigger_motors::Matched, job: writer::Job) {
    match job {
        writer::Job::Gone(slot) => pads.gone(slot),
        writer::Job::Write(slot, writer::Order { motors, pad, slots, shim }) => {
            let speeds = XINPUT_VIBRATION { wLeftMotorSpeed: motors.low, wRightMotorSpeed: motors.high };
            if shim && let Some((_, set)) = shim::api() {
                // SAFETY: a live structure, as the call asks.
                unsafe { set(slot as u32, &speeds) };
            } else if !pads.write(slot, motors, pad.as_ref(), slots) {
                // All four motors where the pad has them, else the two of XInput.
                // SAFETY: a live structure; an empty slot answers an error.
                unsafe { XInputSetState(slot as u32, &speeds) };
            }
        }
        writer::Job::Rest(xinput) => {
            pads.stop();
            let still = XINPUT_VIBRATION { wLeftMotorSpeed: 0, wRightMotorSpeed: 0 };
            for slot in (0..PADS as u32).filter(|_| xinput) {
                // SAFETY: a live structure; an empty slot answers an error.
                unsafe { XInputSetState(slot, &still) };
            }
        }
    }
}

/// Stops the motors of every slot as the game ends; `xinput`: XInput's own
/// two as well.
pub(crate) fn stop(xinput: bool) {
    writer::rest(xinput);
}

/// The pad of `slot` as the system's XInput reads it now, nothing kept.
pub fn now(slot: usize) -> Option<PadState> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: `state` is a local record of the documented size; the call
    // fills it and only its return value is used to decide.
    (unsafe { XInputGetState(slot as u32, &mut state) } == 0).then(|| convert(&state.Gamepad))
}

const BUTTONS: [(u16, u32); 14] = [
    (XINPUT_GAMEPAD_START, MENU),
    (XINPUT_GAMEPAD_BACK, VIEW),
    (XINPUT_GAMEPAD_A, A),
    (XINPUT_GAMEPAD_B, B),
    (XINPUT_GAMEPAD_X, X),
    (XINPUT_GAMEPAD_Y, Y),
    (XINPUT_GAMEPAD_DPAD_UP, UP),
    (XINPUT_GAMEPAD_DPAD_DOWN, DOWN),
    (XINPUT_GAMEPAD_DPAD_LEFT, LEFT),
    (XINPUT_GAMEPAD_DPAD_RIGHT, RIGHT),
    (XINPUT_GAMEPAD_LEFT_SHOULDER, LEFT_SHOULDER),
    (XINPUT_GAMEPAD_RIGHT_SHOULDER, RIGHT_SHOULDER),
    (XINPUT_GAMEPAD_LEFT_THUMB, LEFT_STICK),
    (XINPUT_GAMEPAD_RIGHT_THUMB, RIGHT_STICK),
];

fn convert(pad: &XINPUT_GAMEPAD) -> PadState {
    let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
    PadState {
        buttons: BUTTONS
            .iter()
            .filter(|(host, _)| pad.wButtons & host != 0)
            .fold(0, |all, (_, bit)| all | bit),
        left_trigger: f32::from(pad.bLeftTrigger) / 255.0,
        right_trigger: f32::from(pad.bRightTrigger) / 255.0,
        left_x: stick(pad.sThumbLX),
        left_y: stick(pad.sThumbLY),
        right_x: stick(pad.sThumbRX),
        right_y: stick(pad.sThumbRY),
    }
}

#[test]
fn host_pads_convert_to_console_pads() {
    let pad = XINPUT_GAMEPAD {
        wButtons: XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_START | XINPUT_GAMEPAD_DPAD_LEFT,
        bLeftTrigger: 255,
        sThumbLX: -32768,
        sThumbLY: 32767,
        ..Default::default()
    };
    let state = convert(&pad);
    assert_eq!(state.buttons, A | MENU | LEFT);
    assert_eq!(
        (
            state.left_trigger,
            state.left_x,
            state.left_y,
            state.right_x
        ),
        (1.0, -1.0, 1.0, 0.0)
    );
}
