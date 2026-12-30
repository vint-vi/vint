// VINT, 2026-12-30. Controller-only input disables the native mouse even when MNK is unset.
use super::*;

pub(super) const DEFAULT_MOUSE_SENS: f32 = 0.0015;
pub(super) const MIN_MOUSE_SENS: f32 = 0.00005;
pub(super) const MAX_MOUSE_SENS: f32 = 0.05;
pub(super) const DEFAULT_WHEEL_SENS: f32 = 0.008;
pub(super) const MIN_WHEEL_SENS: f32 = 0.0005;
pub(super) const MAX_WHEEL_SENS: f32 = 0.1;
pub(super) const DEFAULT_MAP_DRAG_SENS: f32 = 2.5;
pub(super) const MIN_MAP_DRAG_SENS: f32 = 0.05;
pub(super) const MAX_MAP_DRAG_SENS: f32 = 50.0;
pub(super) const MAP_DRAG_THRESHOLD_SQ: i32 = 16;
pub(super) const WHEEL_DEADZONE: f32 = 0.28;
pub(super) const WHEEL_MIN_DEFLECTION: f32 = 0.90;
pub(super) const WHEEL_MIN_PHASE_US: u64 = 45_000;
pub(super) const WHEEL_STALL_CAP_US: u64 = 500_000;
pub(super) const UI_PHASE_MIN_US: u64 = 12_000;
pub(super) const UI_PHASE_FALLBACK_US: u64 = 80_000;
pub(super) const HALF_F32_BITS: u32 = 0x3f00_0000;

