//! The keyboard and mouse bindings: which key does what, the names of the
//! keys, and the text file the player may edit. The launcher writes the file
//! and the game reads it, both through here.
//!
//! A letter means its place on a US keyboard: `W` is the key above `S` on
//! every layout ([`crate::controls::LETTER_POSITIONS`]).

use std::io;
use std::path::Path;

/// Most keys one action takes; more in the file is an error of its line.
pub const MOST_KEYS: usize = 4;

/// The wheel's two directions as key codes: Windows assigns neither.
pub const WHEEL_UP: u8 = 0x0E;
pub const WHEEL_DOWN: u8 = 0x0F;
/// The mouse that moves, for the pictures only: no key, and no action has it.
pub const MOUSE_MOVES: u8 = 0x07;
/// For the pictures only: this one stays empty, the one before it says it all.
pub const NO_PICTURE: u8 = 0xFF;

/// Up to [`MOST_KEYS`] virtual keys; the free places are 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keys([u8; MOST_KEYS]);

impl Keys {
    #[must_use]
    pub const fn of(keys: &[u8]) -> Keys {
        let mut all = [0; MOST_KEYS];
        let mut i = 0;
        while i < keys.len() {
            all[i] = keys[i];
            i += 1;
        }
        Keys(all)
    }

    pub fn iter(&self) -> impl Iterator<Item = u8> + '_ {
        self.0.iter().copied().filter(|&key| key != 0)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0[0] == 0
    }

    #[must_use]
    pub fn contains(&self, key: u8) -> bool {
        self.iter().any(|k| k == key)
    }

    /// `Shift, Enter`, or `none`.
    #[must_use]
    pub fn text(&self) -> String {
        if self.is_empty() { "none".to_owned() } else { self.iter().map(key_name).collect::<Vec<_>>().join(", ") }
    }
}

/// Where the player is, as far as the keys go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Foot,
    /// At the wheel of a car, a motorbike or a boat.
    Driver,
    Passenger,
    /// Flying a helicopter or a plane.
    Pilot,
    /// A menu of the title or its map.
    Menu,
}

impl Place {
    pub const ALL: [Place; 5] = [Place::Foot, Place::Driver, Place::Passenger, Place::Pilot, Place::Menu];
}

/// Whose keys the picture of a control shows. A text may name a control of
/// another place than the one the player is in, or name it under a menu. It may
/// also name a control that has a key of its own: the button's key does the
/// other things of the button and leaves this one out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Meant {
    /// Those of the place the player is in.
    #[default]
    Now,
    Flying,
    Riding,
    OnFoot,
    SwitchCharacter,
    SpecialAbility,
    /// The second button of the special ability, where a pad presses two.
    SpecialAbilityToo,
    WeaponWheel,
    Throw,
    SwapWeapon,
    Shoulder,
    Radar,
    Dive,
    Parachute,
    VehicleDuck,
    /// What the moving mouse does: the camera, the choice in an open wheel.
    Mouse,
    /// The right stick as such, for a task.
    RightStick,
    /// The reel of a fishing rod.
    Reel,
    /// A button of the choice of the character.
    Choosing,
    /// An interaction on the button that reloads and hits: it has another key.
    Interaction,
    /// What the key that reloads does with that button.
    Hit,
}

impl Meant {
    /// In the order of their numbers.
    pub const ALL: [Meant; 21] = [
        Meant::Now,
        Meant::Flying,
        Meant::Riding,
        Meant::OnFoot,
        Meant::SwitchCharacter,
        Meant::SpecialAbility,
        Meant::SpecialAbilityToo,
        Meant::WeaponWheel,
        Meant::Throw,
        Meant::SwapWeapon,
        Meant::Shoulder,
        Meant::Radar,
        Meant::Dive,
        Meant::Parachute,
        Meant::VehicleDuck,
        Meant::Mouse,
        Meant::RightStick,
        Meant::Reel,
        Meant::Choosing,
        Meant::Interaction,
        Meant::Hit,
    ];

