// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! What the panel shows, as plain figures, and the one sentence that says
//! what holds the frame rate. No device and no system call here: the figures
//! come from [`super::system`] and the worker, or from a test.

pub use enginehook_pads::battery::{Battery, Charge};

use crate::machine::memory::memory_watch::{COMMIT_LOW, RAM_LOW, SHARED_HIGH};

/// What only the settings know, given by the overlay's source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub compact: bool,
    pub opacity: f32,
    /// The size the title draws at and the size it is brought to.
    pub render: (u32, u32),
    pub output: (u32, u32),
    /// The upscaler in the user's words, `Native` without one.
    pub upscaler: String,
    pub vsync: bool,
    /// The scale the player's size asks for on this output, before the
    /// panel's own limits ([`super::draw::scale`]).
    pub wanted: f32,
    /// The panel's distance from the output's corner in pixels, and whether
    /// that corner is the right one and the bottom one.
    pub margin: u32,
    pub far: (bool, bool),
}

/// The frames of the last minute.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frames {
    /// Successful interpolated presents per second, sampled separately
    /// from render intervals. Never multiply the rendered rate by two.
    pub generated: Option<f32>,
    /// The generation provider, independent of the upscaler's model.
    pub generation_provider: Option<std::sync::Arc<str>>,
    /// The mean time of the last second's frames, milliseconds.
    pub mean: Option<f32>,
    /// Population variance in ms squared for that same window.
    pub variance: Option<f64>,
    /// Individual frame intervals in the rate window, in display order.
    pub recent: Vec<f32>,
    /// Count and percentage of stutters in the minute, after 100 frames.
    pub stutters: Option<(usize, f32)>,
    /// The longest frame of each slice of the last [`super::times::GRAPH_MS`],
    /// oldest first; not a number where none ended.
    pub graph: Vec<f32>,
    /// Frames a second over the slowest hundredth and thousandth.
    pub low_1: Option<f32>,
    pub low_01: Option<f32>,
    pub longest: Option<f32>,
    /// The seconds the three figures above cover, 60 at most.
    pub covered: f32,
}

/// Shares in percent; `None` until two readings lie a second apart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Load {
    pub gpu: Option<f32>,
    /// This program's share of all processors, and everybody's.
    pub program: Option<f32>,
    pub pc: Option<f32>,
    /// This program's busiest thread, of one processor, and its name. The time
    /// a worker only looked for its next job is not in it.
    pub thread: Option<f32>,
    pub thread_name: String,
}

/// Bytes of the card's heaps by what they hold ([`crate::machine::memory::held`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub textures: u64,
    pub buffers: u64,
    pub ray_tracing: u64,
    pub targets: u64,
}

/// Bytes. RAM, commit and the card are three different things.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub vram: u64,
    /// What the system leaves this program of the card: less when other
    /// programs hold video memory.
    pub vram_budget: u64,
    /// The card's own memory (0: not read).
    pub vram_card: u64,
    pub held: Held,
    pub shared: u64,
    pub ram: u64,
    pub ram_free: u64,
    pub ram_total: u64,
    pub commit: u64,
    pub commit_left: u64,
}

impl Memory {
    /// The card's bytes of this program that no heap of ours holds: driver,
    /// pipelines, descriptors, window images.
    pub fn other(&self) -> u64 {
        let h = &self.held;
        self.vram.saturating_sub(h.textures + h.buffers + h.ray_tracing + h.targets)
    }

    pub fn vram_over(&self) -> bool {
        self.vram_budget != 0 && self.vram > self.vram_budget
    }

    pub fn shared_high(&self) -> bool {
        self.shared > SHARED_HIGH
    }

    /// A figure the system refused is 0 with its sibling: no warning.
    pub fn commit_low(&self) -> bool {
        self.commit != 0 && self.commit_left < COMMIT_LOW
    }

    pub fn ram_low(&self) -> bool {
        self.ram_total != 0 && self.ram_free < RAM_LOW
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pipelines {
    pub ready: u64,
    /// In the driver at this moment.
    pub compiling: u64,
}

/// What holds every frame to a rate, when something does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Holds {
    /// The user's cap, frames a second.
    pub cap: Option<f32>,
    /// A loading screen shows ([`crate::present::pacer::LOADING_FPS`]).
    pub loading: bool,
    /// The monitor's rate while V-sync is on.
    pub vsync: Option<f32>,
}

/// Everything on the panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Figures {
    pub about: About,
    pub frames: Frames,
    pub load: Load,
    pub memory: Memory,
    pub pipelines: Pipelines,
    pub holds: Holds,
    pub parts: super::parts::Parts,
    /// The battery of the first pad that says one.
    pub pad: Option<Battery>,
}

