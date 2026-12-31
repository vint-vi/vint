// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
// VINT, 2026-12-30. Support the shared pacing clocks in the native renderer.
//! The frame limiter: one frame per period of the user's frame cap.
//!
//! One schedule, two places, never both on a frame:
//!
//! - **the start of a game frame** ([`frame_start`]), before the title reads its
//!   input: every frame of the game, once a session runs and no loading screen
//!   shows. AMD Anti-Lag 2, when on, makes its own delay there;
//! - **after a present** ([`pace`]): the start-up, the menus before the game and
//!   the loading screens, whose frames the render thread makes alone (up to
//!   3133 a second on a black loading frame, measured without a hold). In the
//!   game too, for the frames the render thread makes alone while the title works
//!   on one long tick: one started frame lets one present pass ([`DUE`]).
//!
//! [`set_in_game`] and [`set_loading_screens`] say which one holds. The title's
//! own limiter runs at its ceiling and holds nothing (`policy/frame-cap`).
//!
//! The period is asked every frame ([`set_period_source`]): a cap chosen in the
//! menu holds from the next frame on. The wait is a high-resolution waitable
//! timer for all but the last [`SPIN_NS`], then a short spin on the clock (an OS
//! without that timer is refused by name, [`TIMER_MISSING`]), against an
//! absolute deadline. EngineHook restarts when more than one period late.
//! VINT uses its even interval rule in play. Smooth and Smooth+ separately
//! schedule the display of a started frame at the ordered DXGI call.
//! See [`playback`] for the distinction between the cap and these deadlines.
//!
//! Loading screens hold at [`LOADING_FPS`] or the cap, the slower, to leave the
//! CPU and the GPU to the load. So does a minimised window, whose frames nobody
//! sees: a flip-model swap chain never answers `DXGI_STATUS_OCCLUDED`, so the
//! window's own `WM_SIZE` is the fact ([`set_window_minimised`]). The benchmark
//! measures in any window and takes that one off ([`never_hold_minimised`]).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

pub(super) mod playback;

/// The backend's scheduling choice. Independent of V-sync and frame rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    EngineHook,
    Immediate,
    Smooth,
    SmoothPlus,
}

static MODE: OnceLock<fn() -> Mode> = OnceLock::new();

/// Installed beside the period source. Read on each tick and each present.
pub fn set_mode_source(source: fn() -> Mode) {
    MODE.get_or_init(|| source);
}

fn mode() -> Mode {
    MODE.get().map_or(Mode::EngineHook, |read| read())
}

/// What is left to the spin: the timer wakes this long before the deadline.
pub const SPIN_NS: i64 = 300_000;

enginehook_telemetry::counters! {
    // Frames held after their present, and at their start.
    pub PACED_FRAMES = "present/host-paced-frames";
    pub TICK_HOLDS = "present/tick-holds";
    pub SMOOTH_FRAMES = "present/smooth-frames";
    pub PLUS_FRAMES = "present/smooth-plus-frames";
    pub NO_INPUT_MARK = "present/smooth-plus-no-input";
    pub DISPLAY_HOLDS = "present/display-holds";
    pub PACER_RESYNCS = "present/host-pacer-resyncs";
    pub LOADING_CAPPED_FRAMES = "present/loading-capped-frames";
    pub MINIMISED_CAPPED_FRAMES = "present/minimised-capped-frames";
}

/// A frame was to be held before the period's source was set (boot order).
pub const CAP_MISSING: &str = "present-pacer-cap-missing";
/// The OS refused the high-resolution waitable timer (Windows 10 1803 has
/// it): a capped frame is never held by a spin of the whole period.
pub const TIMER_MISSING: &str = "present-pacer-timer-missing";
/// The timer could not be armed or waited for.
pub const TIMER_ARM: &str = "present-pacer-timer-arm";

/// Nanoseconds between two frames now; `None`: no cap. Asked every frame.
pub type PeriodSource = fn() -> Option<i64>;