    /// One control, which is on one button.
    #[must_use]
    pub fn one_control(self) -> bool {
        !matches!(
            self,
            Meant::Now
                | Meant::Flying
                | Meant::Riding
                | Meant::OnFoot
                | Meant::Mouse
                | Meant::RightStick
                | Meant::Reel
                | Meant::Choosing
        )
    }

    /// For the next picture of the same mark.
    #[must_use]
    pub fn next_picture(self) -> Meant {
        if self == Meant::SpecialAbility { Meant::SpecialAbilityToo } else { self }
    }

    /// By the name of the title's control, as a text has it: `INPUT_...`.
    #[must_use]
    pub fn of(control: &[u8]) -> Meant {
        const NAMES: [(&[u8], Meant); 25] = [
            (b"INPUT_SHOW_SWITCH_CHARACTER", Meant::SwitchCharacter),
            // The title's texts name these four for that choice and nothing else.
            (b"INPUT_SCRIPT_RB", Meant::Choosing),
            (b"INPUT_SCRIPT_RLEFT", Meant::Choosing),
            (b"INPUT_SCRIPT_RUP", Meant::Choosing),
            (b"INPUT_SCRIPT_RRIGHT", Meant::Choosing),
            (b"INPUT_SPECIAL_ABILITY", Meant::SpecialAbility),
            (b"INPUT_OPEN_WHEEL_MENU", Meant::WeaponWheel),
            (b"INPUT_QUICK_THROW_AIM", Meant::Throw),
            (b"INPUT_QUICK_SWAP_WEAPON", Meant::SwapWeapon),
            (b"INPUT_SWITCH_SHOULDER", Meant::Shoulder),
            (b"INPUT_SELECT_RADAR_MODE", Meant::Radar),
            (b"INPUT_DIVE", Meant::Dive),
            (b"INPUT_PARACHUTE_DEPLOY", Meant::Parachute),
            (b"INPUT_VEH_DUCK", Meant::VehicleDuck),
            (b"INPUTGROUP_LOOK", Meant::Mouse),
            (b"INPUT_LOOK_LR", Meant::RightStick),
            (b"INPUT_VEH_SLOWMO_UD", Meant::RightStick),
            (b"INPUT_INTERACT_NEG", Meant::Interaction),
            (b"INPUT_INTERACT_LOCKON_NEG", Meant::Interaction),
            (b"INPUT_SHOVE", Meant::Interaction),
            (b"INPUT_RELOAD", Meant::Hit),
            (b"INPUT_THROW_CANCEL", Meant::Hit),
            (b"INPUT_MELEE_ATTACK", Meant::Hit),
            (b"INPUT_MELEE_ATTACK_HOLD_ON", Meant::Hit),
            (b"INPUT_MELEE_GRAPPLE_ATTACK", Meant::Hit),
        ];
        let name = control.split(|c| b"~|,\0".contains(c)).next().unwrap_or_default();
        if let Some(&(_, meant)) = NAMES.iter().find(|(whole, _)| name.eq_ignore_ascii_case(whole)) {
            return meant;
        }
        // Those of a menu and of a script, and all that have the same key in a
        // menu, are pressed where the text is read. A passenger's and a
        // turret's say nothing about the driver.
        const STARTS: [(&[u8], Meant); 13] = [
            (b"INPUT_VEH_FLY_", Meant::Flying),
            (b"INPUT_VEH_PLANE_", Meant::Flying),
            (b"INPUT_VEH_HELI_", Meant::Flying),
            (b"INPUTGROUP_FLY", Meant::Flying),
            (b"INPUT_VEH_PASSENGER_", Meant::Now),
            (b"INPUT_VEH_TURRET_", Meant::Now),
            (b"INPUT_VEH_", Meant::Riding),
            (b"INPUT_DUCK", Meant::OnFoot),
            (b"INPUT_DIVE", Meant::OnFoot),
            (b"INPUT_PARACHUTE_", Meant::OnFoot),
            (b"INPUTGROUP_HUD_QUICK_SELECT_R", Meant::Mouse),
            (b"INPUTGROUP_MINIGAME_FISHING_R", Meant::Reel),
            (b"INPUT_MINIGAME_FISHING_RIGHT_", Meant::Reel),
        ];
        let is = |start: &[u8]| control.get(..start.len()).is_some_and(|c| c.eq_ignore_ascii_case(start));
        STARTS.iter().find(|(start, _)| is(start)).map_or(Meant::Now, |&(_, meant)| meant)
    }
}

