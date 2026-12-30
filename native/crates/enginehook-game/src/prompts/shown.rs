// VINT, 2026-12-30. Distinguish fixed PlayStation pictures from live controller switching.
//! What each icon shows now. The title's lookup of a class by its name comes
//! here first ([`answer`]): the name of one of its icons becomes that of the
//! live icon, and the names the live icons ask for become those of the
//! pictures of the device used last.
//!
//! The answers are worked out when that device, the pad, the player's keys
//! or what the player is doing changes, never per lookup.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};

use enginehook_keys::bindings::{MOUSE_MOVES, Meant, NO_PICTURE};
use enginehook_keys::controls::PadControl;

use super::live::{
    CAP, Has, MOUSE, NOTHING, OURS, PLACES, STATE, STATES, TITLES_OWN, asked_place, key_name, live_name, middle_name,
    pad_name, state_name, titles_name,
};
use super::{Style, controls, labels_for};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadPictures {
    Xbox,
    PlayStation,
    Active,
}

/// Where the choice of the pictures comes from. All three are asked on the
/// title's own threads, `pick` and `changes` once a frame for each prompt on
/// the screen.
#[derive(Clone, Copy)]
pub struct Pictures {
    /// Draw one fixed layout or live pictures for both pads.
    pub pad: PadPictures,
    /// What to show now; `None`: the title's own.
    pub pick: fn() -> Option<Style>,
    /// The keys of each button, for each of [`Meant::ALL`].
    pub keys: fn() -> [Vec<(PadControl, Vec<u8>)>; MEANT],
    /// Another number whenever `keys` may say something else.
    pub changes: fn() -> u32,
}

type Name = &'static [u8];

const MEANT: usize = Meant::ALL.len();

/// The icons are numbered from 4 to 59.
const ICONS: usize = 64;

/// The class for each place of each icon.
type Places = [[Name; PLACES]; ICONS];

struct Table {
    /// With the keys of each of [`Meant::ALL`].
    places: [Places; MEANT],
    /// Which [`STATE`] this is.
    state: usize,
}

const EMPTY: Places = [[NOTHING.as_bytes(); PLACES]; ICONS];

pub(super) struct Shown {
    pictures: OnceLock<Pictures>,
    has: Mutex<Option<Has>>,
    /// The icons with a live class, as bits.
    live: AtomicU64,
    /// What `table` was made for ([`key`]); `u64::MAX` before the first.
    made_for: AtomicU64,
    table: RwLock<Table>,
    /// The first exchange was logged.
    exchanged: AtomicBool,
}

pub(super) static SHOWN: Shown = Shown::new();

fn kept(text: String) -> Name {
    Box::leak(text.into_boxed_str()).as_bytes()
}

/// The name of each class that may be an answer, made once.
struct Names {
    titles: Vec<Name>,
    live: [Vec<Name>; MEANT],
    pad: Vec<Name>,
    keys: Vec<Name>,
    middle: Vec<Name>,
    states: Vec<Name>,
}

fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let numbers = || 0..ICONS as u32;
        Names {
            titles: numbers().map(titles_name).map(kept).collect(),
            live: Meant::ALL.map(|meant| numbers().map(|number| kept(live_name(number, meant))).collect()),
            pad: numbers().map(pad_name).map(kept).collect(),
            keys: (0..super::all_labels().len()).map(key_name).map(kept).collect(),
            middle: (0..super::all_labels().len()).map(middle_name).map(kept).collect(),
            states: (0..STATES).map(state_name).map(kept).collect(),
        }
    })
}

fn key(style: Option<Style>, changes: u32) -> u64 {
    let style = match style {
        None => 0,
        Some(Style::KeyCaps) => 1,
        Some(Style::PlayStation) => 2,
    };
    style << 32 | u64::from(changes)
}

impl Shown {
    pub(super) const fn new() -> Self {
        Shown {
            pictures: OnceLock::new(),
            has: Mutex::new(None),
            live: AtomicU64::new(0),
            made_for: AtomicU64::new(u64::MAX),
            table: RwLock::new(Table { places: [EMPTY; MEANT], state: 0 }),
            exchanged: AtomicBool::new(false),
        }
    }

    /// `false` when it was told before.
    pub(super) fn use_pictures(&self, pictures: Pictures) -> bool {
        self.pictures.set(pictures).is_ok()
    }

    pub(super) fn pad(&self) -> PadPictures {
        self.pictures.get().map_or(PadPictures::Xbox, |p| p.pad)
    }

    /// The movie served has these classes; `false` when an earlier one has
    /// others, and this one must not be served.
    pub(super) fn serves(&self, new: &Has) -> bool {
        let mut has = self.has.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(old) = &*has {
            return old == new;
        }
        *has = Some(new.clone());
        self.live.store(new.live.iter().fold(0, |all, number| all | 1 << number), Ordering::Release);
        true
    }

