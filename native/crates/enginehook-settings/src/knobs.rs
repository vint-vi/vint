//! The title's own graphics settings: members of its settings collection
//! (`rage::fwSystemSettingsCollection`) that the title's settings request
//! applies.
//!
//! The record carries the member's case-sensitive joaat hash ([`Knob::hash`]) and
//! its parser type (enum, bool, float, int); the part's parser structure carries
//! the member offsets in record order. The collection offset is the part's start
//! (graphics `+0x10`, advanced `+0x90`) plus that offset. Quality members share
//! one enum: `Low`, `Medium`, `High`, `Ultra`, `Custom`, a sixth unnamed value;
//! the menu offers the four named levels (`taa` excepted, see [`KNOBS`]).
//!
//! [`Applies::TitleReset`]: the title's request diff (compared by the site row
//! `reset_diff`) flags a change of the member as needing the title's frame reset;
//! the request then parks the copy (`+0x1638`, flag `+0x248B`) and raises the
//! streaming subsystem's reset byte. The render thread's frame tests that byte
//! (+0xA0) every frame and runs the tick, which calls the 48 reset callbacks
//! registered by the engine: the first is the manager's +0xA8, the others make the
//! renderer's targets again from the new settings. Every other member here is read
//! by the title's per-member apply at the update that takes the request.
//!
//! [`Applies::NextLaunch`]: the title reads the member once, at its own
//! init, so a request would come too late. The seam `policy/profile-override`
//! writes it ([`start_stores`]) into the wrapper of the title's boot apply,
//! before that init, and no request ever carries it.
//!
//! Offsets are from the collection (the request's `wrapper + 0x450`, the
//! apply function's `rcx`).

use enginehook_text::{Text, t};

pub use crate::group::{Group, State};
use crate::model::{Applies, Field};

/// How a member's value is stored and chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 32-bit enum member of the shared quality enum.
    Level,
    /// The same enum, `Low` to `High`: the title's own menu stops there and its
    /// code treats `Ultra` like `High` or lower.
    LevelToHigh,
    /// One-byte bool member: off, on.
    Switch,
    /// 32-bit float or integer member with a fixed list of choices.
    Choices(&'static [Choice]),
}

/// One choice of a [`Kind::Choices`] member: its label and the 32-bit value
/// stored (an `f32`'s bits or an integer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: &'static str,
    pub bits: u32,
}

const fn real(label: &'static str, value: f32) -> Choice {
    Choice { label, bits: value.to_bits() }
}

const fn int(label: &'static str, value: u32) -> Choice {
    Choice { label, bits: value }
}

impl Kind {
    /// The number of choices.
    pub const fn count(self) -> usize {
        match self {
            Kind::Level => LEVELS.len(),
            Kind::LevelToHigh => LEVELS.len() - 1,
            Kind::Switch => SWITCH.len(),
            Kind::Choices(list) => list.len(),
        }
    }

    /// The bytes the member takes.
    pub const fn width(self) -> u8 {
        match self {
            Kind::Switch => 1,
            Kind::Level | Kind::LevelToHigh | Kind::Choices(_) => 4,
        }
    }

    /// Whether the member is one of the quality enum.
    pub const fn is_level(self) -> bool {
        matches!(self, Kind::Level | Kind::LevelToHigh)
    }

    /// The choice of quality `level`, or the highest one below it.
    pub fn at_level(self, level: u8) -> u8 {
        level.min(self.count().saturating_sub(1) as u8)
    }

    /// The label of choice `index`, in English: also its value in the
    /// settings file ([`Kind::file_value`]). [`crate::words::shown`] gives it
    /// in the language in use.
    pub fn label(self, index: u8) -> Option<&'static str> {
        let index = usize::from(index);
        match self {
            Kind::Level | Kind::LevelToHigh => LEVELS[..self.count()].get(index).copied(),
            Kind::Switch => SWITCH.get(index).copied(),
            Kind::Choices(list) => list.get(index).map(|c| c.label),
        }
    }

    /// The value stored for choice `index`.
    pub fn bits(self, index: u8) -> Option<u32> {
        match self {
            Kind::Level | Kind::LevelToHigh | Kind::Switch => (usize::from(index) < self.count()).then_some(u32::from(index)),
            Kind::Choices(list) => list.get(usize::from(index)).map(|c| c.bits),
        }
    }

    /// The value of the choice whose label notes it as the title's default (the
    /// member's record default), for a member no preset names.
    pub fn noted_default(self) -> Option<u32> {
        match self {
            Kind::Choices(list) => list.iter().find(|choice| choice.label.ends_with("(default)")).map(|choice| choice.bits),
            _ => None,
        }
    }

    /// The choice whose label is `text` (case ignored, a trailing
    /// " (default)" may be left out). `ultra` of a member that ends at `High`
    /// is that: an earlier build offered it.
    pub fn parse(self, text: &str) -> Option<u8> {
        if self == Kind::LevelToHigh && text.eq_ignore_ascii_case(LEVELS[usize::from(MAX_LEVEL)]) {
            return Some(MAX_LEVEL - 1);
        }
        (0..self.count()).map(|i| i as u8).find(|&i| {
            self.label(i).is_some_and(|label| {
                label.eq_ignore_ascii_case(text) || label.split(" (").next().is_some_and(|l| l.eq_ignore_ascii_case(text))
            })
        })
    }

    /// The file value of choice `index`: its label without the note.
    pub fn file_value(self, index: u8) -> Option<String> {
        self.label(index).map(|label| label.split(" (").next().unwrap_or(label).to_ascii_lowercase())
    }

    /// The label of a value the title holds (`None`: not one of the
    /// choices).
    pub fn label_of_bits(self, bits: u32) -> Option<&'static str> {
        let custom = (self.is_level() && bits == CUSTOM_LEVEL).then_some("Custom");
        self.choice_of_bits(bits).and_then(|choice| self.label(choice)).or(custom)
    }

    /// The choice that stores `bits`.
    pub fn choice_of_bits(self, bits: u32) -> Option<u8> {
        (0..self.count()).map(|i| i as u8).find(|&i| self.bits(i) == Some(bits))
    }
}

/// One member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Knob {
    /// The settings file key.
    pub key: &'static str,
    /// The menu label.
    pub label: Text,
    /// The member's joaat hash in the title's parser record.
    pub hash: u32,
    /// Byte offset of the member in the collection, or [`NO_MEMBER`].
    pub offset: u32,
    pub kind: Kind,
    /// The heading it is listed under.
    pub group: Group,
    /// When a change takes effect: `Now` the title's next update,
    /// `TitleReset` its frame reset, `NextLaunch` read by the title at its
    /// start only (never part of a [`TitleRequest`]).
    pub applies: Applies,
    /// A `NextLaunch` member only: the raw value the title ships, written at
    /// the start while the setting is left to the title, so a value of ours
    /// the title saved in its own profile does not outlive the choice. `None`:
    /// nothing is written then.
    pub own: Option<u32>,
    /// What this version of the title does with it.
    pub state: State,
    /// It works, but with a risk: why, one menu line. `None`: an ordinary row.
    pub advanced: Option<Text>,
    /// What the member changes, one menu line (at most [`ABOUT_MAX`] characters).
    pub about: Text,
}