/// When an action's keys are read. Those of one place win there over the same
/// key of an action that is always read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Always,
    OnFoot,
    /// In a car, on a motorbike or in a boat, also as a passenger.
    Riding,
    Driving,
    Flying,
    InMenus,
    /// With a fishing rod in the hands. No [`Place`]: the other keys go on
    /// doing what they do, also one that has a second meaning here.
    Fishing,
    /// While the key of [`Action::SwitchCharacter`] shows the choice of the
    /// character, at any [`Place`]. These keys do nothing else then.
    Choosing,
}

impl When {
    /// Whether the action is one of this place's own.
    #[must_use]
    pub fn only_in(self, place: Place) -> bool {
        match self {
            When::Always | When::Fishing | When::Choosing => false,
            When::OnFoot => place == Place::Foot,
            When::Riding => matches!(place, Place::Driver | Place::Passenger),
            When::Driving => place == Place::Driver,
            When::Flying => place == Place::Pilot,
            When::InMenus => place == Place::Menu,
        }
    }

    #[must_use]
    pub fn reads(self, place: Place) -> bool {
        self == When::Always || self.only_in(place)
    }

    fn meets(self, other: When) -> bool {
        (self == other && matches!(self, When::Always | When::Choosing)) || Place::ALL.iter().any(|&p| self.only_in(p) && other.only_in(p))
    }
}

/// What the file and the launcher say about an action.
pub struct About {
    pub action: Action,
    /// The name in the file.
    pub name: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub when: When,
    pub default: Keys,
}