pub(super) static NATIVE_MOUSE_ON: LazyLock<bool> = LazyLock::new(|| {
    typed_keys()
        && std::env::var_os("ENGINEHOOK_NATIVE_MOUSE").is_none_or(|v| v != "0")
});
pub(super) static MENU_MOUSE_ON: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("ENGINEHOOK_MENU_MOUSE").is_none_or(|v| v != "0"));
pub(super) static MOUSE_INVERT_Y: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("ENGINEHOOK_MOUSE_INVERT_Y").is_some_and(|v| v == "1"));
pub(super) static WHEEL_SCROLL_INVERT: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("ENGINEHOOK_WHEEL_SCROLL_INVERT").is_some_and(|v| v == "1"));
pub(super) static MAP_DRAG_INVERT: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("ENGINEHOOK_MAP_DRAG_INVERT").is_some_and(|v| v == "1"));
pub(super) static MOUSE_SENS_BITS: LazyLock<AtomicU32> = LazyLock::new(|| {
    let sens = std::env::var("ENGINEHOOK_MOUSE_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_MOUSE_SENS)
        .clamp(MIN_MOUSE_SENS, MAX_MOUSE_SENS);
    AtomicU32::new(sens.to_bits())
});
pub(super) static WHEEL_SENS_BITS: LazyLock<AtomicU32> = LazyLock::new(|| {
    let sens = std::env::var("ENGINEHOOK_WHEEL_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_WHEEL_SENS)
        .clamp(MIN_WHEEL_SENS, MAX_WHEEL_SENS);
    AtomicU32::new(sens.to_bits())
});
pub(super) static MAP_DRAG_SENS_BITS: LazyLock<AtomicU32> = LazyLock::new(|| {
    let sens = std::env::var("ENGINEHOOK_MAP_DRAG_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_MAP_DRAG_SENS)
        .clamp(MIN_MAP_DRAG_SENS, MAX_MAP_DRAG_SENS);
    AtomicU32::new(sens.to_bits())
});

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum WheelPhase {
    #[default]
    Idle,
    PreRelease {
        rt: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
    Pulse {
        rt: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
    Gap {
        rt: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WheelState {
    pub(super) active: bool,
    pub(super) cursor_initialized: bool,
    pub(super) cx: f32,
    pub(super) cy: f32,
    /// When the mouse last moved ([`WheelState::rest`]).
    pub(super) moved_us: u64,
    pub(super) wheel_rem: i32,
    pub(super) scroll_steps: i32,
    pub(super) phase: WheelPhase,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct RadialWheelOut {
    pub(super) right_x: f32,
    pub(super) right_y: f32,
    pub(super) lt_override: Option<f32>,
    pub(super) rt_override: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WheelStepCtx {
    pub(super) now_us: u64,
    pub(super) engine_time_ms: Option<u32>,
    pub(super) pad_delivered_ts: u64,
    pub(super) base_lt: f32,
    pub(super) base_rt: f32,
}

/// The radial-wheel state, shared by the poll thread, the message handlers
/// and the title's mouse-delta read. Take it through [`wheel_state`]: its
/// guard publishes `active` into [`WHEEL_ACTIVE`], which lets the per-frame
/// delta read skip this lock while no wheel is open.
pub(super) static WHEEL_STATE: Mutex<WheelState> = Mutex::new(WheelState {
    active: false,
    cursor_initialized: false,
    cx: 0.0,
    cy: 0.0,
    moved_us: 0,
    wheel_rem: 0,
    scroll_steps: 0,
    phase: WheelPhase::Idle,
});

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MapDragStep {
    pub prev_norm: [f32; 2],
    pub cur_norm: [f32; 2],
    pub dx_px: i32,
    pub dy_px: i32,
}

pub(super) static PAD_DELIVERED_TS: AtomicU64 = AtomicU64::new(0);
#[cfg(windows)]
pub(super) static USER_WANT_CAPTURE: AtomicBool = AtomicBool::new(true);
pub(super) static CAPTURED: AtomicBool = AtomicBool::new(false);
/// Mouse buttons that press nothing until they are let go, a bit by virtual
/// key: those held as the title took the mouse.
#[cfg(windows)]
pub(super) static MUTED_BUTTONS: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
pub(super) static GAME_HWND: AtomicUsize = AtomicUsize::new(0);
pub(super) static RAW_DX: AtomicI32 = AtomicI32::new(0);
pub(super) static RAW_DY: AtomicI32 = AtomicI32::new(0);
pub(super) static MAP_DRAG_DX: AtomicI32 = AtomicI32::new(0);
pub(super) static MAP_DRAG_DY: AtomicI32 = AtomicI32::new(0);
pub(super) static MAP_DRAG_STEP: Mutex<Option<MapDragStep>> = Mutex::new(None);
pub(super) static MAP_ZOOM_WHEEL_DELTA: AtomicI32 = AtomicI32::new(0);
pub(super) static MAP_MOUSE_CURSOR_ACTIVE: AtomicBool = AtomicBool::new(false);
pub(super) static UI_CURSOR_NX_BITS: AtomicU32 = AtomicU32::new(HALF_F32_BITS);
pub(super) static UI_CURSOR_NY_BITS: AtomicU32 = AtomicU32::new(HALF_F32_BITS);
/// The last client-space cursor position, packed by [`pack_client_xy`];
/// [`NO_CLIENT_XY`] until the first move. An atomic swap replaces a lock that
/// every mouse move took.
pub(super) static LAST_CLIENT_XY: AtomicU64 = AtomicU64::new(NO_CLIENT_XY);
/// No position yet: `(i32::MIN, i32::MIN)`, which no client cursor reaches.
pub(super) const NO_CLIENT_XY: u64 = 0x8000_0000_8000_0000;

pub(super) const fn pack_client_xy(x: i32, y: i32) -> u64 {
    (x as u32 as u64) << 32 | y as u32 as u64
}
pub(super) static MENU_HOVER_SEQ: AtomicU64 = AtomicU64::new(0);
pub(super) static MENU_HOVER_CONSUMED_SEQ: AtomicU64 = AtomicU64::new(0);
pub(super) static MAP_CURSOR_SEQ: AtomicU64 = AtomicU64::new(0);
pub(super) static MAP_CURSOR_CONSUMED_SEQ: AtomicU64 = AtomicU64::new(0);
/// `WheelState::active` as of the last release of [`WHEEL_STATE`].
pub(super) static WHEEL_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(super) struct WheelGuard(MutexGuard<'static, WheelState>);

pub(super) fn wheel_state() -> WheelGuard {
    WheelGuard(lock(&WHEEL_STATE))
}

impl Deref for WheelGuard {
    type Target = WheelState;
    fn deref(&self) -> &WheelState {
        &self.0
    }
}

impl std::ops::DerefMut for WheelGuard {
    fn deref_mut(&mut self) -> &mut WheelState {
        &mut self.0
    }
}

impl Drop for WheelGuard {
    fn drop(&mut self) {
        WHEEL_ACTIVE.store(self.0.active, Ordering::Release);
    }
}

/// The last block's delta, held for 1.5 ms: the title can pull the look delta
/// through more than one camera block in a frame, and only the first may
/// consume the raw delta; the others get the same value instead of zero.
pub(super) static BLEND_LATCH: Mutex<(usize, u64, i32, i32)> = Mutex::new((0, 0, 0, 0));