/// [`Knob::offset`] of a setting the title's own console presets name but its
/// collection has no member for in this version.
pub const NO_MEMBER: u32 = u32::MAX;

/// A section of the title's own hidden graphics menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Video,
    Graphics,
    AdvancedGraphics,
}

impl Section {
    pub fn label(self) -> &'static str {
        let text = match self {
            Section::Video => t::F10_SECTION_VIDEO,
            Section::Graphics => t::F10_SECTION_GRAPHICS,
            Section::AdvancedGraphics => t::F10_SECTION_ADVANCED_GRAPHICS,
        };
        text.get()
    }
}

/// Collection offsets inside that menu's parts whose members it does not show
/// (marked internal by the title, or without a row).
const NOT_IN_MENU: &[std::ops::RangeInclusive<u32>] = &[
    0xb4..=0xb4,
    0xd8..=0x110,
    0x120..=0x124,
    0x168..=0x168,
    0x174..=0x174,
    0x180..=0x180,
    0x188..=0x18c,
    0x1c0..=0x1c0,
    0x1c9..=0x1d0,
    0x1fc..=0x208,
    0x210..=0x210,
];

/// The longest [`Knob::about`] (the menu's line, less its indent).
pub const ABOUT_MAX: usize = 60;

/// The highest level the menu asks for (`Ultra`).
pub const MAX_LEVEL: u8 = 3;

/// The level names of the shared quality enum, by value.
pub const LEVELS: [&str; MAX_LEVEL as usize + 1] = ["Low", "Medium", "High", "Ultra"];

/// The quality enum's value after the four levels: each part has its own level.
pub const CUSTOM_LEVEL: u32 = 4;

/// The two states of a bool member, by value.
pub const SWITCH: [&str; 2] = ["Off", "On"];

/// The collection's size the offsets must fit in (the wrapper's 0x6F8 bytes
/// less the collection's start, 0x450).
pub const COLLECTION_LEN: u32 = 0x6F8 - 0x450;

/// A quality-level member that works; [`Knob::state`] says otherwise.
const fn level(key: &'static str, label: Text, hash: u32, offset: u32, group: Group, applies: Applies, about: Text) -> Knob {
    knob(key, label, hash, offset, Kind::Level, group, applies, about)
}

/// A member of any kind that works; [`Knob::state`] says otherwise.
#[expect(clippy::too_many_arguments, reason = "one table row, one line")]
const fn knob(
    key: &'static str,
    label: Text,
    hash: u32,
    offset: u32,
    kind: Kind,
    group: Group,
    applies: Applies,
    about: Text,
) -> Knob {
    Knob { key, label, hash, offset, kind, group, applies, own: None, state: State::Works, advanced: None, about }
}

/// A member the title reads once, at its init ([`Knob::own`] is `own`).
#[expect(clippy::too_many_arguments, reason = "one table row, one line")]
const fn at_start(
    key: &'static str,
    label: Text,
    hash: u32,
    offset: u32,
    kind: Kind,
    group: Group,
    own: Option<u32>,
    about: Text,
) -> Knob {
    Knob { own, ..knob(key, label, hash, offset, kind, group, Applies::NextLaunch, about) }
}

impl Knob {
    /// The same row in another state: `level(...).state(State::NoEffect("why"))`.
    #[must_use]
    pub const fn state(mut self, state: State) -> Knob {
        self.state = state;
        self
    }

    /// The same row among the advanced ones, and why.
    #[must_use]
    pub const fn advanced(mut self, why: Text) -> Knob {
        self.advanced = Some(why);
        self
    }

    /// The same `NextLaunch` row with the value the title ships ([`Knob::own`]),
    /// for a member this console's preset does not name: its record default.
    #[must_use]
    const fn ships(mut self, value: u32) -> Knob {
        self.own = Some(value);
        self
    }

    /// The section of the title's own hidden graphics menu that has this row;
    /// `None`: the row is not in it.
    pub fn section(&self) -> Option<Section> {
        match self.offset {
            at if NOT_IN_MENU.iter().any(|rows| rows.contains(&at)) => None,
            0x44..=0x8c => Some(Section::Graphics),
            0xa0..=0x1d0 => Some(Section::AdvancedGraphics),
            0x1f4..=0x214 => Some(Section::Video),
            _ => None,
        }
    }

    /// The bytes the member takes in the collection; `None`: this version of
    /// the title has no such member.
    pub fn span(&self) -> Option<std::ops::Range<usize>> {
        let at = self.offset as usize;
        (self.offset != NO_MEMBER).then(|| at..at + usize::from(self.kind.width()))
    }
}

/// Draw distance factors (`lodScale`, record default 1). The title's own menu
/// goes from 0.75 to 1.
const LOD_SCALES: &[Choice] = &[
    real("0.5 (beyond)", 0.5),
    real("0.75", 0.75),
    real("1 (default)", 1.0),
    real("1.25 (beyond)", 1.25),
    real("1.5 (beyond)", 1.5),
    real("2 (beyond)", 2.0),
];
/// Texture detail distance factors (`texLodScale_Global`, default 1).
const TEX_SCALES: &[Choice] =
    &[real("0.5", 0.5), real("0.75", 0.75), real("1 (default)", 1.0), real("1.5", 1.5), real("2", 2.0)];
/// Small object cull size (`smallCullThreshold`, default 1; 0 culls none).
const CULL_SIZES: &[Choice] =
    &[real("0 (none)", 0.0), real("0.5", 0.5), real("1 (default)", 1.0), real("2", 2.0), real("4", 4.0)];
/// Vehicle detail bias (`vehicleLodBias`, default 0). The title's own menu goes
/// from 0 to 1.
const BIASES: &[Choice] =
    &[real("-1 (beyond)", -1.0), real("-0.5 (beyond)", -0.5), real("0 (default)", 0.0), real("+0.5", 0.5), real("+1", 1.0)];
/// A factor the apply clamps to [0, 1] (`vminss` with 1.0; below 0 is 0).
const UNIT: &[Choice] =
    &[real("0 (default)", 0.0), real("0.25", 0.25), real("0.5", 0.5), real("0.75", 0.75), real("1", 1.0)];
/// Texture upgrades the streamer makes a frame (`maxTexUpgradesPerFrame`,
/// default 5).
const UPGRADES: &[Choice] =
    &[int("1", 1), int("2", 2), int("5 (default)", 5), int("10", 10), int("20", 20), int("40", 40)];
