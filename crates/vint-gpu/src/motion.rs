//! Smooth+: each picture is shown a slowly changing reserve after the game
//! began simulating it. The title moves its world by the time between those
//! starts, so equal spacing here makes motion on screen follow the clock even
//! while the frame rate drifts. It needs no frame rate cap.
//!
//! A start is followed to its present: the update thread ticks, the render
//! thread begins that frame and posts its token item, the submit thread's
//! origin wait makes the token, and the present's plane carries the token.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// One simulated frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Start {
    id: u64,
    pub(crate) at: Instant,
    /// The title's own step in seconds as the tick began and as it returned
    /// (traces only, else 0): which one covers this frame is not known.
    steps: [f32; 2],
}

struct Track {
    ticks: VecDeque<(Start, bool)>,
    /// The newest tick a render frame took, so none is taken twice.
    taken: u64,
    next: u64,
    /// Render frames whose token is still to be made.
    posted: VecDeque<Option<Start>>,
    tokens: VecDeque<(u64, Option<Start>)>,
    /// What the title presents now.
    shown: Option<Start>,
}

static TRACK: Mutex<Track> = Mutex::new(Track::new());
/// The title's timer step (a float), where a trace was asked for.
static STEP: AtomicUsize = AtomicUsize::new(0);

fn track() -> MutexGuard<'static, Track> {
    TRACK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the title's step for `VINT_PACE_TRACE=1`.
///
/// # Safety
/// `address` is an aligned float that stays readable for the process.
pub unsafe fn watch_step(address: usize) {
    STEP.store(address, Relaxed);
}

pub fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(feature = "bench")
        && *ON.get_or_init(|| std::env::var_os("VINT_PACE_TRACE").is_some_and(|v| v == "1"))
}

fn step() -> f32 {
    match STEP.load(Relaxed) {
        0 => 0.0,
        // SAFETY: `watch_step`'s promise.
        at => unsafe { (at as *const f32).read_volatile() },
    }
}

impl Track {
    const fn new() -> Self {
        Track {
            ticks: VecDeque::new(),
            taken: 0,
            next: 0,
            posted: VecDeque::new(),
            tokens: VecDeque::new(),
            shown: None,
        }
    }

    fn begin(&mut self, at: Instant, step: f32) {
        self.next += 1;
        if self.ticks.len() == 4 {
            self.ticks.pop_front();
        }
        let start = Start {
            id: self.next,
            at,
            steps: [step, 0.0],
        };
        self.ticks.push_back((start, false));
    }

    fn end(&mut self, step: f32) {
        if let Some((start, ended)) = self.ticks.back_mut() {
            start.steps[1] = step;
            *ended = true;
        }
    }

    /// A tick waits for the render thread before it builds its draws. So the
    /// render thread begins the newest tick that has returned or, if it took
    /// that one already, the tick now returning. Counting would stay one
    /// frame out for good after a tick that is never rendered.
    fn render(&mut self, token: u64) {
        let new = |(start, _): &&(Start, bool)| start.id > self.taken;
        let start = (self.ticks.iter().rev().filter(|t| t.1).find(new))
            .or_else(|| self.ticks.iter().find(new))
            .map(|t| t.0);
        self.taken = start.map_or(self.taken, |s| s.id);
        if token != 0 {
            self.name(token, start);
        } else {
            // The submit thread keeps up within a frame or two. More means
            // items without an origin wait: start over instead of lagging.
            if self.posted.len() == 4 {
                self.posted.clear();
            }
            self.posted.push_back(start);
        }
    }

    fn name(&mut self, token: u64, start: Option<Start>) {
        if self.tokens.len() == 8 {
            self.tokens.pop_front();
        }
        self.tokens.push_back((token, start));
    }

    fn present(&mut self, token: u64) {
        self.shown = (self.tokens.iter().rev())
            .find(|t| t.0 == token)
            .and_then(|t| t.1);
    }
}

/// The game's tick, after any hold of its start and before input is read.
pub fn tick_begins() {
    let step = step();
    track().begin(Instant::now(), step);
}

pub fn tick_returned() {
    let step = step();
    track().end(step);
}

/// The render thread begins a frame; `token` is 0 when an origin wait on
/// the submit thread is to make it.
pub fn render_begins(token: u64) {
    track().render(token);
}

pub(crate) fn token_made(token: u64) {
    let mut track = track();
    let start = track.posted.pop_front().flatten();
    track.name(token, start);
}

pub(crate) fn presents(token: u64) {
    track().present(token);
}