static SOURCE: OnceLock<PeriodSource> = OnceLock::new();
/// The cap while the title's loading screens are active, or its window is
/// minimised.
pub const LOADING_FPS: u32 = 30;
const LOADING_PERIOD_NS: i64 = 1_000_000_000 / LOADING_FPS as i64;
/// The engine's loading-screen context is not none (written by its hook).
static LOADING: AtomicBool = AtomicBool::new(false);
/// The title's state is the game (written at the start of each of its updates).
static IN_GAME: AtomicBool = AtomicBool::new(false);
/// Game frames whose start was held and that were not presented yet, at most
/// [`DUE_MOST`]: their presents pass. With none left, the render thread is
/// showing frames alone, and its present is held.
static DUE: Credits = Credits(AtomicU32::new(0));
/// More than the frames the title has under way between their start and their
/// present, so that a late one always finds its own.
const DUE_MOST: u32 = 3;

/// Two low bits count started frames. The remaining bits identify a period
/// of play, so a tick crossing a loading screen cannot credit a later game.
struct Credits(AtomicU32);

impl Credits {
    fn transition(&self, state: &AtomicBool, next: bool, mode: Mode) {
        if mode == Mode::EngineHook {
            state.store(next, Ordering::Release);
        } else if state.swap(next, Ordering::AcqRel) != next {
            let _ = self.0.try_update(Ordering::AcqRel, Ordering::Acquire, |word| {
                Some((word & !DUE_MOST).wrapping_add(DUE_MOST + 1))
            });
        }
    }

    fn snapshot(&self) -> (u32, bool) {
        let word = self.0.load(Ordering::Acquire);
        (word & !DUE_MOST, word & DUE_MOST != 0)
    }

    fn started(&self, generation: u32) {
        let _ = self.0.try_update(Ordering::AcqRel, Ordering::Acquire, |word| {
            (word & !DUE_MOST == generation && word & DUE_MOST < DUE_MOST).then(|| word + 1)
        });
    }

    fn take(&self) -> bool {
        self.0.try_update(Ordering::AcqRel, Ordering::Acquire, |word| (word & DUE_MOST != 0).then(|| word - 1)).is_ok()
    }
}

/// The title window is minimised (written by the lane's window watch).
static MINIMISED: AtomicBool = AtomicBool::new(false);
/// A minimised window is held ([`never_hold_minimised`]).
static MINIMISED_HOLDS: AtomicBool = AtomicBool::new(true);
/// Says where the cap comes from, once, at boot, before the title presents; a
/// second call keeps the first.
pub fn set_period_source(source: PeriodSource) {
    SOURCE.get_or_init(|| source);
}

/// The user's cap now, in nanoseconds a frame; `None`: no cap.
pub fn cap_period_ns() -> Option<i64> {
    SOURCE.get().and_then(|source| source()).filter(|&ns| ns > 0)
}

/// The title updates its state: `in_game` = the one whose update is the game's
/// tick. Called at the start of each update.
pub fn set_in_game(in_game: bool) {
    DUE.transition(&IN_GAME, in_game, mode());
}

/// Whether the start of the frame holds it, and not its present.
pub(super) fn held_at_start() -> bool {
    IN_GAME.load(Ordering::Acquire) && !LOADING.load(Ordering::Acquire)
}

/// The engine's loading-screen context changed: `active` = not none. Called
/// by the hook on the engine's context setter, after the setter ran.
pub fn set_loading_screens(active: bool) {
    DUE.transition(&LOADING, active, mode());
    crate::machine::memory::shared_ledger::loading(active);
}

/// Whether the engine shows loading screens now ([`set_loading_screens`]).
pub fn loading_screens() -> bool {
    LOADING.load(Ordering::Relaxed)
}

/// The title window was minimised (`true`) or shown again: its `WM_SIZE`,
/// from the lane's window watch, or its state when the watch began.
pub fn set_window_minimised(minimised: bool) {
    MINIMISED.store(minimised, Ordering::Release);
}

/// Whether the title window is minimised now ([`set_window_minimised`]).
pub fn window_minimised() -> bool {
    MINIMISED.load(Ordering::Relaxed)
}

