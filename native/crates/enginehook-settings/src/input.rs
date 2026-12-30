// VINT, 2026-12-30. Use the standard HUD and settings shortcuts on native pads.
//! The keys the overlay and the menu take, from the title client's own
//! keyboard messages (`WM_KEYDOWN` virtual-key codes). Nothing here asks the
//! system for focus or input: the client's message handler hands each key
//! down to [`crate::hub::key`] and drops the ones it answers `true` for.
//!
//! F9 and F10 are always taken. While the menu is open every navigation key
//! below is taken too, so the title never sees menu input.

/// A key the overlay or the menu acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Cycles the performance overlay.
    F9,
    /// Opens or closes the menu.
    F10,
    Up,
    Down,
    Left,
    Right,
    /// The next tab (`Tab`, `Page Down`).
    NextTab,
    /// The previous tab (`Shift+Tab`, `Page Up`).
    PreviousTab,
    /// The next and the previous group (`Shift+Down`, `Shift+Up`).
    NextGroup,
    PreviousGroup,
    /// The first and the last row (`Home`, `End`).
    First,
    Last,
    /// `Right`, a button's press, or the way to the setting that decides.
    Enter,
    /// Closes the menu.
    Escape,
    /// The row back to its default (`Delete`, `Backspace`).
    Reset,
}

/// Win32 virtual-key codes.
pub mod vk {
    pub const BACK: u32 = 0x08;
    pub const TAB: u32 = 0x09;
    pub const RETURN: u32 = 0x0D;
    pub const ESCAPE: u32 = 0x1B;
    pub const PRIOR: u32 = 0x21;
    pub const NEXT: u32 = 0x22;
    pub const END: u32 = 0x23;
    pub const HOME: u32 = 0x24;
    pub const LEFT: u32 = 0x25;
    pub const UP: u32 = 0x26;
    pub const RIGHT: u32 = 0x27;
    pub const DOWN: u32 = 0x28;
    pub const DELETE: u32 = 0x2E;
    pub const F1: u32 = 0x70;
    pub const F9: u32 = 0x78;
    pub const F10: u32 = 0x79;
}

/// The key a virtual-key code is, with Shift held or not.
pub fn from_vk(code: u32, shift: bool) -> Option<Key> {
    Some(match code {
        vk::F9 => Key::F9,
        vk::F10 => Key::F10,
        vk::UP if shift => Key::PreviousGroup,
        vk::DOWN if shift => Key::NextGroup,
        vk::UP => Key::Up,
        vk::DOWN => Key::Down,
        vk::HOME => Key::First,
        vk::END => Key::Last,
        vk::LEFT => Key::Left,
        vk::RIGHT => Key::Right,
        vk::TAB if shift => Key::PreviousTab,
        vk::TAB | vk::NEXT => Key::NextTab,
        vk::PRIOR => Key::PreviousTab,
        vk::RETURN => Key::Enter,
        vk::ESCAPE => Key::Escape,
        vk::DELETE | vk::BACK => Key::Reset,
        _ => return None,
    })
}

/// Edges detected on individual controllers before their inputs are merged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadShortcuts {
    pub counter: bool,
    pub menu: bool,
}

/// What the menu reads of a gamepad: which of these are held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pad {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    /// A / Cross, B / Circle, X / Square.
    pub accept: bool,
    pub back: bool,
    pub reset: bool,
    /// Shoulder buttons: tabs.
    pub previous_tab: bool,
    pub next_tab: bool,
    /// Triggers: groups.
    pub previous_group: bool,
    pub next_group: bool,
}

impl Pad {
    /// The key it stands for; the first of several held at once.
    fn key(self) -> Option<Key> {
        [
            (self.back, Key::Escape),
            (self.accept, Key::Enter),
            (self.reset, Key::Reset),
            (self.previous_tab, Key::PreviousTab),
            (self.next_tab, Key::NextTab),
            (self.previous_group, Key::PreviousGroup),
            (self.next_group, Key::NextGroup),
            (self.up, Key::Up),
            (self.down, Key::Down),
            (self.left, Key::Left),
            (self.right, Key::Right),
        ]
        .into_iter()
        .find_map(|(held, key)| held.then_some(key))
    }
}

/// Turns a held pad into key presses: one at once, and for the directions
/// more while held.
#[derive(Clone, Copy, Debug, Default)]
pub struct PadKeys {
    held: Option<Key>,
    /// When the next repeat is due, on the caller's clock in milliseconds.
    next: u64,
}

impl PadKeys {
    /// Until the first repeat, and between two.
    pub const FIRST_MS: u64 = 380;
    pub const EVERY_MS: u64 = 85;

    /// The key press due at `now`, if any.
    pub fn step(&mut self, pad: Pad, now: u64) -> Option<Key> {
        let key = pad.key();
        if key != self.held {
            self.held = key;
            self.next = now + Self::FIRST_MS;
            return key;
        }
        let repeats = matches!(key, Some(Key::Up | Key::Down | Key::Left | Key::Right));
        if !repeats || now < self.next {
            return None;
        }
        self.next = now + Self::EVERY_MS;
        key
    }

    /// Whatever is held now presses nothing until let go (the menu opens).
    pub fn mute(&mut self, pad: Pad) {
        *self = PadKeys { held: pad.key(), next: u64::MAX };
    }
}