macro_rules! actions {
    ($($action:ident $when:ident $name:literal [$($key:expr),*] $label:literal $help:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Action { $($action),* }

        /// Every action, in the order of the file and of the launcher.
        pub const ACTIONS: &[About] = &[$(About {
            action: Action::$action,
            name: $name,
            label: $label,
            help: $help,
            when: When::$when,
            default: Keys::of(&[$($key),*]),
        }),*];
    };
}

const MOUSE1: u8 = 1;
const MOUSE2: u8 = 2;
const MOUSE3: u8 = 4;
const MOUSE4: u8 = 5;
const MOUSE5: u8 = 6;
const BACKSPACE: u8 = 0x08;
const TAB: u8 = 0x09;
const ENTER: u8 = 0x0D;
/// Either Shift; the left and the right one have codes of their own.
pub const SHIFT: u8 = 0x10;
pub const CTRL: u8 = 0x11;
pub const ALT: u8 = 0x12;
const CAPS_LOCK: u8 = 0x14;
const ESC: u8 = 0x1B;
const SPACE: u8 = 0x20;

actions! {
    Forward Always "MoveUp" [b'W'] "Forward, accelerate" "Walks forward. In a vehicle, the throttle";
    Back Always "MoveDown" [b'S'] "Back, brake" "Walks back. In a vehicle, the brake and reverse";
    Left Always "MoveLeft" [b'A'] "Left" "Walks or steers left";
    Right Always "MoveRight" [b'D'] "Right" "Walks or steers right";
    Fire Always "RT" [MOUSE1] "Fire" "The right trigger. In a vehicle you drive, a mouse button here fires instead of accelerating";
    Aim Always "LT" [MOUSE2] "Aim" "The left trigger. In a vehicle you drive, a mouse button here aims instead of braking";
    Sprint Always "Sprint" [SHIFT] "Sprint" "The button that sprints in the game's own pad layout. Tap it to run faster";
    Jump Always "Jump" [SPACE] "Jump, climb, block" "The button that jumps in the game's own pad layout";
    Reload Always "Reload" [b'R'] "Reload, hit" "The button that reloads in the game's own pad layout. Without a gun, the light attack";
    Crouch Always "Crouch" [CTRL] "Crouch" "The button that crouches in the game's own pad layout";
    Rb Always "RB" [b'Q', MOUSE5] "Cover" "The right bumper. A throw is not on this key: it has its own";
    Interact Always "Interact" [b'E'] "Interact, talk" "Right on the directional pad, without what else that button does";
    Y Always "Y" [b'F'] "Enter or leave a vehicle" "The Y button. On foot also what the game offers on the button that reloads";
    Lb Always "LB" [TAB] "Weapon wheel" "Hold for the wheel, tap to put the weapon away. In the air, the next weapon";
    WeaponNext Always "NextWeapon" [WHEEL_DOWN] "Next weapon" "While aiming on foot, zooms out";
    WeaponPrev Always "PreviousWeapon" [WHEEL_UP] "Previous weapon" "While aiming on foot, zooms in. In a vehicle, the next weapon";
    Throw Always "Throw" [b'G'] "Throw, detonate" "Hold to aim the grenade in the wheel, let go to throw. Sets off a sticky bomb";
    LookBehind Always "LookBehind" [b'C'] "Look behind" "While held";
    Focus Always "Focus" [CAPS_LOCK, MOUSE4] "Special ability" "The special ability of the character";
    Camera Always "Camera" [b'V'] "Change the camera" "The next camera distance";
    FirstPerson Always "FirstPerson" [b'B'] "First person view" "Into the first person view and back. Only with First person view on, under Game";
    View Always "View" [b'M'] "Map" "The View button";
    Radar Always "Radar" [b'Z'] "Radar" "While held, the choice of the radar";
    SwitchCharacter Always "SwitchCharacter" [ALT] "Change character" "While held, the choice of the character: its keys are at the end of the list";
    Waink Always "Waink" [b'T'] "WAiNK" "Opens the WAiNK app of the phone, also while a message is on the screen. Not in a vehicle";
    PadUp Always "DpadUp" [crate::controls::VK_UP] "Phone" "Up on the directional pad";
    PadDown Always "DpadDown" [crate::controls::VK_DOWN] "Directional pad down" "Down on the directional pad";
    PadLeft Always "DpadLeft" [crate::controls::VK_LEFT] "Directional pad left" "Left on the directional pad";
    PadRight Always "DpadRight" [crate::controls::VK_RIGHT] "Directional pad right" "Right on the directional pad";
    Menu Always "Menu" [ESC, b'P'] "Pause" "The Menu button";
    A Always "A" [ENTER] "Confirm" "The A button, whatever it does";
    B Always "B" [BACKSPACE] "Cancel" "The B button, whatever it does";
    X Always "X" [] "X button" "The X button, whatever it does";
    Ls Always "LS" [] "Left stick press" "A press of the left stick, whatever it does";
    Rs Always "RS" [MOUSE3] "Focus the camera" "A press of the right stick";
    MouseStick Always "RightStickMouse" [b'N'] "Mouse as the right stick" "While held, the mouse moves the right stick. The locks and wires of a car need no key";
    LookUp Always "LookUp" [b'I'] "Look up" "The right stick, for tasks that ask for it";
    LookDown Always "LookDown" [b'K'] "Look down" "The right stick, for tasks that ask for it";
    LookLeft Always "LookLeft" [b'J'] "Look left" "The right stick, for tasks that ask for it";
    LookRight Always "LookRight" [b'L'] "Look right" "The right stick, for tasks that ask for it";
    Lights Always "Headlights" [b'H'] "Headlights, roof" "In a vehicle: tap for the lights, hold for the roof";
    Shoulder OnFoot "Shoulder" [b'X'] "Other shoulder" "On foot: aims over the other shoulder";
    Radio Riding "Radio" [b'Q'] "Radio" "In a car or boat: tap for the next station, hold for the wheel";
    RadioNext Riding "RadioNext" [0xBE] "Next station" "In a car or boat";
    RadioPrev Riding "RadioPrevious" [0xBC] "Previous station" "In a car or boat";
    Duck Riding "Duck" [b'X'] "Duck" "In a car: keeps the head down";
    Handbrake Driving "Handbrake" [SPACE] "Handbrake" "In cars and on motorbikes. A bicycle jumps";
    Horn Driving "Horn" [b'E'] "Horn" "While driving";
    LeanForward Driving "LeanForward" [SHIFT] "Lean forward" "While driving: the left stick up";
    LeanBack Driving "LeanBack" [CTRL] "Lean back" "While driving: the left stick down";
    PitchForward Flying "AircraftPitchForward" [0x68, SHIFT] "Nose down" "While flying: the left stick up";
    PitchBack Flying "AircraftPitchBack" [0x65, CTRL] "Nose up" "While flying: the left stick down";
    RollLeft Flying "AircraftRollLeft" [0x64, b'Q'] "Roll left" "While flying: the left stick left";
    RollRight Flying "AircraftRollRight" [0x66, b'E'] "Roll right" "While flying: the left stick right";
    YawLeft Flying "AircraftYawLeft" [b'A'] "Turn left in flight" "While flying: the X button";
    YawRight Flying "AircraftYawRight" [b'D'] "Turn right in flight" "While flying: the B button";
    AirFire Flying "AircraftFire" [SPACE] "Fire in flight" "While flying: the right bumper";
    Gear Flying "AircraftGear" [b'G'] "Landing gear" "While flying: a press of the left stick";
    MenuBack InMenus "MenuBack" [ESC] "Back in menus" "In menus and in the phone: the B button";
    Reel Fishing "Reel" [SPACE] "Reel in" "While fishing: hold to reel the line in. Let go when it is about to break";
    ReelOut Fishing "ReelOut" [SHIFT] "Let the line out" "While fishing: hold to give the fish line";
    ToJason Choosing "SwitchToJason" [b'Q', MOUSE4] "Switch to Jason" "With Change character held";
    ToLucia Choosing "SwitchToLucia" [b'E', MOUSE5] "Switch to Lucia" "With Change character held";
    PartnerInDanger Choosing "SwitchToPartnerInDanger" [b'X'] "Switch to a partner in danger" "With Change character held: the X button";
    PartnerMeet Choosing "MeetPartner" [b'F'] "Meet up with your partner" "With Change character held: the Y button";
    PartnerBag Choosing "HandOverBag" [b'G'] "Hand over a bag" "With Change character held, next to your partner: the B button";
    PartnerAsk Choosing "AskPartner" [b'T'] "Ask your partner" "With Change character held: the A button, for what the game offers to ask";
    TakeWeapon Choosing "TakeWeapon" [b'C'] "Take your partner's weapon" "With Change character held, next to your partner: LB, only for this";
}

impl Action {
    #[must_use]
    pub fn about(self) -> &'static About {
        &ACTIONS[self as usize]
    }
}

