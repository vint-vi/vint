//! The order of a benchmark run, once per update of the scripts, over what it
//! needs of the title ([`World`]).

use std::time::Duration;

use enginehook_contract::refusal::Refusal;

use super::route::{self, View};

const NO_WORLD: Refusal = Refusal::new("benchmark-no-world");
const SCRIPTS_STAY: Refusal = Refusal::new("benchmark-scripts-stay");

/// The longest the title may take to a world that can be played.
const WORLD_LIMIT: Duration = Duration::from_secs(300);
const SCRIPTS_LIMIT: Duration = Duration::from_secs(60);
/// Updates in a row without one of the opening scripts.
const CLEAN: u32 = 25;
/// Still at the start: before the warm-up, and again before the measured part.
const SETTLE: Duration = Duration::from_secs(10);
const BACK: Duration = Duration::from_secs(5);
/// The two flights over the whole route.
pub const WARM_UP: Duration = Duration::from_secs(60);
pub const MEASURED: Duration = Duration::from_secs(60);
/// More pictures than this in one update: the title's own time stood still.
const PRESENTED_LIMIT: usize = 30;

const PAUSED: &str = "the game was paused or its menu was open";
const STOOD: &str = "the game's time stood still";

/// What the flight asks of the title.
pub(super) trait World {
    /// A player, a picture that is not black, nothing that pauses.
    fn playable(&self) -> bool;
    /// The player's pause, a menu, or the system's.
    fn paused(&self) -> bool;
    fn waits_for_files(&self) -> bool;
    /// Ends the opening's scripts that run; whether there was one.
    fn end_opening(&mut self) -> bool;
    /// Time of day, weather, script cameras off.
    fn set_scene(&mut self) -> Result<(), Refusal>;
    /// Holds the time of day and puts the player behind the camera.
    fn follow(&mut self, view: &View) -> Result<(), Refusal>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    World,
    Scripts { clean: u32 },
    Settle,
    WarmUp,
    Back,
    Measured,
    /// The camera stands for an A/B trial (measuring build).
    #[cfg(any(test, feature = "telemetry"))]
    Held,
}

/// An A/B trial in place of the measured flight: the camera stands at one
/// place of the route while the trial's plan runs.
#[cfg(any(test, feature = "telemetry"))]
#[derive(Clone, Copy)]
pub(super) struct Held {
    /// The place, as the time of the measured flight at which it is passed;
    /// `None`: the camera flies the route again and again.
    pub at: Option<Duration>,
    /// Starts the plan.
    pub begin: fn(),
    /// Whether the plan is over.
    pub over: fn() -> bool,
}

/// What one update asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Tick {
    pub view: Option<View>,
    /// The pictures since the last update belong to the measured part.
    pub measured: bool,
    pub waits_for_files: bool,
    pub spoiled: Option<&'static str>,
    pub over: bool,
}

pub(super) struct Flight {
    phase: Phase,
    /// When it began.
    since: Duration,
    #[cfg(any(test, feature = "telemetry"))]
    held: Option<Held>,
    /// The trial's flight over the route now, counted from 0.
    #[cfg(any(test, feature = "telemetry"))]
    lap: u32,
}

impl Flight {
    pub fn new() -> Flight {
        Flight {
            phase: Phase::World,
            since: Duration::ZERO,
            #[cfg(any(test, feature = "telemetry"))]
            held: None,
            #[cfg(any(test, feature = "telemetry"))]
            lap: 0,
        }
    }

    // VINT, 2026-12-31. Only the benchmark's own clock knows when the city
    // became playable. Waiting for it has no meaningful progress fraction.
    pub(super) fn progress(&self, now: Duration) -> (&'static str, u64, u64) {
        let (name, length) = match self.phase {
            Phase::World | Phase::Scripts { .. } => ("Loading the city", Duration::ZERO),
            Phase::Settle => ("Settling the camera", SETTLE),
            Phase::WarmUp => ("Warm-up flight", WARM_UP),
            Phase::Back => ("Returning to the start", BACK),
            Phase::Measured => ("Measured flight", MEASURED),
            #[cfg(any(test, feature = "telemetry"))]
            Phase::Held => ("Diagnostic trial", Duration::ZERO),
        };
        (name, now.saturating_sub(self.since).min(length).as_secs(), length.as_secs())
    }

    /// A flight that ends in a standing camera instead of the measured part.
    #[cfg(any(test, feature = "telemetry"))]
    pub fn held(held: Held) -> Flight {
        Flight { held: Some(held), ..Flight::new() }
    }

    /// Where the camera stands after the warm-up.
    fn still(&self) -> Duration {
        #[cfg(any(test, feature = "telemetry"))]
        if let Some(held) = &self.held {
            return held.at.unwrap_or_default().min(MEASURED);
        }
        Duration::ZERO
    }