/// A discharging pad this low is said in the warning colour.
const PAD_LOW: u8 = 15;

/// The pad's battery in words, and whether it is about to run out.
pub fn pad_line(battery: Battery) -> (String, bool) {
    let Battery { percent, charge } = battery;
    match charge {
        Charge::Discharging => (format!("Pad {percent}%"), percent <= PAD_LOW),
        Charge::Charging => (format!("Pad {percent}%, charging"), false),
        Charge::Full => ("Pad full".to_owned(), false),
    }
}

/// The sentence: what is the limit, then why or what helps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limit {
    pub what: &'static str,
    pub why: String,
    /// Something is wrong, not only the slowest part of a healthy frame.
    pub problem: bool,
}

/// A part this busy is what the others wait for.
const FULL: f32 = 92.0;
/// Every processor taken.
pub const PC_FULL: f32 = 95.0;
/// One thread that never rests.
pub const THREAD_FULL: f32 = 90.0;
/// Within this share of a cap the cap is what holds the rate.
const AT_CAP: f32 = 0.97;

pub fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

/// What limits the frame, from the figures alone.
pub fn limit(f: &Figures) -> Limit {
    let say = |what, why: String| Limit { what, why, problem: false };
    let wrong = |what, why: String| Limit { what, why, problem: true };
    let m = &f.memory;
    if m.commit_low() {
        return wrong(
            "Windows is running out of memory",
            format!("{:.1} GB of RAM and page file left. Close other programs or enlarge the page file.", gib(m.commit_left)),
        );
    }
    if m.vram_over() {
        return wrong(
            "Video memory is full",
            "Part of the game now sits in slower RAM. Close other programs that use the graphics card.".into(),
        );
    }
    if m.shared_high() {
        return wrong(
            "The GPU reads from slow memory",
            format!("{:.1} GB of its data is in RAM, not in video memory.", gib(m.shared)),
        );
    }
    if m.ram_low() {
        return wrong("Almost no RAM is free", "Windows takes memory from running programs. Close the ones you do not need.".into());
    }
    if f.holds.loading {
        return say("Loading screen", format!("Held at {} FPS so that loading gets the PC.", crate::present::pacer::LOADING_FPS));
    }
    if f.pipelines.compiling > 0 {
        return say("Compiling pipelines", "Objects can appear late until they are ready. They are kept for next time.".into());
    }
    let Some(ms) = f.frames.mean.filter(|ms| *ms > 0.0) else {
        return say("Measuring", String::new());
    };
    let fps = 1000.0 / ms;
    if let Some(cap) = f.holds.cap.filter(|cap| fps >= cap * AT_CAP) {
        return say("The frame cap is the limit", format!("Held at the {cap:.0} FPS you chose (F10, Display)."));
    }
    if let Some(rate) = f.holds.vsync.filter(|rate| fps >= rate * AT_CAP) {
        return say("V-sync is the limit", format!("One frame for each of the monitor's {rate:.0} pictures a second."));
    }
    let (Some(program), Some(pc)) = (f.load.program, f.load.pc) else {
        return say("Measuring", String::new());
    };
    // Without a GPU figure the processors can still be the limit.
    let gpu = f.load.gpu;
    if let Some(gpu) = gpu.filter(|&gpu| gpu >= FULL) {
        return say("The GPU is the limit", format!("It is busy {gpu:.0}% of the time."));
    }
    if pc >= PC_FULL {
        let others = pc - program;
        return if others >= 20.0 {
            wrong("Other programs slow the game", format!("They take {others:.0}% of the processors. Close the ones you do not need."))
        } else {
            let rest = gpu.map_or(String::new(), |gpu| format!(", the GPU only {gpu:.0}% of the time"));
            say("The CPU is the limit", format!("Every processor is busy{rest}."))
        };
    }
    if f.load.thread.is_some_and(|t| t >= THREAD_FULL) {
        let name = if f.load.thread_name.is_empty() { "It" } else { f.load.thread_name.as_str() };
        let rest = gpu.map_or(String::new(), |gpu| format!(", the GPU is busy {gpu:.0}% of the time"));
        return say("One CPU thread is the limit", format!("{name} fills one core{rest}."));
    }
    if gpu.is_none() {
        return say("GPU load is not known", "The system gives no figure for it. No one thread is busy all the time.".into());
    }
    say("No part is at its limit", "Neither the GPU nor any one thread is busy all the time.".into())
}