/// The keys of every action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bindings([Keys; ACTIONS.len()]);

impl Default for Bindings {
    fn default() -> Self {
        Bindings(std::array::from_fn(|i| ACTIONS[i].default))
    }
}

impl Bindings {
    #[must_use]
    pub fn keys(&self, action: Action) -> &Keys {
        &self.0[action as usize]
    }

    pub fn set(&mut self, action: Action, keys: Keys) {
        self.0[action as usize] = keys;
    }

    /// The other actions read at the same time that have one of `action`'s
    /// keys.
    pub fn shared_with(&self, action: Action) -> impl Iterator<Item = &'static About> + '_ {
        let keys = self.keys(action);
        ACTIONS.iter().filter(move |other| {
            other.action != action && other.when.meets(action.about().when) && keys.iter().any(|key| self.keys(other.action).contains(key))
        })
    }

    /// Reads the file's text. A line that cannot be read leaves its action
    /// as the defaults have it; the answer names those lines.
    #[must_use]
    pub fn parse(text: &str) -> (Bindings, Vec<String>) {
        let mut bindings = Bindings::default();
        let mut wrong = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim_start_matches('\u{FEFF}');
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            if format_line(line).is_some() {
                continue;
            }
            match read_line(line) {
                Ok((action, keys)) => bindings.set(action, keys),
                Err(why) => wrong.push(format!("line {}: {why}", i + 1)),
            }
        }
        (bindings, wrong)
    }
}

