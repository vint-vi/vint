// VINT, 2026-12-30. Support the shared pacing clocks in the native renderer.
//! VINT display timing on the native queue. The game thread still owns
//! input pacing. A render-only frame gets the existing cap after present.
//! The single outstanding present may be released by another submitter.
//! Carry the matched input with it and wait only when its copy has issued.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D12::ID3D12CommandAllocator;

use super::Mode;
use crate::error::{Error, Result, Step};
use crate::fence::{FenceTimeline, STALL_MS};
use crate::present::{lane, record};

/// A slot per swap chain, reused only after the preceding flip settled.
#[derive(Default)]
pub(in crate::present) struct Playback {
    slot: Option<Arc<Mutex<Slot>>>,
}

/// Owned by the ordered present until it is made.
pub(in crate::present) struct Timing(Arc<Mutex<Slot>>);

#[derive(Default)]
struct Slot {
    clock: Clock,
    frame: Option<Frame>,
    #[cfg(windows)]
    timer: Option<super::imp::Pacer>,
}

struct Frame {
    mode: Mode,
    generation: u32,
    output: Option<Duration>,
    simulated: Option<Simulation>,
}

struct Simulation {
    start: Instant,
    // The timeline can retain this item while waiting for a label. A strong
    // reference back to it would keep a refused queue alive forever.
    timeline: Weak<dyn FenceTimeline>,
    allocator: ID3D12CommandAllocator,
    copied: u64,
}

fn scheduled(mode: Mode, in_game: bool, minimised: bool, started: bool) -> bool {
    matches!(mode, Mode::Smooth | Mode::SmoothPlus) && in_game && !minimised && started
}

impl Playback {
    pub(in crate::present) fn schedule(
        &mut self,
        timeline: &Arc<dyn FenceTimeline>,
        allocator: &ID3D12CommandAllocator,
        copied: u64,
    ) -> Option<Timing> {
        let mode = super::mode();
        // The cap credit is consumed after the present. Do not borrow it
        // twice, or hold a frame that the render thread made by itself.
        let (generation, started) = super::DUE.snapshot();
        if !scheduled(mode, super::held_at_start(), super::held_minimised(), started) {
            self.slot = None;
            return None;
        }
        let output = super::cap_period_ns().map(|ns| Duration::from_nanos(ns as u64));
        let simulated = if mode == Mode::SmoothPlus {
            record::started().map(|start| Simulation {
                start, timeline: Arc::downgrade(timeline), allocator: allocator.clone(), copied,
            })
        } else {
            None
        };
        let slot = self.slot.get_or_insert_with(Default::default);
        slot.lock().unwrap_or_else(PoisonError::into_inner).frame = Some(Frame { mode, generation, output, simulated });
        Some(Timing(slot.clone()))
    }
}

fn refuse(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Present, shape }
}

impl Timing {
    pub(in crate::present) fn wait(self) -> Result<()> {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let frame = slot.frame.take().ok_or_else(|| refuse("present-pacing-frame"))?;
        // A queued frame can span a load or minimisation. No extra hold.
        if !super::held_at_start() || super::held_minimised()
            || super::mode() != frame.mode || super::DUE.snapshot().0 != frame.generation
        {
            slot.clock = Clock::default();
            return Ok(());
        }
        let start = if let Some(sim) = frame.simulated {
            let timeline = sim.timeline.upgrade().ok_or_else(|| refuse("present-pacing-timeline"))?;
            lane::wait_copied(&*timeline, &sim.allocator, sim.copied, STALL_MS)?;
            enginehook_telemetry::count!(super::PLUS_FRAMES);
            Some(sim.start)
        } else {
            // As on regular VINT, a picture without a simulation timestamp
            // uses Smooth. Never substitute the most recent unrelated tick.
            if frame.mode == Mode::SmoothPlus {
                enginehook_telemetry::count!(super::NO_INPUT_MARK);
                enginehook_telemetry::once! {
                    tracing::info!("present: Smooth+ uses Smooth for a picture without a matched simulation start");
                }
            }
            enginehook_telemetry::count!(super::SMOOTH_FRAMES);
            None
        };
        let ready = Instant::now();
        let due = slot.clock.due(ready, frame.output, start);
        if due > ready {
            enginehook_telemetry::count!(super::DISPLAY_HOLDS);
            use enginehook_telemetry::hitch::{On, waiting};
            let _waiting = waiting(On::Pace, "present/display-deadline", 0);
            #[cfg(windows)]
            slot.timer.get_or_insert_with(|| super::imp::Pacer::new(0)).until(due).map_err(refuse)?;
            slot.clock.held = ready.elapsed();
        }
        Ok(())
    }
}