/// `taa`: a member of the quality enum the title tests twice: 0 turns its
/// temporal anti-aliasing off, 1 skips one branch of the pass, 2 is what its
/// consoles run. A file of an earlier build that says `on` means the last one.
const TAA: &[Choice] = &[int("Off", 0), int("Reduced", 1), int("On (default)", 2)];
/// `fsrQuality`: one constant of the title's own upscaler.
const UPSCALER_LEVELS: &[Choice] = &[int("0", 0), int("1", 1), int("2", 2), int("3", 3), int("4", 4)];
/// `decorationResolutionShift`: the target's sides are shifted right by it.
const SHIFTS: &[Choice] = &[int("Full", 0), int("Half", 1)];
/// `manualMipBias` (record default 0: the title's own bias).
const MIP_BIASES: &[Choice] =
    &[real("-1.5", -1.5), real("-1", -1.0), real("-0.5", -0.5), real("0 (default)", 0.0), real("+0.5", 0.5)];
/// `motionBlurLimit` (record default 16, the title's range 8 to 32).
const BLUR_LIMITS: &[Choice] = &[real("8", 8.0), real("16 (default)", 16.0), real("24", 24.0), real("32", 32.0)];
/// `motionBlurScale` (record default 1, the title's range 0 to 4).
const BLUR_SCALES: &[Choice] = &[real("0.5", 0.5), real("1 (default)", 1.0), real("1.5", 1.5), real("2", 2.0), real("4", 4.0)];
/// Water reflection target sides, in pixels.
const WATER_WIDTHS: &[Choice] = &[int("256", 256), int("512", 512), int("1024", 1024)];
const WATER_HEIGHTS: &[Choice] = &[int("128", 128), int("256", 256), int("512", 512)];
/// `vehicleHDCount` (the title's range 0 to 10).
const HD_VEHICLES: &[Choice] = &[int("0", 0), int("1", 1), int("2", 2), int("4", 4), int("10", 10)];
/// `lensFlaresScreenResDivExponent`: the target is the picture's size divided
/// by two to this power (record default 2).
const FLARE_DIVISORS: &[Choice] = &[int("Full", 0), int("Half", 1), int("Quarter (default)", 2), int("Eighth", 3)];
/// The two levels the title's own menu offers for two members.
const MEDIUM_HIGH: &[Choice] = &[int("Medium", 1), int("High", 2)];
/// `scalingMode`: both sides of the scene times this ratio. The order is the
/// title's. The five ratios above 1 are left out: the title is made for a scene
/// of up to 3840x2160.
const SCENE_SCALES: &[Choice] = &[
    int("1/1 (default)", 0),
    int("1/2", 1),
    int("2/3", 2),
    int("3/4", 3),
    int("4/5", 4),
    int("5/6", 5),
    int("7/8", 6),
    int("9/10", 7),
    int("11/12", 8),
    int("14/15", 9),
    int("29/30", 10),
];
/// A number shown but not chosen here (the row leads elsewhere or does nothing).
const SHOWN: &[Choice] = &[];

/// Half, once and twice a `texLodScale_*` member's record default.
macro_rules! around {
    ($($name:ident = $own:literal),*) => {
        $(const $name: &[Choice] = &[real("Half", 0.5 * $own), real("Normal (default)", $own), real("Double", 2.0 * $own)];)*
    };
}
around!(AT_QUARTER = 0.25, AT_HALF = 0.5, AT_1 = 1.0, AT_2 = 2.0, AT_4 = 4.0, AT_8 = 8.0, AT_16 = 16.0, AT_32 = 32.0);

/// Why a row does nothing: no code of the title reads the member (every caller
/// of the settings getter and its callees, the apply, the change listeners and
/// the reset diff were searched).
const UNREAD: State = State::NoEffect(t::F10_STATE_UNREAD);
/// Compared by the reset diff and read nowhere else.
const RESET_ONLY: State = State::NoEffect(t::F10_STATE_RESET_ONLY);
/// A master level expanded only by the builder of the title's built-in defaults.
const MASTER: State = State::NoEffect(t::F10_STATE_MASTER);
const ABSENT: State = State::NoEffect(t::F10_STATE_ABSENT);

// The names the rows below use.
use Applies::{Now, NextLaunch, TitleReset as Reset};
use Group::*;

