use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum UiMode {
    #[default]
    None,
    Menu,
    Map,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputMode {
    F1Menu,
    Map,
    Menu,
    RadialWheel,
    Gameplay,
    Idle,
}

pub(super) fn resolve_input_mode(
    f1_open: bool,
    map_active: bool,
    menu_or_paused: bool,
    radial_wheel_active: bool,
    captured: bool,
) -> InputMode {
    if f1_open {
        InputMode::F1Menu
    } else if map_active {
        InputMode::Map
    } else if menu_or_paused {
        InputMode::Menu
    } else if radial_wheel_active && captured {
        InputMode::RadialWheel
    } else if captured {
        InputMode::Gameplay
    } else {
        InputMode::Idle
    }
}

pub(super) fn resolve_ui_mode(
    f1_open: bool,
    menu_mouse: bool,
    map_active: bool,
    menu_or_paused: bool,
) -> UiMode {
    if f1_open || !menu_mouse {
        UiMode::None
    } else if map_active {
        UiMode::Map
    } else if menu_or_paused {
        UiMode::Menu
    } else {
        UiMode::None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum UiWheelPhase {
    #[default]
    Idle,
    Pulse {
        positive: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
    Gap {
        positive: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct BtnPulse {
    pub(super) button: u32,
    pub(super) start_us: u64,
    pub(super) start_engine_ms: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PhysMouseButtons {
    pub(super) lmb: bool,
    pub(super) rmb: bool,
    pub(super) mmb: bool,
    pub(super) xb1: bool,
    pub(super) xb2: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct UiState {
    pub(super) mode: UiMode,
    pub(super) swallow_entry_lmb: bool,
    pub(super) swallow_entry_rmb: bool,
    pub(super) swallow_entry_mmb: bool,
    pub(super) lmb_down: bool,
    pub(super) lmb_origin: (i32, i32),
    pub(super) lmb_last: (i32, i32),
    pub(super) lmb_origin_norm: [f32; 2],
    pub(super) lmb_last_norm: [f32; 2],
    pub(super) lmb_dragged: bool,
    pub(super) mmb_down: bool,
    pub(super) mmb_origin: (i32, i32),
    pub(super) mmb_last: (i32, i32),
    pub(super) mmb_origin_norm: [f32; 2],
    pub(super) mmb_last_norm: [f32; 2],
    pub(super) mmb_dragged: bool,
    pub(super) rmb_down: bool,
    pub(super) xb1_down: bool,
    pub(super) xb2_down: bool,
    pub(super) goods: Goods,
    pub(super) pulses: Vec<BtnPulse>,
    pub(super) wheel_rem: i32,
    pub(super) wheel_steps: i32,
    pub(super) wheel_phase: UiWheelPhase,
}

impl UiState {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn is_map_dragging(&self) -> bool {
        self.mode == UiMode::Map && (self.lmb_dragged || self.mmb_dragged)
    }

    pub(super) fn is_map_button_held(&self) -> bool {
        self.mode == UiMode::Map && (self.lmb_down || self.mmb_down)
    }

    pub(super) fn sync_mode(
        &mut self,
        next: UiMode,
        physical_lmb: bool,
        physical_rmb: bool,
        physical_mmb: bool,
    ) -> bool {
        if self.mode == next {
            return false;
        }
        let was_dragging = self.is_map_dragging();
        self.reset();
        self.mode = next;
        if next != UiMode::None {
            self.swallow_entry_lmb = physical_lmb;
            self.swallow_entry_rmb = physical_rmb;
            self.swallow_entry_mmb = physical_mmb;
        }
        was_dragging
    }

    pub(super) fn push_pulse(&mut self, button: u32, ctx: WheelStepCtx) {
        self.pulses.retain(|p| p.button != button);
        self.pulses.push(BtnPulse {
            button,
            start_us: ctx.now_us,
            start_engine_ms: ctx.engine_time_ms,
        });
    }

    pub(super) fn on_lmb_down_norm(
        &mut self,
        mode: UiMode,
        x: i32,
        y: i32,
        norm: [f32; 2],
        ctx: WheelStepCtx,
    ) {
        if mode == UiMode::None {
            self.reset();
            return;
        }
        self.mode = mode;
        if self.swallow_entry_lmb {
            return;
        }
        self.lmb_down = true;
        self.lmb_origin = (x, y);
        self.lmb_last = (x, y);
        self.lmb_origin_norm = norm;
        self.lmb_last_norm = norm;
        self.lmb_dragged = false;
        self.goods.held = mode == UiMode::Menu && self.goods.here;
        if mode == UiMode::Menu && !self.goods.held {
            self.push_pulse(A, ctx);
        }
    }

    #[cfg(test)]
    pub(super) fn on_lmb_down(&mut self, mode: UiMode, x: i32, y: i32, ctx: WheelStepCtx) {
        self.on_lmb_down_norm(mode, x, y, [0.5, 0.5], ctx);
    }

    pub(super) fn on_mouse_move_with_norm(
        &mut self,
        mode: UiMode,
        x: i32,
        y: i32,
        cur_norm: [f32; 2],
    ) -> (i32, i32, bool, [f32; 2]) {
        if mode != UiMode::Map {
            return (0, 0, false, cur_norm);
        }
        self.mode = mode;
        let was_dragging = self.lmb_dragged || self.mmb_dragged;
        let mut dx = 0;
        let mut dy = 0;
        let mut moved_from_lmb = false;
        let mut step_prev_norm = cur_norm;

        if self.lmb_down {
            if !self.lmb_dragged {
                let ddx = x - self.lmb_origin.0;
                let ddy = y - self.lmb_origin.1;
                if ddx * ddx + ddy * ddy >= MAP_DRAG_THRESHOLD_SQ {
                    self.lmb_dragged = true;
                    self.lmb_last = (x, y);
                    dx += ddx;
                    dy += ddy;
                    moved_from_lmb = true;
                    step_prev_norm = self.lmb_origin_norm;
                    self.lmb_last_norm = cur_norm;
                }
            } else {
                dx += x - self.lmb_last.0;
                dy += y - self.lmb_last.1;
                self.lmb_last = (x, y);
                moved_from_lmb = true;
                step_prev_norm = self.lmb_last_norm;
                self.lmb_last_norm = cur_norm;
            }
        }

        if self.mmb_down {
            if !self.mmb_dragged {
                let ddx = x - self.mmb_origin.0;
                let ddy = y - self.mmb_origin.1;
                if ddx * ddx + ddy * ddy >= MAP_DRAG_THRESHOLD_SQ {
                    self.mmb_dragged = true;
                    self.mmb_last = (x, y);
                    if !moved_from_lmb {
                        dx += ddx;
                        dy += ddy;
                        step_prev_norm = self.mmb_origin_norm;
                    }
                    self.mmb_last_norm = cur_norm;
                }
            } else {
                if !moved_from_lmb {
                    dx += x - self.mmb_last.0;
                    dy += y - self.mmb_last.1;
                    step_prev_norm = self.mmb_last_norm;
                }
                self.mmb_last = (x, y);
                self.mmb_last_norm = cur_norm;
            }
        }

        let now_dragging = self.lmb_dragged || self.mmb_dragged;
        (dx, dy, !was_dragging && now_dragging, step_prev_norm)
    }

    #[cfg(test)]
    pub(super) fn on_mouse_move(&mut self, mode: UiMode, x: i32, y: i32) -> (i32, i32, bool) {
        let (dx, dy, started, _) = self.on_mouse_move_with_norm(mode, x, y, [0.5, 0.5]);
        (dx, dy, started)
    }

    pub(super) fn on_lmb_up(&mut self, mode: UiMode, ctx: WheelStepCtx) -> bool {
        self.swallow_entry_lmb = false;
        let was_down = std::mem::replace(&mut self.lmb_down, false);
        let was_dragged = std::mem::replace(&mut self.lmb_dragged, false);
        if mode == UiMode::Map && was_down && !was_dragged {
            self.push_pulse(A, ctx);
        }
        was_dragged && !self.mmb_dragged
    }

    pub(super) fn on_mmb_down_norm(&mut self, mode: UiMode, x: i32, y: i32, norm: [f32; 2]) {
        if mode != UiMode::Map {
            return;
        }
        self.mode = mode;
        if self.swallow_entry_mmb {
            return;
        }
        self.mmb_down = true;
        self.mmb_origin = (x, y);
        self.mmb_last = (x, y);
        self.mmb_origin_norm = norm;
        self.mmb_last_norm = norm;
        self.mmb_dragged = false;
    }

    #[cfg(test)]
    pub(super) fn on_mmb_down(&mut self, mode: UiMode, x: i32, y: i32) {
        self.on_mmb_down_norm(mode, x, y, [0.5, 0.5]);
    }

    pub(super) fn on_mmb_up(&mut self, mode: UiMode, ctx: WheelStepCtx) -> bool {
        self.swallow_entry_mmb = false;
        let was_down = std::mem::replace(&mut self.mmb_down, false);
        let was_dragged = std::mem::replace(&mut self.mmb_dragged, false);
        if mode == UiMode::Map && was_down && !was_dragged {
            self.push_pulse(X, ctx);
        }
        was_dragged && !self.lmb_dragged
    }

    /// The buttons a mouse move finds up were let go where the window did
    /// not hear of it: the drag ends, and it was no click.
    pub(super) fn lose_buttons(&mut self, lmb: bool, mmb: bool) {
        if !lmb {
            (self.lmb_down, self.lmb_dragged) = (false, false);
        }
        if !mmb {
            (self.mmb_down, self.mmb_dragged) = (false, false);
        }
    }

    pub(super) fn on_rmb_down(&mut self, mode: UiMode, ctx: WheelStepCtx) {
        if mode == UiMode::None {
            return;
        }
        self.mode = mode;
        if self.swallow_entry_rmb {
            return;
        }
        self.rmb_down = true;
        self.push_pulse(B, ctx);
    }

    pub(super) fn on_rmb_up(&mut self) {
        self.swallow_entry_rmb = false;
        self.rmb_down = false;
    }

    pub(super) fn on_xbutton_down(&mut self, mode: UiMode, button: u16, ctx: WheelStepCtx) {
        if mode == UiMode::None {
            return;
        }
        self.mode = mode;
        match button {
            1 => {
                self.xb1_down = true;
                self.push_pulse(LEFT_SHOULDER, ctx);
            }
            2 => {
                self.xb2_down = true;
                self.push_pulse(RIGHT_SHOULDER, ctx);
            }
            _ => {}
        }
    }

    pub(super) fn on_xbutton_up(&mut self, button: u16) {
        match button {
            1 => self.xb1_down = false,
            2 => self.xb2_down = false,
            _ => {}
        }
    }

    pub(super) fn queue_wheel(&mut self, mode: UiMode, delta: i16, invert: bool) {
        if mode == UiMode::None || delta == 0 {
            return;
        }
        self.mode = mode;
        let signed = if invert {
            -i32::from(delta)
        } else {
            i32::from(delta)
        };
        self.wheel_rem += signed;
        let notches = self.wheel_rem / 120;
        if notches != 0 {
            self.wheel_rem %= 120;
            self.wheel_steps = (self.wheel_steps + notches).clamp(-16, 16);
        }
    }

    pub(super) fn step(
        &mut self,
        mode: UiMode,
        ctx: WheelStepCtx,
        phys: PhysMouseButtons,
    ) -> (PadState, bool) {
        if mode == UiMode::None {
            let was_dragging = self.is_map_dragging();
            self.reset();
            return (PadState::default(), was_dragging);
        }
        let prev_dragging = self.is_map_dragging();
        // On the map a click counts when the button's message comes, which
        // may be after this poll sees the button up: the message ends it.
        if !phys.lmb {
            self.swallow_entry_lmb = false;
            if mode != UiMode::Map {
                self.lmb_down = false;
                self.lmb_dragged = false;
            }
        }
        if !phys.rmb {
            self.swallow_entry_rmb = false;
            self.rmb_down = false;
        }
        if !phys.mmb {
            self.swallow_entry_mmb = false;
            if mode != UiMode::Map {
                self.mmb_down = false;
                self.mmb_dragged = false;
            }
        }
        if !phys.xb1 {
            self.xb1_down = false;
        }
        if !phys.xb2 {
            self.xb2_down = false;
        }

        self.pulses.retain(|p| !ui_phase_ready(p.start_us, ctx));

        let mut buttons = self.pulses.iter().fold(0u32, |acc, p| acc | p.button);
        if mode == UiMode::Menu && self.lmb_down && !self.goods.held {
            buttons |= A;
        }
        if self.rmb_down {
            buttons |= B;
        }
        if self.xb1_down {
            buttons |= LEFT_SHOULDER;
        }
        if self.xb2_down {
            buttons |= RIGHT_SHOULDER;
        }

        let wheel_dir = match self.wheel_phase {
            UiWheelPhase::Idle => {
                if self.wheel_steps != 0 {
                    let positive = self.wheel_steps > 0;
                    self.wheel_steps += if positive { -1 } else { 1 };
                    self.wheel_phase = UiWheelPhase::Pulse {
                        positive,
                        start_us: ctx.now_us,
                        start_engine_ms: ctx.engine_time_ms,
                    };
                    Some(positive)
                } else {
                    None
                }
            }
            UiWheelPhase::Pulse {
                positive, start_us, ..
            } => {
                if ui_phase_ready(start_us, ctx) {
                    self.wheel_phase = UiWheelPhase::Gap {
                        positive,
                        start_us: ctx.now_us,
                        start_engine_ms: ctx.engine_time_ms,
                    };
                    None
                } else {
                    Some(positive)
                }
            }
            UiWheelPhase::Gap { start_us, .. } => {
                if ui_phase_ready(start_us, ctx) {
                    if self.wheel_steps != 0 {
                        let positive = self.wheel_steps > 0;
                        self.wheel_steps += if positive { -1 } else { 1 };
                        self.wheel_phase = UiWheelPhase::Pulse {
                            positive,
                            start_us: ctx.now_us,
                            start_engine_ms: ctx.engine_time_ms,
                        };
                        Some(positive)
                    } else {
                        self.wheel_phase = UiWheelPhase::Idle;
                        None
                    }
                } else {
                    None
                }
            }
        };

        let (mut left_trigger, mut right_trigger) = (0.0, 0.0);
        if let Some(positive) = wheel_dir {
            match mode {
                UiMode::Menu => {
                    buttons |= if positive { UP } else { DOWN };
                }
                UiMode::Map => {
                    if positive {
                        right_trigger = 1.0;
                    } else {
                        left_trigger = 1.0;
                    }
                }
                UiMode::None => {}
            }
        }

        let drag_ended = prev_dragging && !self.is_map_dragging();
        (
            PadState {
                buttons,
                left_trigger,
                right_trigger,
                ..Default::default()
            },
            drag_ended,
        )
    }
}

/// The menu/map mouse state. The poll thread and the message handlers mutate
/// it; take it through [`ui_state`] so the title-thread queries
/// (`is_map_dragging`, `is_ui_map_button_held`) read two published flags
/// instead of locking it every frame.
pub(super) static UI_STATE: Mutex<UiState> = Mutex::new(UiState {
    mode: UiMode::None,
    swallow_entry_lmb: false,
    swallow_entry_rmb: false,
    swallow_entry_mmb: false,
    lmb_down: false,
    lmb_origin: (0, 0),
    lmb_last: (0, 0),
    lmb_origin_norm: [0.5, 0.5],
    lmb_last_norm: [0.5, 0.5],
    lmb_dragged: false,
    mmb_down: false,
    mmb_origin: (0, 0),
    mmb_last: (0, 0),
    mmb_origin_norm: [0.5, 0.5],
    mmb_last_norm: [0.5, 0.5],
    mmb_dragged: false,
    rmb_down: false,
    xb1_down: false,
    xb2_down: false,
    goods: Goods::NONE,
    pulses: Vec::new(),
    wheel_rem: 0,
    wheel_steps: 0,
    wheel_phase: UiWheelPhase::Idle,
});

/// `UiState::is_map_dragging` as of the last release of [`UI_STATE`].
pub(super) static UI_MAP_DRAGGING: AtomicBool = AtomicBool::new(false);
/// `UiState::is_map_button_held` as of the last release of [`UI_STATE`].
pub(super) static UI_MAP_BUTTON_HELD: AtomicBool = AtomicBool::new(false);

/// [`UI_STATE`]'s guard. Dropping it publishes the flags the title thread
/// reads while the lock is still held, so a reader observes them in the same
/// order as the mutations that produced them.
pub(super) struct UiGuard(MutexGuard<'static, UiState>);

pub(super) fn ui_state() -> UiGuard {
    UiGuard(lock(&UI_STATE))
}

impl Deref for UiGuard {
    type Target = UiState;
    fn deref(&self) -> &UiState {
        &self.0
    }
}

impl std::ops::DerefMut for UiGuard {
    fn deref_mut(&mut self) -> &mut UiState {
        &mut self.0
    }
}

impl Drop for UiGuard {
    fn drop(&mut self) {
        UI_MAP_DRAGGING.store(self.0.is_map_dragging(), Ordering::Release);
        UI_MAP_BUTTON_HELD.store(self.0.is_map_button_held(), Ordering::Release);
        GOODS_HELD.store(self.0.goods.held, Ordering::Release);
    }
}