/// When the game began the frame it presents now. None in menus, loading
/// screens and builds without the hooks.
pub(crate) fn shown() -> Option<Start> {
    track().shown
}

/// The same for a trace of the other modes, to compare Smooth+ with.
pub(crate) fn traced() -> Option<Start> {
    tracing().then(shown).flatten()
}

const SAMPLES: usize = 30;
const STALL: Duration = Duration::from_millis(250);
/// The longest a picture is held after it is ready.
const HOLD: Duration = Duration::from_millis(20);

/// The reserve: how long after its start a frame is shown.
#[derive(Default)]
pub(crate) struct Clock {
    /// Recent times from a frame's start to its present.
    work: VecDeque<Duration>,
    reserve: Option<Duration>,
    period: Duration,
    last: Option<Start>,
}

impl Clock {
    /// When to show a picture that is ready at `ready`, and the time since
    /// the picture before it. `blocked` is what our own queue held this
    /// frame up by: it is not the game's work and must not feed back into
    /// the reserve. None after a stall: show it now.
    pub(crate) fn due(
        &mut self,
        start: Start,
        ready: Instant,
        blocked: Duration,
    ) -> Option<(Instant, Duration)> {
        let work = ready.saturating_duration_since(start.at);
        let Some(last) = self.last.replace(start) else {
            self.learn(work.saturating_sub(blocked));
            return None;
        };
        let step = start.at.saturating_duration_since(last.at);
        if step.is_zero() || step > STALL || work > STALL {
            *self = Self {
                last: Some(start),
                ..Self::default()
            };
            return None;
        }
        let sample = step.clamp(Duration::from_millis(4), Duration::from_millis(100));
        self.period = if self.period.is_zero() {
            sample
        } else {
            (self.period * 7 + sample.clamp(self.period / 2, self.period * 3 / 2)) / 8
        };
        let reserve = self.reserve();
        self.learn(work.saturating_sub(blocked));
        let latest = ready + (self.period * 3 / 4).min(HOLD);
        Some(((start.at + reserve).clamp(ready, latest), step))
    }

    fn learn(&mut self, work: Duration) {
        if self.work.len() == SAMPLES {
            self.work.pop_front();
        }
        self.work.push_back(work);
    }

    /// Covers all but the slowest frames, and moves slowly: a change of the
    /// reserve is itself a motion error.
    fn reserve(&mut self) -> Duration {
        let mut sorted: Vec<_> = self.work.iter().copied().collect();
        sorted.sort_unstable();
        let Some(&median) = sorted.get(sorted.len() / 2) else {
            return Duration::ZERO;
        };
        let high = sorted[(sorted.len() * 19 / 20).min(sorted.len() - 1)];
        let goal = high.min(median + Duration::from_millis(16));
        let next = self.reserve.map_or(goal, |now| {
            goal.clamp(now.saturating_sub(goal * 3 / 100), now + goal * 6 / 100)
        });
        self.reserve = Some(next);
        next
    }
}

/// One line per presented frame, for `tools/pace_report.py`. The last column
/// is the return of the DXGI call, not scanout.
#[cfg(feature = "bench")]
pub(crate) fn record(start: Start, ready: Instant, due: Instant, blocked: Duration) {
    use std::io::{BufWriter, Write};
    use std::sync::OnceLock;
    type Trace = Mutex<(Instant, BufWriter<std::fs::File>, u32)>;
    static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
    let returned = Instant::now();
    let Some(trace) = TRACE.get_or_init(|| {
        if !tracing() {
            return None;
        }
        let path = std::env::current_dir()
            .ok()?
            .join(format!("pace-{}.csv", std::process::id()));
        vint_core::ensure_outside_repo(&path).ok()?;
        let mut out = BufWriter::new(std::fs::File::create_new(path).ok()?);
        writeln!(
            out,
            "unix_us,frame,start_us,step_begin_s,step_return_s,ready_us,blocked_us,due_us,returned_us"
        )
        .ok()?;
        Some(Mutex::new((start.at, out, 0)))
    }) else {
        return;
    };
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let mut guard = trace.lock().unwrap_or_else(|e| e.into_inner());
    let (base, out, lines) = &mut *guard;
    let us = |at: Instant| at.saturating_duration_since(*base).as_micros();
    let _ = writeln!(
        out,
        "{},{},{},{},{},{},{},{},{}",
        unix.as_micros(),
        start.id,
        us(start.at),
        start.steps[0],
        start.steps[1],
        us(ready),
        blocked.as_micros(),
        us(due),
        us(returned)
    );
    *lines += 1;
    if *lines % 32 == 0 {
        let _ = out.flush();
    }
}