/// The number of a `Format = 4` line.
fn format_line(line: &str) -> Option<u32> {
    let (name, number) = line.split('#').next()?.split_once('=')?;
    let name = name.trim().trim_start_matches('\u{FEFF}');
    name.eq_ignore_ascii_case("Format").then(|| number.trim().parse().unwrap_or(0))
}

fn read_line(line: &str) -> Result<(Action, Keys), String> {
    let (name, keys) = line.split_once('=').ok_or("no = in it")?;
    let name = name.trim();
    let about = ACTIONS.iter().find(|a| a.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no action is called {name}"))?;
    let keys = keys.trim();
    if keys.is_empty() || keys.eq_ignore_ascii_case("none") {
        return Ok((about.action, Keys::default()));
    }
    let mut all = Vec::new();
    for name in keys.split(',').map(str::trim) {
        let key = key_code(name).ok_or_else(|| format!("no key is called {name}"))?;
        if reserved(key) {
            return Err(format!("{name} has a use of its own in the game window"));
        }
        if !all.contains(&key) {
            all.push(key);
        }
    }
    if all.len() > MOST_KEYS {
        return Err(format!("more than {MOST_KEYS} keys"));
    }
    Ok((about.action, Keys::of(&all)))
}

/// The keys the program itself takes in the game: F6 to F11, `[` and `]`
/// (F6 is the frame log's unless the settings file names another).
#[must_use]
pub fn reserved(key: u8) -> bool {
    matches!(key, 0x75..=0x7A | 0xDB | 0xDD)
}

/// The keys that have a name of their own; the first name of a code is the
/// one written.
const NAMES: &[(&str, u8)] = &[
    ("Mouse1", MOUSE1),
    ("Mouse2", MOUSE2),
    ("Mouse3", MOUSE3),
    ("Mouse4", MOUSE4),
    ("Mouse5", MOUSE5),
    ("WheelUp", WHEEL_UP),
    ("WheelDown", WHEEL_DOWN),
    ("Backspace", BACKSPACE),
    ("Tab", TAB),
    ("Enter", ENTER),
    ("Shift", SHIFT),
    ("Ctrl", CTRL),
    ("Alt", ALT),
    ("CapsLock", CAPS_LOCK),
    ("Esc", ESC),
    ("Space", SPACE),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", crate::controls::VK_LEFT),
    ("Up", crate::controls::VK_UP),
    ("Right", crate::controls::VK_RIGHT),
    ("Down", crate::controls::VK_DOWN),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("NumMultiply", 0x6A),
    ("NumAdd", 0x6B),
    ("NumSubtract", 0x6D),
    ("NumDecimal", 0x6E),
    ("NumDivide", 0x6F),
    ("LeftShift", 0xA0),
    ("RightShift", 0xA1),
    ("LeftCtrl", 0xA2),
    ("RightCtrl", 0xA3),
    ("LeftAlt", 0xA4),
    ("RightAlt", 0xA5),
    ("Semicolon", 0xBA),
    ("Equals", 0xBB),
    ("Comma", 0xBC),
    ("Minus", 0xBD),
    ("Period", 0xBE),
    ("Slash", 0xBF),
    ("Backquote", 0xC0),
    ("Backslash", 0xDC),
    ("Quote", 0xDE),
];

#[must_use]
pub fn key_name(key: u8) -> String {
    match key {
        b'0'..=b'9' | b'A'..=b'Z' => char::from(key).to_string(),
        0x60..=0x69 => format!("Num{}", key - 0x60),
        0x70..=0x7B => format!("F{}", key - 0x6F),
        _ => NAMES.iter().find(|(_, k)| *k == key).map_or_else(|| format!("0x{key:02X}"), |(name, _)| (*name).to_owned()),
    }
}

/// A key by its name, or by its Windows code as `0x..`.
#[must_use]
pub fn key_code(name: &str) -> Option<u8> {
    if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
        return u8::from_str_radix(hex, 16).ok().filter(|key| (1..0xFF).contains(key));
    }
    (1..0xFF_u8).find(|&key| key_name(key).eq_ignore_ascii_case(name))
}

