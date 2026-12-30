use super::*;

pub(super) use enginehook_keys::controls::{LETTER_POSITIONS, letter_in_layout, letter_position};

pub(super) fn pad_key(key: &KeyState) -> u8 {
    match LETTER_POSITIONS
        .iter()
        .find(|(scan, _)| *scan == key.scan_code)
    {
        Some(&(_, letter)) => letter,
        None if key.virtual_key.is_ascii_uppercase() => 0,
        None => key.virtual_key,
    }
}

pub(super) use enginehook_keys::bindings::same_key;

/// The pad of the plain stand-in keys: with keyboard and mouse off, and for
/// the keys a tool presses.
pub(super) fn fallback_for_seat(keys: &[KeyState], seat: VehicleSeat) -> PadState {
    let on_key = |vk: u8| -> f32 {
        if keys.iter().any(|k| pad_key(k) == vk) {
            1.0
        } else {
            0.0
        }
    };
    let on = |control| on_key(fallback_key(control));
    let driving = matches!(seat, VehicleSeat::Driver | VehicleSeat::BoatDriver);
    let buttons = FALLBACK_BUTTONS
        .iter()
        .filter(|&&(vk, _)| {
            !(driving && matches!(vk, 0xA0..=0xA3)) && on_key(vk) != 0.0
        })
        .fold(0, |all, (_, bit)| all | bit);
    let (left_trigger, right_trigger, left_y) = if driving {
        (
            on(PadControl::LeftTrigger).max(on(PadControl::LeftStickDown)),
            on(PadControl::RightTrigger).max(on(PadControl::LeftStickUp)),
            on_key(0xA0) - on_key(0xA2),
        )
    } else {
        (
            on(PadControl::LeftTrigger),
            on(PadControl::RightTrigger),
            on(PadControl::LeftStickUp) - on(PadControl::LeftStickDown),
        )
    };
    PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x: on(PadControl::LeftStickRight) - on(PadControl::LeftStickLeft),
        left_y,
        right_x: on(PadControl::RightStickRight) - on(PadControl::RightStickLeft),
        right_y: on(PadControl::RightStickUp) - on(PadControl::RightStickDown),
    }
}

pub(super) struct LookConfig {
    pub(super) on: bool,
    pub(super) sens: f32,
    pub(super) floor: f32,
    pub(super) invert_y: bool,
}

pub(super) static LOOK: LazyLock<LookConfig> = LazyLock::new(|| {
    let num = |name: &str, default: f32| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    };
    LookConfig {
        on: std::env::var_os("ENGINEHOOK_MOUSE_STICK").is_none_or(|v| v != "0"),
        sens: num("ENGINEHOOK_MOUSE_SENS", 0.06).max(0.0),
        floor: num("ENGINEHOOK_MOUSE_FLOOR", 0.25).clamp(0.0, 0.95),
        invert_y: std::env::var_os("ENGINEHOOK_MOUSE_INVERT_Y").is_some_and(|v| v == "1"),
    }
});

#[derive(Default)]
pub(super) struct MouseLook {
    pub(super) last: Option<(i64, i64)>,
    pub(super) x: f32,
    pub(super) y: f32,
}

impl MouseLook {
    pub(super) fn pad(&mut self, mouse: Option<MouseState>, config: &LookConfig) -> PadState {
        let Some(m) = mouse.filter(|_| config.on) else {
            *self = Self::default();
            return PadState::default();
        };
        let (dx, dy) = self
            .last
            .map_or((0, 0), |(x, y)| (m.position_x - x, m.position_y - y));
        self.last = Some((m.position_x, m.position_y));
        let ease = |held: f32, wanted: f32| held * 0.6 + wanted * 0.4;
        let up = if config.invert_y { 1.0 } else { -1.0 };
        self.x = ease(self.x, dx as f32 * config.sens);
        self.y = ease(self.y, dy as f32 * config.sens * up);
        let shape = |v: f32| {
            if v.abs() < 0.01 {
                0.0
            } else {
                v.signum() * (config.floor + (1.0 - config.floor) * v.abs().min(1.0))
            }
        };
        let held = |bit: u32| if m.buttons & bit != 0 { 1.0 } else { 0.0 };
        PadState {
            right_x: shape(self.x),
            right_y: shape(self.y),
            right_trigger: held(0b01),
            left_trigger: held(0b10),
            ..Default::default()
        }
    }
}

#[cfg(test)]
pub(super) fn fallback(keys: &[KeyState]) -> PadState {
    fallback_for_seat(keys, VehicleSeat::None)
}

pub(super) fn apply_trigger_overrides(
    mut pad: PadState,
    lt: Option<f32>,
    rt: Option<f32>,
) -> PadState {
    if let Some(v) = lt {
        pad.left_trigger = v;
    }
    if let Some(v) = rt {
        pad.right_trigger = v;
    }
    pad
}

pub(super) fn effective_base_triggers(
    one_pad: bool,
    pads: &[Option<PadState>; PADS],
    typed: PadState,
    overlay_lt: f32,
    overlay_rt: f32,
) -> (f32, f32) {
    let base = if one_pad {
        pads.iter()
            .flatten()
            .fold(typed, |a, b| merged(a, *b))
    } else if let Some(first_pad) = pads.iter().flatten().next().copied() {
        first_pad
    } else {
        typed
    };
    (
        base.left_trigger.max(overlay_lt),
        base.right_trigger.max(overlay_rt),
    )
}

pub(super) fn merged(a: PadState, b: PadState) -> PadState {
    let further = |x: f32, y: f32| if y.abs() > x.abs() { y } else { x };
    PadState {
        buttons: a.buttons | b.buttons,
        left_trigger: further(a.left_trigger, b.left_trigger),
        right_trigger: further(a.right_trigger, b.right_trigger),
        left_x: further(a.left_x, b.left_x),
        left_y: further(a.left_y, b.left_y),
        right_x: further(a.right_x, b.right_x),
        right_y: further(a.right_y, b.right_y),
    }
}

/// Read once: the wheel overlay asks on every input poll.
pub(super) fn one_pad() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ENGINEHOOK_ONE_PAD").is_none_or(|v| v != "0"))
}