/// The members: the first 27 by offset (graphics then advanced enum
/// members), then the ones added after them. Indices are stable within a
/// build: the settings file keys them by [`Knob::key`], the menu by index.
///
/// Labels follow the member names (`directionalShadowQuality` is "Sun
/// shadows", `localShadowQuality` "Local light shadows", `mirrorQuality`
/// "Mirrors", `terrainShadowQuality` "Terrain shadows", the grass member
/// `shadowGrassShadows` "Grass shadows"); the file keys stay as they were.
///
/// Every setting the title's own console presets name has a row, also the ones
/// this version does nothing with ([`State`]). A key of a row that cannot be
/// set is accepted in a file and ignored.
///
/// Behind the `about` lines: reflections use size `128 << (level > 0)` and
/// mips `7 + (level > 0)`; tessellation a step of 4.0 / 2.0 / 1.0 / 0.5 for
/// Low..Ultra; lighting zeroes three terms at Low and is the same from
/// Medium up; local light shadows a factor of 1.5 at Ultra, 1.0 below; hair
/// sets a flag only at Ultra.
pub const KNOBS: &[Knob] = &[
    level("ambient_lighting", t::F10_KNOB_AMBIENT_LIGHTING, 0x1d63_b691, 0x44, Light, Reset, t::F10_KNOB_AMBIENT_LIGHTING_ABOUT),
    level(SUN_CASCADES, t::F10_KNOB_SUN_CASCADES, 0x2ace_d5f9, 0x50, Shadows, Reset, t::F10_KNOB_SUN_CASCADES_ABOUT),
    level("global_illumination", t::F10_KNOB_GLOBAL_ILLUMINATION, 0x088b_16fa, 0x58, Light, Reset, t::F10_KNOB_GLOBAL_ILLUMINATION_ABOUT),
    level("hair", t::F10_KNOB_HAIR, 0xa00c_8e0e, 0x60, Hair, Reset, t::F10_KNOB_HAIR_ABOUT),
    level("lighting", t::F10_KNOB_LIGHTING, 0xa783_e57d, 0x64, Light, Now, t::F10_KNOB_LIGHTING_ABOUT),
    level("local_light_maps", t::F10_KNOB_LOCAL_LIGHT_MAPS, 0x82fb_a7f0, 0x68, Shadows, Reset, t::F10_KNOB_LOCAL_LIGHT_MAPS_ABOUT),
    level("planar_reflections", t::F10_KNOB_PLANAR_REFLECTIONS, 0xaeb5_2773, 0x6c, Reflections, Reset, t::F10_KNOB_PLANAR_REFLECTIONS_ABOUT),
    level("particles", t::F10_KNOB_PARTICLES, 0x07e0_9260, 0x70, Hair, Now, t::F10_KNOB_PARTICLES_ABOUT),
    level("reflections", t::F10_KNOB_REFLECTIONS, 0xe8ed_5f16, 0x74, Reflections, Reset, t::F10_KNOB_REFLECTIONS_ABOUT),
    knob("taa", t::F10_KNOB_TAA, 0x186d_d95b, 0x7c, Kind::Choices(TAA), Camera, Reset, t::F10_KNOB_TAA_ABOUT),
    level("tessellation", t::F10_KNOB_TESSELLATION, 0x36e5_24db, 0x80, World, Now, t::F10_KNOB_TESSELLATION_ABOUT),
    level("volumetrics", t::F10_KNOB_VOLUMETRICS, 0x9fa6_fd24, 0x88, Air, Now, t::F10_KNOB_VOLUMETRICS_ABOUT).state(MASTER),
    level("water", t::F10_KNOB_WATER, 0xfbba_0e4b, 0x8c, Water, Now, t::F10_KNOB_WATER_ABOUT).state(MASTER),
    level("decals", t::F10_KNOB_DECALS, 0xa358_76d3, 0xb0, World, Now, t::F10_KNOB_DECALS_ABOUT),
    level("particle_lighting", t::F10_KNOB_PARTICLE_LIGHTING, 0xc42d_85ef, 0x128, Hair, Reset, t::F10_KNOB_PARTICLE_LIGHTING_ABOUT),
    level("scattering_volume", t::F10_KNOB_SCATTERING_VOLUME, 0x909d_3a13, 0x148, Air, Reset, t::F10_KNOB_SCATTERING_VOLUME_ABOUT).state(RESET_ONLY),
    level("terrain", t::F10_KNOB_TERRAIN, 0xdcfd_7006, 0x16c, World, Reset, t::F10_KNOB_TERRAIN_ABOUT),
    level("terrain_sun_maps", t::F10_KNOB_TERRAIN_SUN_MAPS, 0xe807_892f, 0x170, Shadows, Reset, t::F10_KNOB_TERRAIN_SUN_MAPS_ABOUT).state(RESET_ONLY),
    level("trees", t::F10_KNOB_TREES, 0x765c_ffc8, 0x178, World, Now, t::F10_KNOB_TREES_ABOUT),
    level("imposters", t::F10_KNOB_IMPOSTERS, 0x6cba_1e7f, 0x180, World, Now, t::F10_KNOB_IMPOSTERS_ABOUT),
    level("volumetrics_lighting", t::F10_KNOB_VOLUMETRICS_LIGHTING, 0x3d10_726f, 0x190, Air, Reset, t::F10_KNOB_VOLUMETRICS_LIGHTING_ABOUT),
    level("volumetrics_raymarch", t::F10_KNOB_VOLUMETRICS_RAYMARCH, 0xa7b4_22a1, 0x194, Air, Reset, t::F10_KNOB_VOLUMETRICS_RAYMARCH_ABOUT),
    level("water_lighting", t::F10_KNOB_WATER_LIGHTING, 0x8bcf_9da6, 0x19c, Water, Reset, t::F10_KNOB_WATER_LIGHTING_ABOUT),
    level("water_reflections", t::F10_KNOB_WATER_REFLECTIONS, 0x9f9f_7544, 0x1ac, Water, Reset, t::F10_KNOB_WATER_REFLECTIONS_ABOUT).state(RESET_ONLY),
    level("water_refraction", t::F10_KNOB_WATER_REFRACTION, 0x0726_d16d, 0x1b0, Water, Reset, t::F10_KNOB_WATER_REFRACTION_ABOUT).state(RESET_ONLY),
    level("water_simulation", t::F10_KNOB_WATER_SIMULATION, 0x1006_514a, 0x1b4, Water, Reset, t::F10_KNOB_WATER_SIMULATION_ABOUT),
    level("water_tessellation", t::F10_KNOB_WATER_TESSELLATION, 0x3f4d_345e, 0x1bc, Water, NextLaunch, t::F10_KNOB_WATER_TESSELLATION_ABOUT).advanced(t::F10_KNOB_WATER_TESSELLATION_RISK),
    // Ray tracing: quality levels only (no member that turns it off is offered).
    level("rt_structure", t::F10_KNOB_RT_STRUCTURE, 0x6308_04f1, 0xa8, RayTracing, NextLaunch, t::F10_KNOB_RT_STRUCTURE_ABOUT),
    level("rt_sun", t::F10_KNOB_RT_SUN, 0x8705_a3e2, 0x138, RayTracing, NextLaunch, t::F10_KNOB_RT_SUN_ABOUT).advanced(t::F10_KNOB_RT_SUN_RISK),
    level("alpha_transmission", t::F10_KNOB_ALPHA_TRANSMISSION, 0xce1e_b1e5, 0xa4, Light, Now, t::F10_KNOB_ALPHA_TRANSMISSION_ABOUT),
    level("hair_simulation", t::F10_KNOB_HAIR_SIMULATION, 0x29b7_a96c, 0xd0, Hair, Now, t::F10_KNOB_HAIR_SIMULATION_ABOUT),
    level("texture_streaming", t::F10_KNOB_TEXTURE_STREAMING, 0xf4e9_3d4c, 0x114, Textures, Now, t::F10_KNOB_TEXTURE_STREAMING_ABOUT),
    knob("grass_sun_occlusion", t::F10_KNOB_GRASS_SUN_OCCLUSION, 0x6dd5_8bc1, 0x154, Kind::LevelToHigh, Shadows, Now, t::F10_KNOB_GRASS_SUN_OCCLUSION_ABOUT),
    // Distances and texture streaming, read by the apply into the title's globals
    // (`lodScale` +0xD4, `texLodScale_Global` +0xD8, `smallCullThreshold` +0x10C,
    // `maxTexUpgradesPerFrame` +0x110).
    knob(DRAW_DISTANCE, t::F10_KNOB_DRAW_DISTANCE, 0x7eac_f84b, 0xd4, Kind::Choices(LOD_SCALES), World, Now, t::F10_KNOB_DRAW_DISTANCE_ABOUT).advanced(t::F10_RISK_BEYOND),
    knob("texture_distance", t::F10_KNOB_TEXTURE_DISTANCE, 0x0ddb_ca1a, 0xd8, Kind::Choices(TEX_SCALES), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_ABOUT),
    knob("small_cull", t::F10_KNOB_SMALL_CULL, 0x9fde_7360, 0x10c, Kind::Choices(CULL_SIZES), World, Now, t::F10_KNOB_SMALL_CULL_ABOUT),
    knob("texture_upgrades", t::F10_KNOB_TEXTURE_UPGRADES, 0xf8c7_fbf1, 0x110, Kind::Choices(UPGRADES), Textures, Now, t::F10_KNOB_TEXTURE_UPGRADES_ABOUT),
    knob("vehicle_detail_bias", t::F10_KNOB_VEHICLE_DETAIL_BIAS, 0x925b_aed0, 0x184, Kind::Choices(BIASES), World, Now, t::F10_KNOB_VEHICLE_DETAIL_BIAS_ABOUT).advanced(t::F10_RISK_BEYOND),
    // Sun occlusion terms read by the engine: screen-space +0xBC and height-map
    // +0x1C4, both clamped to [0, 1]; tinted see-through +0x150 and particles
    // +0x159 (bytes).
    knob("screen_space_sun", t::F10_KNOB_SCREEN_SPACE_SUN, 0x7aff_09dc, 0xbc, Kind::Choices(UNIT), Shadows, Now, t::F10_KNOB_SCREEN_SPACE_SUN_ABOUT),
    knob("height_map_sun", t::F10_KNOB_HEIGHT_MAP_SUN, 0xf41a_a961, 0x1c4, Kind::Choices(UNIT), Shadows, Now, t::F10_KNOB_HEIGHT_MAP_SUN_ABOUT),
    knob("tinted_alpha_occlusion", t::F10_KNOB_TINTED_ALPHA_OCCLUSION, 0xecf5_f31e, 0x150, Kind::Switch, Shadows, NextLaunch, t::F10_KNOB_TINTED_ALPHA_OCCLUSION_ABOUT),
    knob("particle_occlusion", t::F10_KNOB_PARTICLE_OCCLUSION, 0x8128_bd6f, 0x159, Kind::Switch, Shadows, NextLaunch, t::F10_KNOB_PARTICLE_OCCLUSION_ABOUT),
    knob("tree_tessellation", t::F10_KNOB_TREE_TESSELLATION, 0x0db5_2c49, 0x17c, Kind::Switch, World, Now, t::F10_KNOB_TREE_TESSELLATION_ABOUT),
    // `vrsEnabled` +0x1C9: one reader, the renderer's init
    // (`cmp byte [rax+1C9h], 1`); shipped false for every console.
    at_start(VARIABLE_RATE_SHADING, t::F10_KNOB_VARIABLE_RATE_SHADING, 0xf970_0874, 0x1c9, Kind::Switch, Gpu, Some(0), t::F10_KNOB_VARIABLE_RATE_SHADING_ABOUT).advanced(t::F10_KNOB_VARIABLE_RATE_SHADING_RISK),
    // The rest of what the title's console presets name, by collection offset.
    knob("title_upscaler_level", t::F10_KNOB_TITLE_UPSCALER_LEVEL, 0x7cef_da56, 0x54, Kind::Choices(UPSCALER_LEVELS), Camera, Reset, t::F10_KNOB_TITLE_UPSCALER_LEVEL_ABOUT).advanced(t::F10_KNOB_TITLE_UPSCALER_LEVEL_RISK),
    knob("skin_scattering", t::F10_KNOB_SKIN_SCATTERING, 0x76e4_a5a4, 0x78, Kind::LevelToHigh, Light, Reset, t::F10_KNOB_SKIN_SCATTERING_ABOUT).advanced(t::F10_RISK_UNTRIED),
    level("textures", t::F10_KNOB_TEXTURES, 0x8605_863e, 0x84, Textures, NextLaunch, t::F10_KNOB_TEXTURES_ABOUT).state(UNREAD),
    knob("async_compute", t::F10_KNOB_ASYNC_COMPUTE, 0x2fce_5d4f, 0xa0, Kind::Switch, Gpu, NextLaunch, t::F10_KNOB_ASYNC_COMPUTE_ABOUT).state(UNREAD),
    knob("damage_models", t::F10_KNOB_DAMAGE_MODELS, 0x0552_4475, 0xac, Kind::Switch, World, Now, t::F10_KNOB_DAMAGE_MODELS_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("decoration_size", t::F10_KNOB_DECORATION_SIZE, 0xac8e_df97, 0xb4, Kind::Choices(SHIFTS), World, Reset, t::F10_KNOB_DECORATION_SIZE_ABOUT).advanced(t::F10_KNOB_DECORATION_SIZE_RISK),
    level("deep_surface", t::F10_KNOB_DEEP_SURFACE, 0xc2da_44e4, 0xb8, World, Reset, t::F10_KNOB_DEEP_SURFACE_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("grass_distance", t::F10_KNOB_GRASS_DISTANCE, 0xe19d_3da4, 0xc8, Kind::Choices(SHOWN), World, Now, t::F10_KNOB_GRASS_DISTANCE_ABOUT).state(UNREAD),
    level("hair_memory", t::F10_KNOB_HAIR_MEMORY, 0x0406_8fa6, 0xcc, Hair, NextLaunch, t::F10_KNOB_HAIR_MEMORY_ABOUT).advanced(t::F10_RISK_UNTRIED_MEMORY),
    knob("motion_blur", t::F10_KNOB_MOTION_BLUR, 0x7d93_2e4b, 0x11c, Kind::Switch, Camera, Reset, t::F10_KNOB_MOTION_BLUR_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("motion_blur_limit", t::F10_KNOB_MOTION_BLUR_LIMIT, 0x263d_396e, 0x120, Kind::Choices(BLUR_LIMITS), Camera, Now, t::F10_KNOB_MOTION_BLUR_LIMIT_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("motion_blur_strength", t::F10_KNOB_MOTION_BLUR_STRENGTH, 0x0a51_158e, 0x124, Kind::Choices(BLUR_SCALES), Camera, Now, t::F10_KNOB_MOTION_BLUR_STRENGTH_ABOUT).advanced(t::F10_RISK_UNTRIED),
    level("surface_relief", t::F10_KNOB_SURFACE_RELIEF, 0xaa0a_86f2, 0x134, World, Now, t::F10_KNOB_SURFACE_RELIEF_ABOUT).state(UNREAD),
    level("rt_local", t::F10_KNOB_RT_LOCAL, 0xdbfc_d010, 0x13c, RayTracing, NextLaunch, t::F10_KNOB_RT_LOCAL_ABOUT).advanced(t::F10_KNOB_RT_LOCAL_RISK),
    knob("rt_far_lights", t::F10_KNOB_RT_FAR_LIGHTS, 0x513d_0a6c, 0x140, Kind::Switch, RayTracing, NextLaunch, t::F10_KNOB_RT_FAR_LIGHTS_ABOUT).ships(0).advanced(t::F10_KNOB_RT_FAR_LIGHTS_RISK),
    knob("see_through_shadows", t::F10_KNOB_SEE_THROUGH_SHADOWS, 0x007d_b903, 0x14c, Kind::LevelToHigh, Shadows, NextLaunch, t::F10_KNOB_SEE_THROUGH_SHADOWS_ABOUT).advanced(t::F10_RISK_UNTRIED),
    level("soft_shadows", t::F10_KNOB_SOFT_SHADOWS, 0x335f_99cf, 0x15c, Shadows, Reset, t::F10_KNOB_SOFT_SHADOWS_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("sharpening", t::F10_KNOB_SHARPENING, 0x9f90_65ee, 0x160, Kind::Switch, Camera, Now, t::F10_KNOB_SHARPENING_ABOUT).advanced(t::F10_KNOB_SHARPENING_RISK),
    knob("reflection_samples", t::F10_KNOB_REFLECTION_SAMPLES, 0x5463_499d, 0x168, Kind::Choices(SHOWN), Reflections, Now, t::F10_KNOB_REFLECTION_SAMPLES_ABOUT).state(UNREAD),
    knob("transfer_queues", t::F10_KNOB_TRANSFER_QUEUES, 0x53ae_4af3, 0x174, Kind::Switch, Gpu, NextLaunch, t::F10_KNOB_TRANSFER_QUEUES_ABOUT).state(UNREAD),
    level("vehicle_textures", t::F10_KNOB_VEHICLE_TEXTURES, 0x9ba9_f5bd, 0x188, Textures, NextLaunch, t::F10_KNOB_VEHICLE_TEXTURES_ABOUT).advanced(t::F10_RISK_MAY_CRASH),
    knob("hd_vehicles", t::F10_KNOB_HD_VEHICLES, 0xeb93_b34f, 0x18c, Kind::Choices(HD_VEHICLES), World, NextLaunch, t::F10_KNOB_HD_VEHICLES_ABOUT).advanced(t::F10_RISK_UNTRIED_MEMORY),
    knob("fog_full_size", t::F10_KNOB_FOG_FULL_SIZE, 0x8ac8_9895, 0x198, Kind::Switch, Air, Reset, t::F10_KNOB_FOG_FULL_SIZE_ABOUT).advanced(t::F10_KNOB_FOG_FULL_SIZE_RISK),
    knob("water_reflection_width", t::F10_KNOB_WATER_REFLECTION_WIDTH, 0xe63a_6729, 0x1a0, Kind::Choices(WATER_WIDTHS), Water, NextLaunch, t::F10_KNOB_WATER_REFLECTION_WIDTH_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("water_reflection_height", t::F10_KNOB_WATER_REFLECTION_HEIGHT, 0xe071_5b97, 0x1a4, Kind::Choices(WATER_HEIGHTS), Water, NextLaunch, t::F10_KNOB_WATER_REFLECTION_HEIGHT_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("water_screen_reflections", t::F10_KNOB_WATER_SCREEN_REFLECTIONS, 0x3140_9a4f, 0x1a8, Kind::Switch, Water, Now, t::F10_KNOB_WATER_SCREEN_REFLECTIONS_ABOUT).state(UNREAD),
    knob("water_waves", t::F10_KNOB_WATER_WAVES, 0x830e_e97f, 0x1b8, Kind::Choices(MEDIUM_HIGH), Water, NextLaunch, t::F10_KNOB_WATER_WAVES_ABOUT).advanced(t::F10_RISK_UNTRIED),
    level("weapon_textures", t::F10_KNOB_WEAPON_TEXTURES, 0xfda6_64e0, 0x1c0, Textures, NextLaunch, t::F10_KNOB_WEAPON_TEXTURES_ABOUT).advanced(t::F10_RISK_MAY_CRASH),
    level("time_cycle", t::F10_KNOB_TIME_CYCLE, 0x3b0a_a836, 0x1cc, Light, NextLaunch, t::F10_KNOB_TIME_CYCLE_ABOUT).advanced(t::F10_KNOB_TIME_CYCLE_RISK),
    knob("mip_bias", t::F10_KNOB_MIP_BIAS, 0xc017_3716, 0x1d0, Kind::Choices(MIP_BIASES), Textures, NextLaunch, t::F10_KNOB_MIP_BIAS_ABOUT).ships(0).advanced(t::F10_KNOB_MIP_BIAS_RISK),
    // Texture detail distances of single kinds, read by the apply like
    // `texLodScale_Global`; not in the console presets.
    knob("texture_distance_near", t::F10_KNOB_TEXTURE_DISTANCE_NEAR, 0x4704_ebe7, 0xdc, Kind::Choices(AT_QUARTER), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_NEAR_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_medium", t::F10_KNOB_TEXTURE_DISTANCE_MEDIUM, 0xc16b_86bb, 0xe0, Kind::Choices(AT_HALF), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_MEDIUM_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_low", t::F10_KNOB_TEXTURE_DISTANCE_LOW, 0xc5f8_6125, 0xe4, Kind::Choices(AT_1), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_LOW_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_buildings", t::F10_KNOB_TEXTURE_DISTANCE_BUILDINGS, 0x8877_6d5b, 0xe8, Kind::Choices(AT_1), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_BUILDINGS_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_objects", t::F10_KNOB_TEXTURE_DISTANCE_OBJECTS, 0x9ff5_2fcb, 0xec, Kind::Choices(AT_1), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_OBJECTS_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_hd", t::F10_KNOB_TEXTURE_DISTANCE_HD, 0xd1ef_eaa1, 0xf0, Kind::Choices(AT_1), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_HD_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_orphan_hd", t::F10_KNOB_TEXTURE_DISTANCE_ORPHAN_HD, 0x2f3a_e89a, 0xf4, Kind::Choices(AT_1), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_ORPHAN_HD_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_lod", t::F10_KNOB_TEXTURE_DISTANCE_LOD, 0x3cdb_e783, 0xf8, Kind::Choices(AT_2), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_LOD_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_slod1", t::F10_KNOB_TEXTURE_DISTANCE_SLOD1, 0xa729_9373, 0xfc, Kind::Choices(AT_4), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_SLOD1_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_slod2", t::F10_KNOB_TEXTURE_DISTANCE_SLOD2, 0x1c7c_7e17, 0x100, Kind::Choices(AT_8), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_SLOD2_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_slod3", t::F10_KNOB_TEXTURE_DISTANCE_SLOD3, 0x0a3c_d998, 0x104, Kind::Choices(AT_16), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_SLOD3_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("texture_distance_slod4", t::F10_KNOB_TEXTURE_DISTANCE_SLOD4, 0x792d_b76c, 0x108, Kind::Choices(AT_32), Textures, Now, t::F10_KNOB_TEXTURE_DISTANCE_SLOD4_ABOUT).advanced(t::F10_RISK_UNTRIED),
    knob("lens_flare_size", t::F10_KNOB_LENS_FLARE_SIZE, 0x0af3_377d, 0x118, Kind::Choices(FLARE_DIVISORS), Camera, NextLaunch, t::F10_KNOB_LENS_FLARE_SIZE_ABOUT).ships(2).advanced(t::F10_RISK_UNTRIED),
    // Video. The title makes its display targets once, at its start: 2, or 3
    // with `tripleBuffered`.
    knob(TRIPLE_BUFFERING, t::F10_KNOB_TRIPLE_BUFFERING, 0x492f_95e8, 0x20c, Kind::Switch, System, NextLaunch, t::F10_KNOB_TRIPLE_BUFFERING_ABOUT).advanced(t::F10_KNOB_TRIPLE_BUFFERING_RISK),
    knob("fullscreen_size", t::F10_KNOB_FULLSCREEN_SIZE, 0xd556_d2ea, 0x204, Kind::Choices(SHOWN), System, Reset, t::F10_KNOB_FULLSCREEN_SIZE_ABOUT).state(State::Elsewhere(Field::Internal, t::F10_STATE_SET_BY_OUTPUT)),
    knob("frame_rate_limit", t::F10_KNOB_FRAME_RATE_LIMIT, 0x72a4_5e99, 0x210, Kind::Choices(SHOWN), System, Now, t::F10_KNOB_FRAME_RATE_LIMIT_ABOUT).state(State::Elsewhere(Field::FpsCap, t::F10_KNOB_FRAME_RATE_LIMIT_STATE)),
    knob("vertical_sync", t::F10_KNOB_VERTICAL_SYNC, 0xe9e6_7b25, 0x214, Kind::Choices(SHOWN), System, Reset, t::F10_KNOB_VERTICAL_SYNC_ABOUT).state(State::Elsewhere(Field::Present, t::F10_KNOB_VERTICAL_SYNC_STATE)),
    knob("ui_overlay", t::F10_KNOB_UI_OVERLAY, 0x091f_9f90, 0x1e8, Kind::Switch, System, Reset, t::F10_KNOB_UI_OVERLAY_ABOUT).state(State::Elsewhere(Field::Internal, t::F10_STATE_SET_BY_OUTPUT)),
    knob("ui_size", t::F10_KNOB_UI_SIZE, 0x1388_07b2, 0x1ec, Kind::Choices(SHOWN), System, Reset, t::F10_KNOB_UI_SIZE_ABOUT).state(State::Elsewhere(Field::Internal, t::F10_STATE_SET_BY_OUTPUT)),
    knob("windowed", t::F10_KNOB_WINDOWED, 0x9d2b_9488, NO_MEMBER, Kind::Switch, System, NextLaunch, t::F10_KNOB_WINDOWED_ABOUT).state(State::Elsewhere(Field::Internal, t::F10_KNOB_WINDOWED_STATE)),
    knob("windowed_size", t::F10_KNOB_WINDOWED_SIZE, 0xc251_cdaa, NO_MEMBER, Kind::Choices(SHOWN), System, NextLaunch, t::F10_KNOB_WINDOWED_SIZE_ABOUT).state(State::Elsewhere(Field::Internal, t::F10_STATE_SET_BY_OUTPUT)),
    knob("pause_on_focus_loss", t::F10_KNOB_PAUSE_ON_FOCUS_LOSS, 0xea59_fe08, NO_MEMBER, Kind::Switch, System, NextLaunch, t::F10_KNOB_PAUSE_ON_FOCUS_LOSS_ABOUT).state(ABSENT),
    knob("card_name", t::F10_KNOB_CARD_NAME, 0x861a_2960, NO_MEMBER, Kind::Choices(SHOWN), System, NextLaunch, t::F10_KNOB_CARD_NAME_ABOUT).state(State::NoEffect(t::F10_KNOB_CARD_NAME_STATE)),
    // AI, audio, population, physics.
    level("ai_behaviour", t::F10_KNOB_AI_BEHAVIOUR, 0xc68a_48f6, 0x238, Ai, Now, t::F10_KNOB_AI_BEHAVIOUR_ABOUT).state(UNREAD),
    level("ai_components", t::F10_KNOB_AI_COMPONENTS, 0xb872_8ac4, 0x23c, Ai, Now, t::F10_KNOB_AI_COMPONENTS_ABOUT).state(UNREAD),
    level("ai_motion", t::F10_KNOB_AI_MOTION, 0xcf56_65ac, 0x240, Ai, Now, t::F10_KNOB_AI_MOTION_ABOUT).state(UNREAD),
    level("ai_time_slices", t::F10_KNOB_AI_TIME_SLICES, 0x4f02_8b0a, 0x244, Ai, Now, t::F10_KNOB_AI_TIME_SLICES_ABOUT).advanced(t::F10_RISK_UNTRIED),
    level("audio_voices", t::F10_KNOB_AUDIO_VOICES, 0xeea9_8f72, 0x258, Audio, Now, t::F10_KNOB_AUDIO_VOICES_ABOUT).state(UNREAD),
    level("audio_ambisonics", t::F10_KNOB_AUDIO_AMBISONICS, 0xaa89_813c, 0x25c, Audio, Now, t::F10_KNOB_AUDIO_AMBISONICS_ABOUT).state(UNREAD),
    level("audio_groups", t::F10_KNOB_AUDIO_GROUPS, 0x4245_174d, 0x260, Audio, Now, t::F10_KNOB_AUDIO_GROUPS_ABOUT).state(UNREAD),
    level("audio_metrics", t::F10_KNOB_AUDIO_METRICS, 0x6c11_da67, 0x264, Audio, Now, t::F10_KNOB_AUDIO_METRICS_ABOUT).state(UNREAD),
    knob("audio_slow_updates", t::F10_KNOB_AUDIO_SLOW_UPDATES, 0x9b53_df33, 0x268, Kind::Switch, Audio, Now, t::F10_KNOB_AUDIO_SLOW_UPDATES_ABOUT).state(UNREAD),
    level("people_density", t::F10_KNOB_PEOPLE_DENSITY, 0x1d87_d273, 0x280, Population, Now, t::F10_KNOB_PEOPLE_DENSITY_ABOUT).state(UNREAD),
    level("traffic_density", t::F10_KNOB_TRAFFIC_DENSITY, 0x1b79_fb20, 0x284, Population, Now, t::F10_KNOB_TRAFFIC_DENSITY_ABOUT).state(UNREAD),
    level("physics", t::F10_KNOB_PHYSICS, 0x0ba0_192e, 0x298, Physics, Now, t::F10_KNOB_PHYSICS_ABOUT).advanced(t::F10_KNOB_PHYSICS_RISK),
    // What the title's own hidden graphics menu has besides.
    knob("anisotropic_filtering", t::F10_KNOB_ANISOTROPIC_FILTERING, 0xc46a_b757, 0x48, Kind::Choices(SHOWN), Textures, Reset, t::F10_KNOB_ANISOTROPIC_FILTERING_ABOUT).state(RESET_ONLY),
    knob("desired_fps", t::F10_KNOB_DESIRED_FPS, 0x64c0_d88e, 0x4c, Kind::Choices(SHOWN), System, Now, t::F10_KNOB_DESIRED_FPS_ABOUT).state(UNREAD),
    knob("overall_quality", t::F10_KNOB_OVERALL_QUALITY, 0x6fa3_00dc, 0x5c, Kind::Choices(SHOWN), System, Now, t::F10_KNOB_OVERALL_QUALITY_ABOUT).state(UNREAD),
    knob("fsr_sharpening", t::F10_KNOB_FSR_SHARPENING, 0x60aa_515d, 0xc0, Kind::Choices(SHOWN), Camera, Now, t::F10_KNOB_FSR_SHARPENING_ABOUT).state(UNREAD),
    knob("fur", t::F10_KNOB_FUR, 0x7f0d_bee6, 0xc4, Kind::Choices(MEDIUM_HIGH), Hair, Now, t::F10_KNOB_FUR_ABOUT).advanced(t::F10_RISK_UNTRIED),
    level("people_textures", t::F10_KNOB_PEOPLE_TEXTURES, 0xa8d2_e681, 0x12c, Textures, NextLaunch, t::F10_KNOB_PEOPLE_TEXTURES_ABOUT).state(UNREAD),
    level("people_prop_textures", t::F10_KNOB_PEOPLE_PROP_TEXTURES, 0xb449_51e0, 0x130, Textures, NextLaunch, t::F10_KNOB_PEOPLE_PROP_TEXTURES_ABOUT).advanced(t::F10_RISK_MAY_CRASH),
    knob("rt_moving_things", t::F10_KNOB_RT_MOVING_THINGS, 0xf8d9_e6c0, 0x141, Kind::Switch, RayTracing, NextLaunch, t::F10_KNOB_RT_MOVING_THINGS_ABOUT).ships(1).advanced(t::F10_RISK_UNTRIED),
    knob("scene_scale", t::F10_KNOB_SCENE_SCALE, 0x56d2_5a85, 0x144, Kind::Choices(SCENE_SCALES), Camera, Reset, t::F10_KNOB_SCENE_SCALE_ABOUT).advanced(t::F10_KNOB_SCENE_SCALE_RISK),
    knob("long_shadows", t::F10_KNOB_LONG_SHADOWS, 0xe565_cabb, 0x158, Kind::Switch, Shadows, Now, t::F10_KNOB_LONG_SHADOWS_ABOUT).state(UNREAD),
    knob("sharpening_strength", t::F10_KNOB_SHARPENING_STRENGTH, 0xbfa8_9537, 0x164, Kind::Choices(SHOWN), Camera, Now, t::F10_KNOB_SHARPENING_STRENGTH_ABOUT).state(UNREAD),
    knob("map_smoothing", t::F10_KNOB_MAP_SMOOTHING, 0xe778_2a0f, 0x1c8, Kind::Switch, Camera, Now, t::F10_KNOB_MAP_SMOOTHING_ABOUT).state(UNREAD),
    knob("graphics_card", t::F10_KNOB_GRAPHICS_CARD, 0x7c9e_4cac, 0x1f4, Kind::Choices(SHOWN), System, NextLaunch, t::F10_KNOB_GRAPHICS_CARD_ABOUT).state(State::Elsewhere(Field::Internal, t::F10_STATE_PORT_CHOOSES)),
    knob("monitor", t::F10_KNOB_MONITOR, 0xe666_7002, 0x1f8, Kind::Choices(SHOWN), System, Reset, t::F10_KNOB_MONITOR_ABOUT).state(State::Elsewhere(Field::Internal, t::F10_STATE_PORT_CHOOSES)),
];

/// The key of the title's triple buffering.
pub const TRIPLE_BUFFERING: &str = "triple_buffering";

/// The key of the sun's shadow maps, whose Low is not the smallest
/// ([`preset_choice`]).
pub const SUN_CASCADES: &str = "sun_cascades";

/// The key of the title's draw distance, which the title keeps in a global too.
pub const DRAW_DISTANCE: &str = "draw_distance";

/// The key of the title's variable rate shading, which a card may not be able
/// to do ([`crate::hub::title_unavailable`]).
pub const VARIABLE_RATE_SHADING: &str = "variable_rate_shading";

/// The number of members.
pub const KNOB_COUNT: usize = KNOBS.len();

/// The member with settings key `key`.
pub fn by_key(key: &str) -> Option<usize> {
    KNOBS.iter().position(|knob| knob.key == key)
}

/// The title's case-sensitive joaat (one-at-a-time) hash of `name`.
pub fn joaat(name: &str) -> u32 {
    let mut hash: u32 = 0;
    for byte in name.bytes() {
        hash = hash.wrapping_add(u32::from(byte));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

/// One member store of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Store {
    /// Collection offset.
    pub offset: u32,
    /// The value, little-endian; `width` bytes of it are stored.
    pub value: u32,
    /// 1 or 4 bytes.
    pub width: u8,
    /// The title defers this member to its frame reset.
    pub deferred: bool,
}

/// The values a title request asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TitleRequest {
    pub stores: Vec<Store>,
}

impl TitleRequest {
    /// The stores of every member set in `choices` (index = [`KNOBS`],
    /// value = choice index).
    pub fn of(choices: &[Option<u8>; KNOB_COUNT]) -> TitleRequest {
        TitleRequest::with_restore(choices, &[None; KNOB_COUNT])
    }

    /// [`TitleRequest::of`], plus the raw value in `restore` of a member left
    /// to the title (`None` in `choices`): the title's own value read before
    /// this run first asked the member, so giving a member back to the
    /// title takes effect now instead of at the next launch.
    pub fn with_restore(choices: &[Option<u8>; KNOB_COUNT], restore: &[Option<u32>; KNOB_COUNT]) -> TitleRequest {
        let stores = KNOBS
            .iter()
            .zip(choices.iter().zip(restore))
            .filter(|(knob, _)| knob.state.adjustable() && knob.applies != Applies::NextLaunch)
            .filter_map(|(knob, (choice, own))| {
                let value = match choice {
                    Some(choice) => knob.kind.bits(*choice)?,
                    None => (*own)?,
                };
                Some(knob.store(value))
            })
            .collect();
        TitleRequest { stores }
    }

    pub fn is_empty(&self) -> bool {
        self.stores.is_empty()
    }

    /// Splits off the members the title applies at its next update: asked
    /// together with a deferred member they would follow it to the
    /// frame reset (the title's diff flags the whole copy). `self`
    /// keeps the deferred ones.
    pub fn take_live(&mut self) -> TitleRequest {
        let (deferred, live) = self.stores.iter().partition(|s| s.deferred);
        self.stores = deferred;
        TitleRequest { stores: live }
    }
}

impl Knob {
    fn store(&self, value: u32) -> Store {
        let deferred = self.applies == Applies::TitleReset;
        Store { offset: self.offset, value, width: self.kind.width(), deferred }
    }
}

/// The stores of the members the title reads once at its init: the choice, or
/// the title's shipped value where nothing is chosen ([`Knob::own`]).
///
/// `shipped` answers what the title's preset for this console says of a member
/// ([`crate::profiles::shipped`]). It stands in for [`Knob::own`] where the
/// title keeps the member in its own settings file: a quality level it never
/// writes there.
pub fn start_stores(choices: &[Option<u8>; KNOB_COUNT], shipped: impl Fn(usize) -> Option<u32>) -> Vec<Store> {
    let own = |index: usize, knob: &Knob| knob.own.or_else(|| (!knob.kind.is_level()).then(|| shipped(index)).flatten());
    (KNOBS.iter().zip(choices).enumerate())
        .filter(|(_, (knob, _))| knob.state.adjustable() && knob.applies == Applies::NextLaunch)
        .filter_map(|(index, (knob, choice))| choice.map_or_else(|| own(index, knob), |c| knob.kind.bits(c)).map(|value| knob.store(value)))
        .collect()
}

/// The members a preset sets: every ordinary quality-level member.
pub fn preset_members() -> impl Iterator<Item = usize> {
    (KNOBS.iter().enumerate()).filter(|(_, k)| k.kind.is_level() && k.state.adjustable() && k.advanced.is_none()).map(|(i, _)| i)
}

/// What the preset of quality `level` asks of member `index`: that level, or
/// the member's highest below it.
///
/// The Low preset asks Medium of the sun's shadow maps. Their side by level is
/// 1536, 1280, 2048, 4096 (the title's table): Low has 44 % more pixels than
/// Medium.
pub fn preset_choice(index: usize, level: u8) -> u8 {
    let knob = &KNOBS[index];
    let level = if knob.key == SUN_CASCADES { level.max(1) } else { level };
    knob.kind.at_level(level)
}