    /// The class to look up in place of the one of this name, for a control
    /// of `meant`.
    pub(super) fn answer(&self, name: &[u8], meant: Meant) -> Option<Name> {
        if let Some(ours) = name.strip_prefix(OURS.as_bytes()) {
            if ours == STATE.as_bytes() {
                return Some(names().states[self.state()?]);
            }
            let [number, meant, place] = asked_place(std::str::from_utf8(ours).ok()?)?;
            // The icon asks for this place once the one before has its picture.
            if place == 1 && !self.exchanged.load(Ordering::Relaxed) && !self.exchanged.swap(true, Ordering::Relaxed) {
                tracing::info!(icon = number, "prompts: a live icon exchanged its first picture");
            }
            let table = self.table.read().unwrap_or_else(PoisonError::into_inner);
            return table.places.get(meant)?.get(number)?.get(place).copied();
        }
        let number = std::str::from_utf8(name.strip_prefix(TITLES_OWN.as_bytes())?).ok()?.parse::<usize>().ok()?;
        let live = self.live.load(Ordering::Acquire);
        if number >= ICONS || live & 1 << number == 0 {
            return None;
        }
        let one_button = || controls(number as u32).is_some_and(|controls| controls.len() == 1);
        let meant = if meant.one_control() && !one_button() { Meant::Now } else { meant };
        Some(names().live[meant as usize][number])
    }

    /// The state now, with the table made again when something changed.
    fn state(&self) -> Option<usize> {
        let pictures = self.pictures.get()?;
        // Before the keys are read: a change meanwhile makes it anew.
        let (style, changes) = ((pictures.pick)(), (pictures.changes)());
        let key = key(style, changes);
        if self.made_for.load(Ordering::Acquire) != key {
            let has = self.has.lock().unwrap_or_else(PoisonError::into_inner);
            let mut table = self.table.write().unwrap_or_else(PoisonError::into_inner);
            // Another thread may have been first.
            if self.made_for.load(Ordering::Acquire) != key {
                let before = self.made_for.load(Ordering::Acquire);
                let has = has.as_ref()?;
                // One after the other: the stack of a title thread may be small.
                for (into, keys) in table.places.iter_mut().zip(&(pictures.keys)()) {
                    *into = places(has, style, keys);
                }
                table.state = (table.state + 1) % STATES;
                self.made_for.store(key, Ordering::Release);
                if before >> 32 != key >> 32 {
                    tracing::info!("prompts: {}", what(style));
                }
            }
            return Some(table.state);
        }
        Some(self.table.read().unwrap_or_else(PoisonError::into_inner).state)
    }
}

fn what(style: Option<Style>) -> &'static str {
    match style {
        None => "the title's own button pictures",
        Some(Style::KeyCaps) => "the player's keys",
        Some(Style::PlayStation) => "PlayStation buttons",
    }
}

/// Whether `control` has `key`, one of those that are only for the pictures.
fn drawn_by(keys: &[(PadControl, Vec<u8>)], control: PadControl, key: u8) -> bool {
    keys.iter().any(|(to, keys)| *to == control && keys.first() == Some(&key))
}

/// Left and right of a whole stick that has keys for these two only.
fn turned_only(keys: &[(PadControl, Vec<u8>)], controls: &[PadControl]) -> Option<[PadControl; 2]> {
    use PadControl as C;
    let &[up, left @ (C::LeftStickLeft | C::RightStickLeft), down, right] = controls else { return None };
    let has_key = |control| keys.iter().any(|(to, _)| *to == control);
    (!has_key(up) && !has_key(down) && has_key(left)).then_some([left, right])
}

/// The classes in every place, for the pictures of `style`. A button without
/// a key that can be drawn keeps the title's picture.
fn places(has: &Has, style: Option<Style>, keys: &[(PadControl, Vec<u8>)]) -> Places {
    let names = names();
    let mut all = EMPTY;
    for &number in &has.live {
        let at = number as usize;
        all[at][0] = names.titles[at];
        match style {
            None => {}
            Some(Style::PlayStation) if has.pad.contains(&number) => all[at][0] = names.pad[at],
            Some(Style::PlayStation) => {}
            Some(Style::KeyCaps) => {
                let Some(mut controls) = controls(number) else { continue };
                for (key, picture) in [(MOUSE_MOVES, MOUSE), (NO_PICTURE, NOTHING)] {
                    if controls.iter().all(|&control| drawn_by(keys, control, key)) {
                        all[at][0] = picture.as_bytes();
                    }
                }
                if all[at][0] != names.titles[at] {
                    continue;
                }
                let mut pictures = &names.keys;
                let turned = turned_only(keys, controls);
                if let Some(turned) = &turned {
                    (controls, pictures) = (turned, &names.middle);
                }
                let class = |label: &str| Some(pictures[has.labels.iter().position(|l| *l == label)?]);
                let classes: Option<Vec<Name>> =
                    labels_for(keys, controls).and_then(|labels| labels.into_iter().map(class).collect());
                if let Some(classes) = classes {
                    all[at][0] = CAP.as_bytes();
                    all[at][1..=classes.len()].copy_from_slice(&classes);
                }
            }
        }
    }
    all
}

/// [`Shown::answer`] for the title's icon movie.
pub fn answer(name: &[u8], meant: Meant) -> Option<&'static [u8]> {
    SHOWN.answer(name, meant)
}

#[cfg(test)]
mod tests;