/// For the rest of this process a minimised window runs as when shown.
pub fn never_hold_minimised() {
    MINIMISED_HOLDS.store(false, Ordering::Release);
}

/// Whether a minimised window holds the presents now.
pub(super) fn held_minimised() -> bool {
    MINIMISED.load(Ordering::Acquire) && MINIMISED_HOLDS.load(Ordering::Acquire)
}

/// The period a frame is held to: the cap `base`, or the loading screens' while
/// `held` (they are active, or the window is minimised), the longer. Pure.
pub fn effective_period_ns(base: Option<i64>, held: bool) -> Option<i64> {
    if held { Some(base.map_or(LOADING_PERIOD_NS, |ns| ns.max(LOADING_PERIOD_NS))) } else { base }
}

/// The whole number of frames per second that `period` is, for a driver that
/// takes no other; `None` for a fractional cap. A whole cap's period is cut to
/// a nanosecond, so the last thousandth is rounded.
fn whole_fps(period: i64) -> Option<u32> {
    let thousandths = (1_000_000_000_000 + period / 2) / period;
    (thousandths % 1000 == 0).then_some((thousandths / 1000) as u32)
}

pub use vint_pacing::enginehook::{Deadline, Step};

/// VINT's even frame clock (vint-gpu/src/frame.rs). Small wake-up errors
/// stay on the grid. A missed frame rebases the next interval on the actual
/// start, so it cannot be followed by a short catch-up frame.
enum Cap {
    EngineHook(Deadline),
    Even { period: i64, last: i64 },
}

impl Cap {
    fn step(&mut self, now: i64, period: i64, even: bool) -> Step {
        if !even {
            if let Self::EngineHook(clock) = self {
                return clock.step_at(now, period);
            }
            let mut clock = Deadline::new(period);
            let step = clock.step(now);
            *self = Self::EngineHook(clock);
            return step;
        }
        let deadline = match self {
            Self::Even { period: old, last } if *old == period => *last + period,
            _ => now,
        };
        *self = Self::Even { period, last: deadline };
        Step { deadline, wait: (deadline - now).max(0), resynced: false }
    }

    fn began(&mut self, now: i64) {
        if let Self::Even { last, .. } = self
            && now - *last >= 2_000_000
        {
            *last = now;
            enginehook_telemetry::count!(PACER_RESYNCS);
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer,
        WaitForSingleObject,
    };
    use windows::core::PCWSTR;

    /// `TIMER_ALL_ACCESS`.
    const TIMER_ALL_ACCESS: u32 = 0x1F_0003;

    pub(super) struct Pacer {
        base: Instant,
        deadline: Cap,
        /// The high-resolution timer; `None` when the OS refuses it (pre
        /// Windows 10 1803): a frame that has to wait is then refused by
        /// name ([`TIMER_MISSING`]).
        pub(super) timer: Option<HANDLE>,
    }

    // SAFETY: the timer handle is a kernel handle used under the mutex.
    unsafe impl Send for Pacer {}

    impl Pacer {
        pub(super) fn new(period: i64) -> Self {
            // SAFETY: plain Win32 call, no name, default security.
            let timer = unsafe {
                CreateWaitableTimerExW(
                    None,
                    PCWSTR::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            }
            .ok();
            Pacer { base: Instant::now(), deadline: Cap::EngineHook(Deadline::new(period)), timer }
        }

        fn now(&self) -> i64 {
            self.base.elapsed().as_nanos() as i64
        }

        pub(super) fn pace(&mut self, period: i64) -> Result<(), &'static str> {
            let even = mode() != Mode::EngineHook && held_at_start() && !held_minimised();
            let step = self.deadline.step(self.now(), period, even);
            if step.resynced {
                enginehook_telemetry::count!(PACER_RESYNCS);
            }
            use enginehook_telemetry::hitch::{On, waiting};
            let _waiting = waiting(On::Pace, "present/frame-cap", 0);
            self.wait(step.deadline, step.wait)?;
            if even {
                self.deadline.began(self.now());
            }
            Ok(())
        }

        /// Dedicated display timer. Never hold the pre-input timer's lock
        /// during an ordered present or move its next deadline.
        pub(super) fn until(&self, due: Instant) -> Result<(), &'static str> {
            let deadline = due.saturating_duration_since(self.base).as_nanos() as i64;
            self.wait(deadline, deadline - self.now())
        }

        fn wait(&self, deadline: i64, wait: i64) -> Result<(), &'static str> {
            if wait > SPIN_NS {
                let timer = self.timer.ok_or(TIMER_MISSING)?;
                // Relative due time, negative, in 100 ns units.
                let due = -((wait - SPIN_NS) / 100).max(1);
                // SAFETY: a live timer handle owned by this struct.
                unsafe { SetWaitableTimer(timer, &due, 0, None, None, false) }.map_err(|_| TIMER_ARM)?;
                // SAFETY: as above.
                if unsafe { WaitForSingleObject(timer, INFINITE) } != WAIT_OBJECT_0 {
                    return Err(TIMER_ARM);
                }
            }
            // At most `SPIN_NS` is left (the timer woke that early).
            while self.now() < deadline {
                std::hint::spin_loop();
            }
            Ok(())
        }
    }

    impl Drop for Pacer {
        fn drop(&mut self) {
            if let Some(timer) = self.timer.take() {
                // SAFETY: the handle created in `new`.
                let _ = unsafe { CloseHandle(timer) };
            }
        }
    }
}

