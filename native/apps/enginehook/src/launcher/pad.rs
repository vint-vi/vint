//! A pad in the launcher: what its buttons mean here, with the repeat of a
//! held direction. Nothing of the game's input runs: the pads are only read,
//! on the window's own timer, while the window is in front. Nothing is ever
//! written to a pad (no rumble, no light), and no thread is kept.
//!
//! The reading itself is the host's reader for a window outside the game
//! (`enginehook-pads`, `DeskPads`): XInput, the PlayStation pads read directly and
//! the other pads, as the player's settings of the game have them. It is
//! behind [`Pads`] so that the tests can script a pad. While the window is
//! not in front, and before the game starts, the reader rests.

use enginehook_pads::{DeskFamily, DeskPads};

use super::scene::{Family, Way};

pub(super) use enginehook_pads::desk_buttons::{A, B, DOWN, LEFT, LEFT_SHOULDER as PREVIOUS, MENU, RIGHT, RIGHT_SHOULDER as NEXT, UP, VIEW, X, Y};

/// One pad at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Seen {
    pub family: Family,
    pub buttons: u32,
    /// The left stick, right and up positive, -1 to 1.
    pub stick: (f32, f32),
}

/// What reads the pads.
pub(super) trait Pads {
    /// The pads that are connected now. `sony`, `others`: the player's
    /// choices for PlayStation pads read directly and for the other pads.
    fn read(&mut self, sony: bool, others: bool) -> Vec<Seen>;
    /// Nothing is read until the next [`Pads::read`]: the window is not in
    /// front, or the game starts.
    fn rest(&mut self);
}

/// What a button asks of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Press {
    Way(Way),
    Accept,
    Back,
    Third,
    Fourth,
    /// The shoulder buttons: the page before, the page after.
    Previous,
    Next,
    /// Full screen.
    View,
    /// Straight to Play.
    Menu,
}

/// How far the stick must lean to count as a direction.
const LEAN: f32 = 0.6;
/// A held direction goes again after this long, then at this pace.
const FIRST_MS: u64 = 420;
const AGAIN_MS: u64 = 110;
/// The pace of the reading: while a pad is in use, while one only lies
/// there, and how long "in use" lasts after the last press.
pub(super) const QUICK_MS: u32 = 16;
pub(super) const SLOW_MS: u32 = 100;
const IN_USE_MS: u64 = 10_000;
/// How long a pad is looked for after Windows said a device came or the
/// window came to the front: the reader finds a pad a moment after it starts.
const LOOK_MS: u64 = 5_000;

#[derive(Default)]
pub(super) struct Reader {
    /// What was down at the last reading; `None`: nothing was read yet, so
    /// what is held now (the button that closed the game) counts for nothing.
    held: Option<u32>,
    /// The direction that is held, and when it goes again.
    way: Option<(Way, u64)>,
    /// When a pad was last used.
    used: Option<u64>,
    connected: bool,
    /// Until when a pad is looked for although none is seen.
    looks_until: u64,
}

fn way_of(buttons: u32, stick: (f32, f32)) -> Option<Way> {
    let cross = [(UP, Way::Up), (DOWN, Way::Down), (LEFT, Way::Left), (RIGHT, Way::Right)];
    if let Some((_, way)) = cross.into_iter().find(|(bit, _)| buttons & bit != 0) {
        return Some(way);
    }
    let (x, y) = stick;
    if x.abs().max(y.abs()) < LEAN {
        None
    } else if x.abs() > y.abs() {
        Some(if x > 0.0 { Way::Right } else { Way::Left })
    } else {
        Some(if y > 0.0 { Way::Up } else { Way::Down })
    }
}

impl Reader {
    /// Takes a reading at `now` (milliseconds of any clock that only goes
    /// on). What was pressed since the last one comes back, with the family
    /// of the pad it was pressed on.
    pub fn step(&mut self, now: u64, pads: &[Seen]) -> (Vec<Press>, Option<Family>) {
        self.connected = !pads.is_empty();
        let buttons = pads.iter().fold(0, |all, pad| all | pad.buttons);
        let stick = pads.iter().map(|p| p.stick).fold((0.0, 0.0), |a: (f32, f32), b| if b.0.abs().max(b.1.abs()) > a.0.abs().max(a.1.abs()) { b } else { a });
        let way = way_of(buttons, stick);
        let Some(before) = self.held.replace(buttons) else {
            // The first reading: a direction that is held does not start either.
            self.way = way.map(|way| (way, u64::MAX));
            return (Vec::new(), None);
        };
        let mut out = Vec::new();
        match (way, self.way) {
            (Some(way), Some((held, again))) if way == held => {
                if now >= again {
                    out.push(Press::Way(way));
                    self.way = Some((way, now + AGAIN_MS));
                }
            }
            (Some(way), _) => {
                out.push(Press::Way(way));
                self.way = Some((way, now + FIRST_MS));
            }
            (None, _) => self.way = None,
        }
        let pressed = buttons & !before;
        let meanings = [(A, Press::Accept), (B, Press::Back), (X, Press::Third), (Y, Press::Fourth), (PREVIOUS, Press::Previous), (NEXT, Press::Next), (VIEW, Press::View), (MENU, Press::Menu)];
        out.extend(meanings.into_iter().filter(|(bit, _)| pressed & bit != 0).map(|(_, press)| press));
        let active = |pad: &&Seen| pad.buttons != 0 || way_of(0, pad.stick).is_some();
        // A PlayStation pad another program translates is seen twice: its own
        // pictures are the right ones.
        let used: Vec<Family> = pads.iter().filter(active).map(|pad| pad.family).collect();
        let family = if used.contains(&Family::Shapes) { Some(Family::Shapes) } else { used.first().copied() };
        if family.is_some() {
            self.used = Some(now);
        }
        let family = family.filter(|_| !out.is_empty());
        (out, family)
    }

