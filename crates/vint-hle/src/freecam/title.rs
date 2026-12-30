// Adapted by VINT on 2026-12-30 from EngineHook 3.2.0 (GPL-3.0-or-later).
//! What the benchmark reads of the title and asks it to do, on the title's
//! main thread between two updates of its scripts.

use super::{Refusal, joaat};

use super::flight::World;
use super::route::View;

const WEATHER_UNKNOWN: Refusal = "benchmark-weather-unknown";
const PLAYER_LOST: Refusal = "benchmark-player-lost";

/// Three in the afternoon, a clear sky.
const HOUR: i32 = 15;
const WEATHER: &str = "am_clear";
/// How far the player is behind the camera.
const BEHIND: f32 = 3.0;

/// The scripts of the prologue, not started; the last is known by its hash
/// alone.
const PROLOGUE: [&str; 4] = [
    "introcredits",
    "introprologue",
    "compoundpttyhouselockup",
    "compoundpttyabandonedcommunitycenter",
];
const PROLOGUE_NAMELESS: u32 = 0x71BD_9CF7;
/// The scripts that open the story in a new game, ended.
const OPENING: &str = "story000";
const OPENING_NAMELESS: u32 = 0x72E7_3A29;

pub(super) fn of_the_prologue(name: u32) -> bool {
    name == PROLOGUE_NAMELESS || PROLOGUE.iter().any(|script| joaat(script) == name)
}

fn of_the_opening(name: u32) -> bool {
    name == OPENING_NAMELESS || name == joaat(OPENING)
}

/// Addresses in the loaded image: functions, and the title's own variables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Engine {
    pub faded_out: usize,
    pub script_cameras: usize,
    pub set_collision: usize,
    pub teleport: usize,
    pub set_time: usize,
    pub weather_index: usize,
    pub set_weather: usize,
    pub player: usize,
    pub scripts: usize,
    pub script_count: usize,
    pub clock_held: usize,
    pub system_pause: usize,
    pub user_pause: usize,
    pub menu_pause: usize,
    pub front_end_open: usize,
    pub camera_director: usize,
}

/// `fwEntity`: what kind it is.
const KIND: usize = 0x30;
const PERSON: u8 = 3;
/// `scrThread`.
const THREAD_NAME: usize = 0x2B8;
const THREAD_STATE: usize = 0x344;
const THREAD_ID: usize = 0x348;
const ENDED: [u8; 2] = [5, 6];
/// The slot of a thread's table that ends it.
const END_SLOT: usize = 0x50;
/// The system's pause bits: a pause; every other bit waits for files.
const SYSTEM_PAUSE: u8 = 1;

pub(super) struct Title {
    engine: Engine,
    /// The person whose collision is off.
    bound: usize,
}

impl Title {
    pub fn new(engine: Engine) -> Title {
        Title { engine, bound: 0 }
    }

    fn byte(&self, at: usize) -> u8 {
        // SAFETY: a variable of the title's image, whose address a checked
        // instruction gave.
        unsafe { std::ptr::read_volatile(at as *const u8) }
    }

    fn pointer(&self, at: usize) -> usize {
        // SAFETY: as in `byte`; the title keeps an aligned pointer there.
        unsafe { std::ptr::read_volatile(at as *const usize) }
    }

    /// The local player, once it is a person.
    fn player(&self) -> Option<usize> {
        let player = self.pointer(self.engine.player);
        // SAFETY: the title's own entity while its pointer is set; this is the
        // thread that makes and removes it.
        (player != 0 && unsafe { std::ptr::read((player + KIND) as *const u8) } == PERSON)
            .then_some(player)
    }

    /// The threads of the scripts that open the story and still run.
    fn opening(&self) -> Vec<usize> {
        let threads = self.pointer(self.engine.scripts);
        // SAFETY: the count beside the array, both the title's.
        let count = unsafe { std::ptr::read_volatile(self.engine.script_count as *const u16) };
        if threads == 0 {
            return Vec::new();
        }
        (0..usize::from(count))
            // SAFETY: the title's array of `count` thread pointers.
            .map(|i| unsafe { std::ptr::read((threads as *const usize).add(i)) })
            .filter(|&thread| {
                // SAFETY: a thread of the array, which the title never frees;
                // only this thread runs or ends scripts.
                let (id, state, name) = unsafe {
                    (
                        std::ptr::read((thread + THREAD_ID) as *const u32),
                        std::ptr::read((thread + THREAD_STATE) as *const u8),
                        std::ptr::read((thread + THREAD_NAME) as *const u32),
                    )
                };
                id != 0 && !ENDED.contains(&state) && of_the_opening(name)
            })
            .collect()
    }