#[cfg(windows)]
static PACER: OnceLock<Mutex<imp::Pacer>> = OnceLock::new();

fn hold(period: i64) -> Result<(), &'static str> {
    #[cfg(windows)]
    {
        let since = Instant::now();
        let pacer = PACER.get_or_init(|| Mutex::new(imp::Pacer::new(period)));
        pacer.lock().unwrap_or_else(PoisonError::into_inner).pace(period)?;
        super::record::held(since.elapsed().as_micros() as u64);
    }
    #[cfg(not(windows))]
    let _ = period;
    Ok(())
}

// The user cap is expressed in displayed pictures per second. Only
// an actual extra flip earns a second period at the next simulation.
fn render_period(output: Option<i64>, minimised: bool, generated: bool) -> Option<i64> {
    let paired = generated && !minimised;
    effective_period_ns(output.map(|ns| if paired { ns.saturating_mul(2) } else { ns }), minimised)
}

pub(super) fn can_generate() -> bool {
    held_at_start() && !window_minimised() && DUE.snapshot().1
}

/// A frame of the game is about to start and read its input: holds it to the
/// cap, and gives AMD Anti-Lag 2 its delay when it is on. The driver's own
/// limiter then holds a cap it can take, and this one is silent. Nothing when
/// a loading screen shows: its presents are held ([`pace`]).
pub fn frame_start() -> Result<(), &'static str> {
    let generation = DUE.snapshot().0;
    if !held_at_start() {
        return Ok(());
    }
    if SOURCE.get().is_none() {
        return Err(CAP_MISSING);
    }
    let minimised = held_minimised();
    let period = render_period(cap_period_ns(), minimised, crate::framegen::active());
    if minimised {
        enginehook_telemetry::count!(MINIMISED_CAPPED_FRAMES);
    }
    let by_driver = crate::antilag::limit(period.and_then(whole_fps));
    if let Some(period) = period
        && !by_driver
    {
        enginehook_telemetry::count!(TICK_HOLDS);
        hold(period)?;
    }
    crate::antilag::tick();
    DUE.started(generation);
    Ok(())
}

/// Takes the start of one game frame for its present; `false`: none is left.
fn take_due() -> bool {
    DUE.take()
}