    /// How long until the next reading; `None`: no pad is connected, and
    /// nothing is read until Windows says a device came.
    pub fn pace(&self, now: u64) -> Option<u32> {
        let in_use = self.used.is_some_and(|used| now.saturating_sub(used) < IN_USE_MS);
        (self.connected || now < self.looks_until).then_some(if in_use { QUICK_MS } else { SLOW_MS })
    }

    /// A pad may have come: look for one for a while.
    pub fn look(&mut self, now: u64) {
        self.looks_until = now + LOOK_MS;
    }

    /// The window was away: what is held when it comes back counts for nothing.
    pub fn forget(&mut self) {
        (self.held, self.way) = (None, None);
    }
}

/// The host's reader, alive only between a reading and the next rest.
#[derive(Default)]
pub(super) struct Desk {
    pads: Option<(DeskPads, bool, bool)>,
}

impl Pads for Desk {
    fn read(&mut self, sony: bool, others: bool) -> Vec<Seen> {
        if self.pads.as_ref().is_some_and(|(_, s, o)| (*s, *o) != (sony, others)) {
            // One reader at a time: the old one goes before the new one comes.
            self.pads = None;
        }
        let (pads, ..) = self.pads.get_or_insert_with(|| (DeskPads::new(sony, others), sony, others));
        let seen = |pad: enginehook_pads::DeskPad| Seen {
            family: if pad.family == DeskFamily::Sony { Family::Shapes } else { Family::Letters },
            buttons: pad.buttons,
            stick: pad.left,
        };
        pads.read().into_iter().map(seen).collect()
    }

    fn rest(&mut self) {
        self.pads = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(buttons: u32, stick: (f32, f32)) -> [Seen; 1] {
        [Seen { family: Family::Letters, buttons, stick }]
    }

    #[test]
    fn a_press_counts_once_and_what_was_held_before_never() {
        let mut reader = Reader::default();
        assert_eq!(reader.step(0, &pad(A, (0.0, 0.0))), (vec![], None), "held from before the window");
        assert_eq!(reader.step(16, &pad(A, (0.0, 0.0))).0, []);
        assert_eq!(reader.step(32, &pad(0, (0.0, 0.0))).0, []);
        assert_eq!(reader.step(48, &pad(A | Y, (0.0, 0.0))), (vec![Press::Accept, Press::Fourth], Some(Family::Letters)));
        assert_eq!(reader.step(64, &pad(A | Y, (0.0, 0.0))).0, []);
        assert_eq!(reader.step(80, &pad(B, (0.0, 0.0))).0, [Press::Back]);
    }

    #[test]
    fn a_held_direction_goes_again_after_a_wait_and_then_at_a_pace() {
        let mut reader = Reader::default();
        reader.step(0, &pad(0, (0.0, 0.0)));
        let mut times = Vec::new();
        for now in (16..=800).step_by(16) {
            if reader.step(now, &pad(DOWN, (0.0, 0.0))).0 == [Press::Way(Way::Down)] {
                times.push(now);
            }
        }
        assert_eq!(times[..4], [16, 448, 560, 672]);
        assert_eq!(reader.step(816, &pad(0, (0.0, 0.0))).0, []);
        assert_eq!(reader.step(832, &pad(0, (0.0, -0.9))).0, [Press::Way(Way::Down)], "the stick is the cross too");
        assert_eq!(reader.step(848, &pad(0, (0.9, -0.5))).0, [Press::Way(Way::Right)], "another way starts at once");
        assert_eq!(reader.step(864, &pad(0, (0.3, 0.3))).0, [], "a stick at rest drifts");
    }

    #[test]
    fn the_family_is_of_the_pad_that_was_pressed() {
        let mut reader = Reader::default();
        let two = |buttons: u32| [Seen { family: Family::Letters, buttons: 0, stick: (0.0, 0.0) }, Seen { family: Family::Shapes, buttons, stick: (0.0, 0.0) }];
        reader.step(0, &two(0));
        assert_eq!(reader.step(16, &two(X)), (vec![Press::Third], Some(Family::Shapes)));
    }

    #[test]
    fn a_translated_playstation_pad_keeps_its_own_pictures() {
        let mut reader = Reader::default();
        let twice = |buttons: u32| [Seen { family: Family::Letters, buttons, stick: (0.0, 0.0) }, Seen { family: Family::Shapes, buttons, stick: (0.0, 0.0) }];
        reader.step(0, &twice(0));
        assert_eq!(reader.step(16, &twice(A)), (vec![Press::Accept], Some(Family::Shapes)), "one press, not two");
    }

    #[test]
    fn the_reading_slows_down_when_the_pad_lies_and_ends_without_one() {
        let mut reader = Reader::default();
        assert_eq!(reader.pace(0), None, "nothing read yet");
        reader.step(0, &pad(0, (0.0, 0.0)));
        assert_eq!(reader.pace(0), Some(SLOW_MS));
        reader.step(100, &pad(A, (0.0, 0.0)));
        assert_eq!(reader.pace(200), Some(QUICK_MS));
        assert_eq!(reader.pace(100 + IN_USE_MS), Some(SLOW_MS));
        reader.step(20_000, &[]);
        assert_eq!(reader.pace(20_000), None);
        reader.look(20_000);
        assert_eq!((reader.pace(20_100), reader.pace(20_000 + LOOK_MS)), (Some(SLOW_MS), None), "a device came");
    }
}