    /// The part after the wait that follows the warm-up.
    fn after_back(&self) -> Phase {
        #[cfg(any(test, feature = "telemetry"))]
        if let Some(held) = &self.held {
            (held.begin)();
            return Phase::Held;
        }
        Phase::Measured
    }

    #[cfg(test)]
    pub fn phase(&self) -> Phase {
        self.phase
    }

    fn begin(&mut self, phase: Phase, now: Duration) {
        // VINT, 2026-12-30. The same transitions that define the scored
        // interval delimit archive demand, including the unscored first lap.
        #[cfg(feature = "telemetry")]
        {
            use enginehook_telemetry::reload::{FlightMark, mark};
            match phase {
                Phase::WarmUp => mark(FlightMark::WarmStart, now),
                Phase::Back => mark(FlightMark::WarmEnd, now),
                Phase::Measured => mark(FlightMark::MeasuredStart, now),
                _ => {}
            }
        }
        (self.phase, self.since) = (phase, now);
        tracing::info!(?phase, at_s = now.as_secs(), "benchmark: next part");
    }

    /// One update at `now`, `presented` pictures after the last one.
    pub fn tick(&mut self, now: Duration, presented: usize, world: &mut impl World) -> Result<Tick, Refusal> {
        let here = now.saturating_sub(self.since);
        let mut tick = Tick::default();
        match self.phase {
            Phase::World => {
                if world.playable() {
                    self.begin(Phase::Scripts { clean: 0 }, now);
                } else if here > WORLD_LIMIT {
                    return Err(NO_WORLD);
                }
                return Ok(tick);
            }
            Phase::Scripts { clean } => {
                let clean = if world.end_opening() || !world.playable() { 0 } else { clean + 1 };
                if clean < CLEAN {
                    if here > SCRIPTS_LIMIT {
                        return Err(SCRIPTS_STAY);
                    }
                    self.phase = Phase::Scripts { clean };
                    return Ok(tick);
                }
                self.arrive(Phase::Settle, now, world, &mut tick)?;
            }
            Phase::Settle if here >= SETTLE => self.begin(Phase::WarmUp, now),
            Phase::WarmUp if here >= WARM_UP => self.arrive(Phase::Back, now, world, &mut tick)?,
            Phase::Back if here >= BACK => self.begin(self.after_back(), now),
            #[cfg(any(test, feature = "telemetry"))]
            Phase::Held => {
                tick.spoiled = world.paused().then_some(PAUSED);
                tick.over = self.held.is_some_and(|held| (held.over)());
                // A new flight over the route starts with a cut, as the measured one does.
                let lap = (here.as_millis() / MEASURED.as_millis()) as u32;
                if self.held.is_some_and(|held| held.at.is_none()) && lap != self.lap {
                    self.lap = lap;
                    tick.view = Some(route::view(Duration::ZERO, MEASURED));
                }
            }
            Phase::Measured => {
                tick.measured = true;
                tick.waits_for_files = world.waits_for_files();
                tick.spoiled = if world.paused() {
                    Some(PAUSED)
                } else {
                    (presented > PRESENTED_LIMIT).then_some(STOOD)
                };
                tick.over = here >= MEASURED;
                #[cfg(feature = "telemetry")]
                if tick.over {
                    enginehook_telemetry::reload::mark(enginehook_telemetry::reload::FlightMark::MeasuredEnd, now);
                }
            }
            Phase::Settle | Phase::WarmUp | Phase::Back => {}
        }
        let (time, whole) = match self.phase {
            Phase::WarmUp => (now.saturating_sub(self.since), WARM_UP),
            Phase::Measured => (now.saturating_sub(self.since), MEASURED),
            Phase::Settle => (Duration::ZERO, MEASURED),
            #[cfg(any(test, feature = "telemetry"))]
            Phase::Held if self.held.is_some_and(|held| held.at.is_none()) => {
                (Duration::from_millis((here.as_millis() % MEASURED.as_millis()) as u64), MEASURED)
            }
            _ => (self.still(), MEASURED),
        };
        let view = View { cut: tick.view.is_some(), ..route::view(time, whole) };
        world.follow(&view)?;
        tick.view = Some(view);
        Ok(tick)
    }

    /// To the start of the route, as another picture.
    fn arrive(&mut self, phase: Phase, now: Duration, world: &mut impl World, tick: &mut Tick) -> Result<(), Refusal> {
        world.set_scene()?;
        self.begin(phase, now);
        let at = if phase == Phase::Back { self.still() } else { Duration::ZERO };
        tick.view = Some(View { cut: true, ..route::view(at, MEASURED) });
        Ok(())
    }
}