/// Holds the calling thread after a shown present, when no start of a frame did
/// ([`frame_start`]); returns at once without a cap. Before
/// [`set_period_source`] it answers [`CAP_MISSING`] (the caller stops by name).
pub fn pace() -> Result<(), &'static str> {
    if held_at_start() && take_due() {
        return Ok(());
    }
    if SOURCE.get().is_none() {
        return Err(CAP_MISSING);
    }
    let loading = LOADING.load(Ordering::Acquire);
    let minimised = held_minimised();
    let Some(period) = effective_period_ns(cap_period_ns(), loading || minimised) else { return Ok(()) };
    if loading {
        enginehook_telemetry::count!(LOADING_CAPPED_FRAMES);
    } else if minimised {
        enginehook_telemetry::count!(MINIMISED_CAPPED_FRAMES);
    }
    enginehook_telemetry::count!(PACED_FRAMES);
    hold(period)
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: i64 = 1_000_000_000 / 30;

    #[test]
    fn only_real_pairs_double_the_input_period_including_odd_output_caps() {
        let odd = 1_000_000_000 / 119;
        assert_eq!(render_period(Some(odd), false, true), Some(2 * odd));
        assert_eq!(render_period(Some(odd), false, false), Some(odd));
        assert_eq!(render_period(Some(odd), true, true), Some(LOADING_PERIOD_NS));
        assert_eq!(render_period(None, false, true), None);
        assert_eq!(whole_fps(2 * odd), None, "Anti-Lag accepts only whole rates");
    }

    #[test]
    fn only_vint_expires_starts_across_menus_and_loads() {
        for mode in [Mode::EngineHook, Mode::Immediate, Mode::Smooth, Mode::SmoothPlus] {
            let credits = Credits(AtomicU32::new(0));
            let game = AtomicBool::new(true);
            let loading = AtomicBool::new(false);
            let (old, _) = credits.snapshot();
            credits.started(old);
            credits.transition(&game, true, mode);
            assert_eq!(credits.snapshot(), (old, true), "another update in play");
            credits.transition(&loading, true, mode);
            credits.transition(&loading, false, mode);
            credits.started(old); // An in-flight pre-input hold returned after the load.
            assert_eq!(credits.take(), mode == Mode::EngineHook);
            assert_eq!(credits.take(), mode == Mode::EngineHook);
            assert!(!credits.take());
            credits.started(credits.snapshot().0);
            credits.transition(&game, false, mode);
            credits.transition(&game, true, mode);
            assert_eq!(credits.take(), mode == Mode::EngineHook);
            credits.started(credits.snapshot().0);
            assert!(credits.take());
            assert!(!credits.take());
        }
    }

    #[test]
    fn even_cap_rebases_late_frames_without_changing_enginehook() {
        let mut cap = Cap::EngineHook(Deadline::new(P));
        assert_eq!(cap.step(0, P, false).wait, 0);
        assert_eq!(cap.step(P + P / 2, P, false).deadline, P);
        assert_eq!(cap.step(P + P / 2, P, false).deadline, 2 * P);

        let start = 4 * P;
        assert_eq!(cap.step(start, P, true).wait, 0);
        cap.began(start + 100_000);
        assert_eq!(cap.step(start + 1_000_000, P, true).deadline, start + P);
        cap.began(start + P + 2_000_000);
        let late = start + P + 2_000_000;
        assert_eq!(cap.step(late, P, true).deadline, late + P);
        assert_eq!(cap.step(late + P, P / 2, true).wait, 0);
        assert_eq!(cap.step(late + P + 1, P, false).wait, 0);
    }

    #[test]
    fn the_first_frame_starts_the_schedule_without_waiting() {
        let mut d = Deadline::new(P);
        let s = d.step(1_000);
        assert_eq!((s.deadline, s.wait, s.resynced), (1_000, 0, false));
    }

    #[test]
    fn deadlines_advance_by_the_period_with_no_drift() {
        let mut d = Deadline::new(P);
        let t0 = 5_000_000;
        d.step(t0);
        // Frames finishing at jittered times inside each period never move the
        // deadline off the t0 + k*P grid.
        for k in 1..=1000i64 {
            let now = t0 + (k - 1) * P + 1_000_000 + (k % 7) * 100_000;
            let s = d.step(now);
            assert_eq!(s.deadline, t0 + k * P);
            assert_eq!(s.wait, s.deadline - now);
            assert!(!s.resynced);
        }
    }

    #[test]
    fn a_late_frame_within_one_period_catches_up_silently() {
        let mut d = Deadline::new(P);
        d.step(0);
        // 1.5 periods late: still not "more than one frame behind".
        let s = d.step(P + P / 2);
        assert_eq!((s.deadline, s.wait, s.resynced), (P, 0, false));
        // The next deadline stays on the grid: 2P, 0.5P ahead of now.
        let s = d.step(P + P / 2);
        assert_eq!((s.deadline, s.resynced), (2 * P, false));
    }

    #[test]
    fn more_than_one_frame_behind_resyncs_without_a_burst() {
        let mut d = Deadline::new(P);
        d.step(0);
        let now = 10 * P;
        let s = d.step(now);
        assert!(s.resynced);
        assert_eq!((s.deadline, s.wait), (now, 0));
        // After the resync the grid restarts at `now`.
        let s = d.step(now + P / 2);
        assert_eq!((s.deadline, s.wait, s.resynced), (now + P, now + P - (now + P / 2), false));
    }

    #[test]
    fn a_driver_takes_only_a_whole_cap() {
        for fps in [20, 30, 59, 60, 141, 144, 240, 999, 1000] {
            assert_eq!(whole_fps(1_000_000_000 / fps), Some(fps as u32));
        }
        // 59.94, 71.991, and 60 with V-sync half a thousandth under it.
        for ns in [16_683_350, 13_890_625, 16_675_000] {
            assert_eq!(whole_fps(ns), None, "{ns}");
        }
    }

    #[test]
    fn a_fast_producer_is_held_to_the_cap() {
        // A black loading frame every 0.32 ms (3133 fps) at cap 60: every
        // deadline sits one period after the last, so the presents never
        // beat the cap.
        let p = 1_000_000_000 / 60;
        let mut d = Deadline::new(p);
        let mut now = 0i64;
        let mut last = None;
        for _ in 0..500 {
            let s = d.step(now);
            if let Some(last) = last {
                assert_eq!(s.deadline - last, p);
            }
            last = Some(s.deadline);
            now = s.deadline + 320_000;
        }
    }

    #[test]
    fn frames_already_at_the_cap_never_wait() {
        // Engine-paced frames (its limiter on another thread) arriving at or
        // after the grid: no host wait, no added latency.
        let mut d = Deadline::new(P);
        d.step(0);
        for k in 1..=200i64 {
            let s = d.step(k * P + (k % 5) * 50_000);
            assert_eq!(s.wait, 0, "frame {k}");
        }
    }

    #[test]
    fn loading_screens_hold_to_min_of_the_cap_and_30() {
        let p = |fps: i64| Some(1_000_000_000 / fps);
        // Off: the user cap as set.
        assert_eq!(effective_period_ns(p(120), false), p(120));
        assert_eq!(effective_period_ns(None, false), None);
        // On: 30 fps or slower.
        assert_eq!(effective_period_ns(p(120), true), p(30));
        assert_eq!(effective_period_ns(p(240), true), p(30));
        assert_eq!(effective_period_ns(None, true), p(30));
        assert_eq!(effective_period_ns(p(30), true), p(30));
        assert_eq!(effective_period_ns(p(20), true), p(20));
    }

    /// The tests that change this process's state go one at a time.
    static STATE: Mutex<()> = Mutex::new(());
    /// The cap of this process's tests, in nanoseconds; 0: none.
    static CAP: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

    fn the_cap() -> Option<i64> {
        Some(CAP.load(Ordering::Relaxed)).filter(|&ns| ns != 0)
    }

    /// The time two calls take: one period, when the caller is held.
    fn two(call: fn() -> Result<(), &'static str>) -> i64 {
        let start = Instant::now();
        for _ in 0..2 {
            assert_eq!(call(), Ok(()));
        }
        start.elapsed().as_nanos() as i64
    }

    #[test]
    fn a_minimised_window_is_told_and_untold() {
        let _state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(!window_minimised());
        set_window_minimised(true);
        assert!(window_minimised() && held_minimised());
        never_hold_minimised();
        assert!(window_minimised() && !held_minimised(), "told, but not held in the benchmark");
        MINIMISED_HOLDS.store(true, Ordering::Release);
        set_window_minimised(false);
        assert!(!window_minimised() && !held_minimised());
    }

    #[test]
    fn a_new_period_restarts_the_schedule_without_a_burst() {
        let fast = 1_000_000_000 / 120;
        let mut d = Deadline::new(fast);
        d.step_at(0, fast);
        let s = d.step_at(fast / 2, fast);
        assert_eq!(s.deadline, fast);
        // Loading screens start: the first frame at 30 starts a new grid.
        let now = fast + 1_000;
        let s = d.step_at(now, P);
        assert_eq!((s.deadline, s.wait, s.resynced), (now, 0, false));
        let s = d.step_at(now + 1_000_000, P);
        assert_eq!(s.deadline, now + P);
        // And back to the user cap: again a fresh grid, never a catch-up.
        let later = now + 5 * P;
        let s = d.step_at(later, fast);
        assert_eq!((s.deadline, s.wait), (later, 0));
    }

    /// Without the OS timer a frame that must wait is refused by name; a
    /// frame already due (the first, a late one) needs no timer.
    #[cfg(windows)]
    #[test]
    fn a_wait_without_the_timer_is_refused_by_name() {
        let mut pacer = imp::Pacer::new(P);
        if let Some(timer) = pacer.timer.take() {
            // SAFETY: the handle `new` made, closed once (the field is empty).
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(timer) };
        }
        assert_eq!(pacer.pace(P), Ok(()), "the first frame starts the schedule");
        assert_eq!(pacer.pace(P), Err(TIMER_MISSING));
    }

    /// One limiter: the frame's start holds in game, the present elsewhere and
    /// where no frame was started, and a new cap holds from the next frame on.
    #[cfg(windows)]
    #[test]
    fn the_start_holds_in_game_and_the_present_elsewhere() {
        let _state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        const EARLY: i64 = 1_000_000;
        assert_eq!(cap_period_ns(), None);
        assert_eq!(pace(), Err(CAP_MISSING), "no source yet");
        set_period_source(the_cap);
        assert!(two(pace) < LOADING_PERIOD_NS / 2, "no cap, no hold");
        assert_eq!(cap_period_ns(), None);

        // Before the game: the present, at the cap of now.
        CAP.store(50_000_000, Ordering::Relaxed);
        assert!(two(pace) >= 50_000_000 - EARLY);
        assert!(two(frame_start) < 25_000_000, "not the game's");
        CAP.store(20_000_000, Ordering::Relaxed);
        assert!(two(pace) >= 20_000_000 - EARLY);

        // In the game: its start, and never the present.
        set_in_game(true);
        CAP.store(50_000_000, Ordering::Relaxed);
        assert!(two(frame_start) >= 50_000_000 - EARLY);
        assert!(two(pace) < 25_000_000, "each present has its start");
        // One long tick: the render thread's own frames are held.
        assert!(two(pace) >= 50_000_000 - EARLY, "presents without a start");
        // Starts without a present are not saved up for later.
        CAP.store(1_000_000, Ordering::Relaxed);
        for _ in 0..10 {
            assert_eq!(frame_start(), Ok(()));
        }
        assert_eq!(DUE.0.load(Ordering::Relaxed) & DUE_MOST, DUE_MOST);
        while take_due() {}

        // A loading screen in the game: the present again, without a cap too.
        set_loading_screens(true);
        CAP.store(0, Ordering::Relaxed);
        assert!(two(frame_start) < LOADING_PERIOD_NS / 2);
        assert!(two(pace) >= LOADING_PERIOD_NS - EARLY);
        set_loading_screens(false);
        assert!(two(frame_start) < LOADING_PERIOD_NS / 2);

        // A cap of no time is none.
        CAP.store(-5, Ordering::Relaxed);
        assert_eq!(cap_period_ns(), None);
        set_in_game(false);
    }
}