#[derive(Default)]
struct Clock {
    smooth: vint_pacing::smooth::Clock,
    motion: vint_pacing::motion::Clock,
    last: Option<Instant>,
    held: Duration,
    stream: Option<(Option<Duration>, bool)>,
}

impl Clock {
    fn due(&mut self, ready: Instant, output: Option<Duration>, start: Option<Instant>) -> Instant {
        let stream = (output, start.is_some());
        if self.stream != Some(stream) {
            *self = Self { stream: Some(stream), ..Self::default() };
        }
        let previous = self.last.replace(ready);
        let elapsed = previous.map_or(Duration::from_micros(16_667), |last| ready.saturating_duration_since(last));
        if elapsed > Duration::from_millis(250) {
            *self = Self { stream: Some(stream), last: Some(ready), ..Self::default() };
            return ready;
        }
        // The native direct queue cannot pass an outstanding DXGI call.
        // Do not learn time spent holding it as extra rendering work.
        let held = std::mem::take(&mut self.held);
        if let Some(start) = start {
            let blocked = previous.map_or(Duration::ZERO, |last| (last + held).saturating_duration_since(start.max(last)));
            self.motion.due(start, ready, blocked).unwrap_or(ready)
        } else {
            self.smooth.paced(ready, elapsed.saturating_sub(held), true, output)[0]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn only_visible_game_pictures_with_a_tick_use_the_display_clock() {
        for mode in [Mode::EngineHook, Mode::Immediate, Mode::Smooth, Mode::SmoothPlus] {
            assert!(!scheduled(mode, false, false, true));
            assert!(!scheduled(mode, true, true, true));
            assert!(!scheduled(mode, true, false, false));
            assert_eq!(scheduled(mode, true, false, true), matches!(mode, Mode::Smooth | Mode::SmoothPlus));
        }
    }

    #[test]
    fn smooth_keeps_phase_and_forgets_the_old_cap_after_a_change_or_stall() {
        let mut clock = Clock::default();
        let t = Instant::now();
        assert_eq!(clock.due(t, Some(ms(20)), None), t + ms(10));
        assert_eq!(clock.due(t + ms(24), Some(ms(20)), None), t + ms(30));
        assert_eq!(clock.due(t + ms(40), Some(ms(10)), None), t + ms(45));
        assert_eq!(clock.due(t + ms(400), Some(ms(10)), None), t + ms(400));
        assert_eq!(clock.due(t + ms(410), None, None), t + ms(410) + Duration::from_micros(16_667) / 2);
    }

    #[test]
    fn smooth_plus_uses_the_matched_start_and_only_holds_until_the_reserve() {
        let t = Instant::now();
        let mut clock = Clock::default();
        assert_eq!(clock.due(t + ms(20), None, Some(t)), t + ms(20));
        assert_eq!(clock.due(t + ms(35), None, Some(t + ms(20))), t + ms(40));
        assert_eq!(clock.due(t + ms(68), None, Some(t + ms(40))), t + ms(68));
        // No game tick owns this picture. It must not advance the motion clock.
        assert!(clock.due(t + ms(80), None, None) > t + ms(80));
        assert_eq!(clock.due(t + ms(100), None, Some(t + ms(84))), t + ms(100));
    }

    #[test]
    fn a_slow_frame_cannot_turn_into_a_long_hold_of_the_direct_queue() {
        let t = Instant::now();
        for output in [None, Some(ms(8)), Some(ms(50))] {
            for plus in [false, true] {
                let mut clock = Clock::default();
                let mut at = t;
                for step in [16, 15, 120, 3, 245, 2, 10_000, 1, 13, 1] {
                    let ready = at + ms(step);
                    let due = clock.due(ready, output, plus.then_some(at));
                    let bound = if plus { vint_pacing::motion::HOLD } else { ms(32) };
                    assert!(due >= ready && due <= ready + bound);
                    if step > 250 {
                        assert_eq!(due, ready);
                    }
                    clock.held = due - ready;
                    at = due;
                }
            }
        }
    }

    #[test]
    fn the_prior_hold_is_excluded_only_where_it_overlaps_the_simulated_frame() {
        let t = Instant::now();
        let mut clock = Clock::default();
        for i in 0..30 {
            let start = t + ms(20 * i);
            clock.due(start + ms(23), None, Some(start));
            clock.held = ms(5);
        }
        // The preceding picture was ready 3 ms after this tick began.
        // Only its 5 ms hold is excluded from the 23 ms sample.
        clock.due(t + ms(620), None, Some(t + ms(600)));
        assert_eq!(clock.motion.current_reserve(), Some(ms(18)));
    }
}