    fn cameras_off(&self) {
        if self.pointer(self.engine.camera_director) == 0 {
            return;
        }
        // SAFETY: the title's function by its checked entry: off, no easing.
        let render: extern "system" fn(u8, u8, i32, u8, u8, u32) -> usize =
            unsafe { std::mem::transmute(self.engine.script_cameras) };
        render(0, 0, 0, 1, 0, 0);
    }
}

impl World for Title {
    fn playable(&self) -> bool {
        // SAFETY: the title's function by its checked entry, no arguments.
        let faded_out: extern "system" fn() -> u8 =
            unsafe { std::mem::transmute(self.engine.faded_out) };
        self.player().is_some() && !self.paused() && !self.waits_for_files() && faded_out() == 0
    }

    fn paused(&self) -> bool {
        let e = &self.engine;
        self.byte(e.system_pause) & SYSTEM_PAUSE != 0
            || [e.user_pause, e.menu_pause, e.front_end_open]
                .iter()
                .any(|&at| self.byte(at) != 0)
    }

    fn waits_for_files(&self) -> bool {
        self.byte(self.engine.system_pause) & !SYSTEM_PAUSE != 0
    }

    fn end_opening(&mut self) -> bool {
        let running = self.opening();
        for &thread in &running {
            // SAFETY: the call the update of the scripts itself makes for a
            // thread that is over, at the place between two updates.
            unsafe {
                let end = std::ptr::read(
                    (std::ptr::read(thread as *const usize) + END_SLOT) as *const usize,
                );
                let end: extern "system" fn(usize) -> usize = std::mem::transmute(end);
                end(thread);
            }
        }
        !running.is_empty()
    }

    fn set_scene(&mut self) -> Result<(), Refusal> {
        // SAFETY: the title's functions by their checked entries, with the
        // arguments its own script functions give them.
        let (set_time, index, set_weather): (
            extern "system" fn(i32, i32, i32) -> usize,
            extern "system" fn(u32) -> u32,
            extern "system" fn(u32, u8, u8, u8, f32, u8, u8) -> usize,
        ) = unsafe {
            (
                std::mem::transmute::<usize, _>(self.engine.set_time),
                std::mem::transmute::<usize, _>(self.engine.weather_index),
                std::mem::transmute::<usize, _>(self.engine.set_weather),
            )
        };
        let weather = joaat(WEATHER);
        if index(weather) == u32::MAX {
            return Err(WEATHER_UNKNOWN);
        }
        set_time(HOUR, 0, 0);
        // At once, for good, no transition, dry.
        set_weather(weather, 1, 1, 0, 0.0, 0, 1);
        self.cameras_off();
        Ok(())
    }

    fn follow(&mut self, view: &View) -> Result<(), Refusal> {
        // SAFETY: the title's byte for a clock a script holds.
        unsafe { std::ptr::write_volatile(self.engine.clock_held as *mut u8, 1) };
        let player = self.player().ok_or(PLAYER_LOST)?;
        if self.bound != player {
            // SAFETY: the title's function by its checked entry: off, and not
            // on again by itself.
            let set_collision: extern "system" fn(usize, u8, u8, u8) -> usize =
                unsafe { std::mem::transmute(self.engine.set_collision) };
            set_collision(player, 0, 1, 1);
            self.bound = player;
        }
        let place: [f32; 3] = std::array::from_fn(|i| view.position[i] - view.forward[i] * BEHIND);
        // SAFETY: the title's function by its checked entry; the largest float
        // keeps the heading.
        let teleport: extern "system" fn(usize, f32, f32, f32, u32, u8, u8, f32) -> usize =
            unsafe { std::mem::transmute(self.engine.teleport) };
        teleport(player, place[0], place[1], place[2], 0, 0, 1, f32::MAX);
        Ok(())
    }
}
