// Adapted by VINT on 2026-12-30 from EngineHook 3.2.0 (GPL-3.0-or-later).
//! The order of a benchmark run, once per update of the scripts, over what it
//! needs of the title ([`World`]).

use std::time::Duration;

use super::Refusal;

use super::route::{self, View};

const NO_WORLD: Refusal = "benchmark-no-world";
const SCRIPTS_STAY: Refusal = "benchmark-scripts-stay";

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
}

impl Flight {
    pub fn new() -> Flight {
        Flight {
            phase: Phase::World,
            since: Duration::ZERO,
        }
    }

    /// Where the camera stands after the warm-up.
    fn still(&self) -> Duration {
        Duration::ZERO
    }

    /// The part after the wait that follows the warm-up.
    fn after_back(&self) -> Phase {
        Phase::Measured
    }

    #[cfg(test)]
    pub fn phase(&self) -> Phase {
        self.phase
    }

    fn begin(&mut self, phase: Phase, now: Duration) {
        (self.phase, self.since) = (phase, now);
        super::note(&format!("next part {phase:?}"));
    }

    /// One update at `now`, `presented` pictures after the last one.
    pub fn tick(
        &mut self,
        now: Duration,
        presented: usize,
        world: &mut impl World,
    ) -> Result<Tick, Refusal> {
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
                let clean = if world.end_opening() || !world.playable() {
                    0
                } else {
                    clean + 1
                };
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
            Phase::Measured => {
                tick.measured = true;
                tick.waits_for_files = world.waits_for_files();
                tick.spoiled = if world.paused() {
                    Some(PAUSED)
                } else {
                    (presented > PRESENTED_LIMIT).then_some(STOOD)
                };
                tick.over = here >= MEASURED;
            }
            Phase::Settle | Phase::WarmUp | Phase::Back => {}
        }
        let (time, whole) = match self.phase {
            Phase::WarmUp => (now.saturating_sub(self.since), WARM_UP),
            Phase::Measured => (now.saturating_sub(self.since), MEASURED),
            Phase::Settle => (Duration::ZERO, MEASURED),
            _ => (self.still(), MEASURED),
        };
        let view = View {
            cut: tick.view.is_some(),
            ..route::view(time, whole)
        };
        world.follow(&view)?;
        tick.view = Some(view);
        Ok(tick)
    }

    /// To the start of the route, as another picture.
    fn arrive(
        &mut self,
        phase: Phase,
        now: Duration,
        world: &mut impl World,
        tick: &mut Tick,
    ) -> Result<(), Refusal> {
        world.set_scene()?;
        self.begin(phase, now);
        let at = if phase == Phase::Back {
            self.still()
        } else {
            Duration::ZERO
        };
        tick.view = Some(View {
            cut: true,
            ..route::view(at, MEASURED)
        });
        Ok(())
    }
}