#[cfg(not(feature = "bench"))]
pub(crate) fn record(_: Start, _: Instant, _: Instant, _: Duration) {}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn start(id: u64, at: Instant) -> Start {
        Start {
            id,
            at,
            steps: [0.0; 2],
        }
    }

    /// Frames of `work`, each begun when the one before was ready.
    fn play(
        clock: &mut Clock,
        work: impl Iterator<Item = u64>,
    ) -> Vec<(Instant, Instant, Instant)> {
        let mut at = Instant::now();
        let mut out = Vec::new();
        for (i, w) in work.enumerate() {
            let ready = at + ms(w);
            let due = clock.due(start(i as u64 + 1, at), ready, Duration::ZERO);
            out.push((at, ready, due.map_or(ready, |d| d.0)));
            at = ready;
        }
        out
    }

    #[test]
    fn pictures_keep_the_spacing_of_their_starts_while_the_rate_varies() {
        // 20 to 30 ms: no steady rate to lock to.
        let shown = play(&mut Clock::default(), (0..240).map(|i| 20 + (i * 7) % 11));
        for pair in shown[60..].windows(2) {
            let game = pair[1].0 - pair[0].0;
            let screen = pair[1].2 - pair[0].2;
            assert!(
                game.abs_diff(screen) < ms(2),
                "{game:?} shown as {screen:?}"
            );
        }
    }

    #[test]
    fn a_hold_is_bounded_and_a_late_picture_is_shown_at_once() {
        let work = (0..300).map(|i| if i % 40 == 39 { 60 } else { 18 + i % 5 });
        for (_, ready, due) in play(&mut Clock::default(), work) {
            assert!(due >= ready && due <= ready + HOLD);
        }
        let mut clock = Clock::default();
        let shown = play(&mut clock, (0..60).map(|_| 20));
        let at = shown.last().unwrap().1;
        let ready = at + ms(45);
        assert_eq!(
            clock.due(start(61, at), ready, Duration::ZERO).unwrap().0,
            ready
        );
    }

    #[test]
    fn our_own_hold_does_not_grow_the_reserve() {
        let mut clock = Clock::default();
        let mut at = Instant::now();
        for id in 1..200 {
            let ready = at + ms(30);
            clock.due(start(id, at), ready, ms(10));
            at += ms(25);
        }
        assert_eq!(clock.reserve, Some(ms(20)));
    }

    #[test]
    fn a_stall_or_a_repeated_start_shows_at_once_and_starts_over() {
        let mut clock = Clock::default();
        let shown = play(&mut clock, (0..60).map(|_| 20));
        let at = shown.last().unwrap().1 + ms(400);
        assert_eq!(clock.due(start(61, at), at + ms(20), Duration::ZERO), None);
        assert_eq!(clock.reserve, None);
        assert_eq!(clock.due(start(61, at), at + ms(40), Duration::ZERO), None);
    }

    #[test]
    fn a_start_reaches_its_present_through_the_token() {
        let base = Instant::now();
        let mut t = Track::new();
        // The render thread may begin a frame before its tick returns, after
        // it, or once the next tick has begun.
        t.begin(base, 0.0);
        t.render(0);
        t.end(0.0);
        t.begin(base + ms(20), 0.0);
        t.end(0.0);
        t.render(0);
        t.begin(base + ms(40), 0.0);
        t.end(0.0);
        t.begin(base + ms(60), 0.0);
        t.render(0);
        for token in 7..10 {
            let next = t.posted.pop_front().unwrap();
            t.name(token, next);
        }
        for (token, id) in [(7, Some(1)), (8, Some(2)), (9, Some(3)), (99, None)] {
            t.present(token);
            assert_eq!(t.shown.map(|s| s.id), id);
        }
    }

    #[test]
    fn a_tick_that_is_not_rendered_does_not_shift_later_frames() {
        let base = Instant::now();
        let mut t = Track::new();
        for i in 0..6 {
            t.begin(base + ms(20 * i), 0.0);
            t.end(0.0);
            if i != 2 {
                t.render(100 + i);
                t.present(100 + i);
                assert_eq!(t.shown.unwrap().id, i + 1);
            }
        }
        // A menu frame has no tick of its own.
        t.render(200);
        t.present(200);
        assert_eq!(t.shown, None);
    }
}