const HEADER: &str = "\
# The keyboard and mouse of EngineHook. The game reads this file again when it
# is saved, also while it runs. The launcher changes it under Keys.
#
# Name = key, key        none: no key
#
# A letter means its place on a US keyboard, whatever the layout prints.
# Other keys: Mouse1 to Mouse5, WheelUp, WheelDown, Shift, Ctrl, Alt, Space,
# Enter, Esc, Tab, CapsLock, Backspace, Insert, Delete, Home, End, PageUp,
# PageDown, Up, Down, Left, Right, Num0 to Num9, F1 to F5, F12.
# F6 to F11, [ and ] belong to the program. Delete a line for its default.

# Which default keys this file knows. Leave it.
Format = 4
";

/// The file with `bindings`, as it is first written.
#[must_use]
pub fn file_text(bindings: &Bindings) -> String {
    let mut text = HEADER.to_owned();
    let mut when = None;
    for about in ACTIONS {
        if when != Some(about.when) {
            when = Some(about.when);
            text += match about.when {
                When::Always => "\n",
                When::OnFoot => "\n# Only on foot\n",
                When::Riding => "\n# Only in a car, on a motorbike or in a boat, also as a passenger\n",
                When::Driving => "\n# Only while driving\n",
                When::Flying => "\n# Only while flying\n",
                When::InMenus => "\n# Only in menus and on the map\n",
                When::Fishing => "\n# Only with a fishing rod, beside what the key does on foot\n",
                When::Choosing => "\n# Only with the key of SwitchCharacter held: the keys do nothing else then\n",
            };
        }
        text += &line_of(about, bindings.keys(about.action));
    }
    text
}

fn line_of(about: &About, keys: &Keys) -> String {
    format!("{:<32} # {}\n", format!("{} = {}", about.name, keys.text()), about.label)
}

fn is_line_of(line: &str, about: &About) -> bool {
    let line = line.trim_start_matches('\u{FEFF}').split('#').next().unwrap_or_default();
    line.split_once('=').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case(about.name))
}

/// `text` with the keys of one action changed; the other lines stay as the
/// player has them.
#[must_use]
pub fn with_keys(text: &str, action: Action, keys: Keys) -> String {
    let about = action.about();
    let mut new = Some(line_of(about, &keys));
    let mut out = String::new();
    for line in text.lines() {
        if is_line_of(line, about) {
            // A name written twice is written once.
            out += &new.take().unwrap_or_default();
        } else {
            out += line;
            out.push('\n');
        }
    }
    out + &new.unwrap_or_default()
}

/// Writes the file whole: a reader never sees half of it.
pub fn save(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    enginehook_contract::durable::save(path, text)
}

/// The file's text; a file that is not there is the defaults'.
pub fn load(path: &Path) -> io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(file_text(&Bindings::default())),
        read => read,
    }
}

mod upgrade;
pub use upgrade::{same_key, upgraded};

/// Brings a file of older defaults up to date and keeps the old one beside
/// it. `Ok(true)`: it was one.
pub fn bring_up_to_date(path: &Path) -> io::Result<bool> {
    let old = match std::fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        read => read?,
    };
    let Some(new) = upgraded(&old) else {
        return Ok(false);
    };
    save(&path.with_extension("old.ini"), &old)?;
    save(path, &new)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
