//! What each action does in the title: the pad buttons it presses, the
//! title's own controls it gives a value, and the controls it holds back
//! because its button means them too.

use enginehook_keys::bindings::{Action, Place};

use super::*;

/// The hash the title names a control by.
pub(super) const fn control(name: &str) -> u32 {
    hashed(&["INPUT_", name])
}

/// The hash the title has for a name, here in parts.
pub(super) const fn hashed(parts: &[&str]) -> u32 {
    const fn mix(mut hash: u32, bytes: &[u8]) -> u32 {
        let mut i = 0;
        while i < bytes.len() {
            hash = hash.wrapping_add(bytes[i].to_ascii_lowercase() as u32);
            hash = hash.wrapping_add(hash << 10);
            hash ^= hash >> 6;
            i += 1;
        }
        hash
    }
    let (mut hash, mut i) = (0, 0);
    while i < parts.len() {
        hash = mix(hash, parts[i].as_bytes());
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

pub(super) const NEXT_WEAPON: u32 = control("NEXT_WEAPON");
pub(super) const PREV_WEAPON: u32 = control("PREV_WEAPON");
pub(super) const ZOOM_IN: u32 = control("SNIPER_ZOOM_IN_SECONDARY");
pub(super) const ZOOM_OUT: u32 = control("SNIPER_ZOOM_OUT_SECONDARY");
pub(super) const SWITCH_SHOULDER: u32 = control("SWITCH_SHOULDER");
pub(super) const QUICK_THROW_AIM: u32 = control("QUICK_THROW_AIM");
pub(super) const DETONATE: u32 = control("DETONATE");
pub(super) const SCOPED_DETONATE: u32 = control("SCOPED_DETONATE");
pub(super) const SPECIAL_ABILITY: u32 = control("SPECIAL_ABILITY");
pub(super) const PARACHUTE: u32 = control("PARACHUTE_DEPLOY");
pub(super) const NEXT_CAMERA: u32 = control("NEXT_CAMERA_ALT");
pub(super) const MAP: u32 = control("MAP");
pub(super) const RADAR: u32 = control("SELECT_RADAR_MODE");
/// Opens the WAiNK app. The phone's own control opens what a message on the
/// screen puts there, this one does not look at it.
pub(super) const PHONE_CAMERA: u32 = control("PHONE_CAMERA");
pub(super) const SWITCH_CHARACTER: u32 = control("SHOW_SWITCH_CHARACTER");
/// What the panel of that choice reads: its own controls, so that a button
/// pressed for something else can leave them out.
pub(super) const CHOOSE_OTHER: u32 = control("SWITCH_CHARACTER");
pub(super) const CHOOSE_A: u32 = control("SCRIPT_RDOWN");
pub(super) const CHOOSE_B: u32 = control("SCRIPT_RRIGHT");
pub(super) const CHOOSE_X: u32 = control("SCRIPT_RLEFT");
pub(super) const CHOOSE_Y: u32 = control("SCRIPT_RUP");
pub(super) const CHOOSE_LB: u32 = control("SCRIPT_LB");
pub(super) const LOOK_BEHIND: u32 = control("LOOK_BEHIND");
pub(super) const DIVE: u32 = control("DIVE");
pub(super) const QUICK_SWAP: u32 = control("QUICK_SWAP_WEAPON");
pub(super) const WEAPON_SPECIAL_TWO: u32 = control("WEAPON_SPECIAL_TWO");
pub(super) const WEAPON_SUB_ACTION: u32 = control("WEAPON_SUB_ACTION");
pub(super) const TOGGLE_HOLSTER: u32 = control("TOGGLE_HOLSTER");
const VEH_TOGGLE_HOLSTER: u32 = control("VEH_TOGGLE_HOLSTER");
pub(super) const OPEN_WHEEL: u32 = control("OPEN_WHEEL_MENU");
pub(super) const VEH_NEXT_WEAPON: u32 = control("VEH_SELECT_NEXT_WEAPON");
pub(super) const FLY_NEXT_WEAPON: u32 = control("VEH_FLY_SELECT_NEXT_WEAPON");
pub(super) const VEH_DUCK: u32 = control("VEH_DUCK");
pub(super) const VEH_LIGHTS: u32 = control("VEH_HEADLIGHT_NEXT");
const VEH_LIGHTS_TOO: u32 = control("VEH_HEADLIGHT");
pub(super) const VEH_ROOF: u32 = control("VEH_ROOF");
pub(super) const NEXT_RADIO: u32 = control("VEH_NEXT_RADIO");
pub(super) const PREV_RADIO: u32 = control("VEH_PREV_RADIO");
pub(super) const VEH_JUMP: u32 = control("VEH_JUMP");
pub(super) const VEH_SHUFFLE: u32 = control("VEH_SHUFFLE");
pub(super) const VEH_HANDBRAKE_ALT: u32 = control("VEH_HANDBRAKE_ALT");
pub(super) const VEH_CAR_AIM: u32 = control("VEH_CAR_AIM");
/// Where a button reels in: that button, and the one that turns it round. The
/// name is written so in the title.
pub(super) const REEL_IN: u32 = control("MINIGAME_FISHING_MANUAL_REEL_IN");
pub(super) const REEL_OUT_TOO: u32 = control("MINIGAME_FISHING_MANUAL_REEL_OUT_MODIFER");
/// On the button of the default key that reels in.
pub(super) const KEEP_FISH: u32 = control("MINIGAME_FISHING_KEEP_FISH");
pub(super) const VEHICLE_AIMS: &[u32] =
    &[control("VEH_AIM"), VEH_CAR_AIM, control("VEH_BOAT_AIM"), control("VEH_PLANE_AIM")];

/// The controls that tell the player's pad layout: reload, jump, sprint,
/// crouch, and the trigger that fires.
pub const LAYOUT_CONTROLS: [u32; 5] =
    [control("RELOAD"), control("JUMP"), control("SPRINT"), control("DUCK"), control("ATTACK")];

macro_rules! asked {
    ($($(#[$about:meta])* $asked:ident $name:literal;)* @hash: $($(#[$told:meta])* $plain:ident $hash:literal;)*) => {
        /// The title's controls that tell what the player is doing, by being
        /// on or off, and by the stick that moves them.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Asked { $($(#[$about])* $asked,)* $($(#[$told])* $plain,)* }

        /// Their hashes, in the order of [`Asked`].
        pub const ASKED: &[u32] = &[$(control($name),)* $($hash,)*];
    };
}

asked! {
    /// On while the phone is in the hand.
    PhoneZoom "CELLPHONE_ZOOM";
    SightZoom "SNIPER_ZOOM_IN_SECONDARY";
    ChangeWeapon "NEXT_WEAPON";
    /// Both triggers as the title's scripts read them.
    LeftPull "SCRIPT_LT";
    RightPull "SCRIPT_RT";
    /// Leaves a minigame.
    Quit "MINIGAME_QUIT";
    LeftAction "MINIGAME_LEFT_ACTION";
    MoveAcross "MINIGAME_MOVE_LR";
    MoveUp "MINIGAME_MOVE_UD";
    /// A stick to be turned round and round.
    TurnLeftAcross "MINIGAME_ROTATE_LEFT_STICK_X";
    TurnLeftUp "MINIGAME_ROTATE_LEFT_STICK_Y";
    TurnRightAcross "MINIGAME_ROTATE_RIGHT_STICK_X";
    TurnRightUp "MINIGAME_ROTATE_RIGHT_STICK_Y";
    /// A thing held up and looked at from all sides.
    InspectAcross "INSPECT_LR";
    /// The camera, and the rows of a menu.
    LookAcross "LOOK_LR";
    MenuLeft "GAME_MENU_LEFT_ALT";
    /// The sticks of a car theft: the left hand's, the right hand's, and those
    /// of the form with one stick.
    LockLeftAcross "LOCKPICK_LEFT_LR";
    LockLeftUp "LOCKPICK_LEFT_UD";
    LockRightAcross "LOCKPICK_RIGHT_LR";
    LockRightUp "LOCKPICK_RIGHT_UD";
    LockOneAcross "LOCKPICK_SINGLE_STICK_LR";
    LockOneUp "LOCKPICK_SINGLE_STICK_UD";
    /// The stick of a reel, on only with a fishing rod in the hands.
    ReelAcross "MINIGAME_FISHING_RIGHT_AXIS_X";
    ReelDown "MINIGAME_FISHING_RIGHT_AXIS_Y";
    /// On in the menu of a shop and nowhere else.
    ShopLeft "SHOP_MENU_LEFT";
    /// With the sticks of a menu it tells the other two places where goods are
    /// chosen ([`AskedNow::goods`]).
    ShopCurrency "SHOP_CHANGE_CURRENCY";
    MenuLeftStick "GAME_MENU_LEFT_AXIS_X";
    MenuRightStick "GAME_MENU_RIGHT_AXIS_X";

    @hash:
    /// The title's own prompt for a stick that follows a spot round. Their
    /// names are not known.
    FollowAcross 0x91B5_2A34;
    FollowUp 0x2732_ADE4;
}

/// The reel's stick, across and down.
pub const REEL_CONTROLS: [u32; 2] = [ASKED[Asked::ReelAcross as usize], ASKED[Asked::ReelDown as usize]];

/// How the title has each of [`ASKED`] now: 0 off, else on, with the code of
/// its stick's axis if a stick moves it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AskedNow {
    pub(super) controls: [u32; 32],
    /// As [`TitleControls::reel_asks`].
    pub(super) reel: u32,
}

impl AskedNow {
    pub(super) fn on(&self, asked: Asked) -> bool {
        self.controls[asked as usize] != 0
    }
}

/// What the player looks through or at, as far as the mouse wheel goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sight {
    /// Nothing of its own: the wheel is that of the place.
    #[default]
    None,
    /// The phone. Up and down zoom its camera and go through its lists.
    Phone,
    /// A sight that zooms where no weapon can be changed: a telescope, for
    /// which no aim is held.
    Glass,
}

impl Sight {
    /// From whether the zoom of the phone, that of a sight and the change of
    /// the weapon are on.
    pub(super) fn of([phone, zoom, weapon]: [bool; 3]) -> Sight {
        match (phone, zoom, weapon) {
            (true, ..) => Sight::Phone,
            (_, true, false) => Sight::Glass,
            _ => Sight::None,
        }
    }

    /// What `action` does instead of what it does at the place.
    pub(super) fn press(self, action: Action) -> Option<Press> {
        Some(match (self, action) {
            (Sight::Phone, Action::WeaponPrev) => button(UP),
            (Sight::Phone, Action::WeaponNext) => button(DOWN),
            (Sight::Glass, Action::WeaponPrev) => only(&[ZOOM_IN]),
            (Sight::Glass, Action::WeaponNext) => only(&[ZOOM_OUT]),
            _ => return None,
        })
    }
}

/// Where the pad layout chosen in the title has the buttons that move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub(super) reload: u32,
    pub(super) jump: u32,
    pub(super) sprint: u32,
    pub(super) crouch: u32,
    /// Sticks, triggers and shoulder buttons have changed sides.
    pub(super) southpaw: bool,
}

impl Layout {
    /// The title's newer layout, and what is meant until one was read.
    pub(super) const STANDARD: Layout =
        Layout { reload: X, jump: A, sprint: LEFT_STICK, crouch: B, southpaw: false };

    /// From the title's codes of the buttons of [`LAYOUT_CONTROLS`].
    pub(super) fn of(codes: [u32; 5]) -> Layout {
        const LEFT_TRIGGER: u32 = 0x3009;
        let southpaw = codes[4] == LEFT_TRIGGER;
        let button = |code: u32, standard: u32| {
            match (pad_button(code), southpaw) {
                (0, _) => standard,
                (bit, true) => swapped_buttons(bit),
                (bit, false) => bit,
            }
        };
        let s = Layout::STANDARD;
        Layout {
            reload: button(codes[0], s.reload),
            jump: button(codes[1], s.jump),
            sprint: button(codes[2], s.sprint),
            crouch: button(codes[3], s.crouch),
            southpaw,
        }
    }
}

/// The button of one of the title's codes; 0: none, or a trigger.
pub(super) fn pad_button(code: u32) -> u32 {
    const BUTTONS: [u32; 16] = [
        UP, RIGHT, DOWN, LEFT, Y, B, A, X, LEFT_SHOULDER, 0, LEFT_STICK, RIGHT_SHOULDER, 0, RIGHT_STICK, MENU, VIEW,
    ];
    code.checked_sub(0x3000).and_then(|i| BUTTONS.get(i as usize)).copied().unwrap_or(0)
}

impl Default for Layout {
    fn default() -> Self {
        Layout::STANDARD
    }
}

fn swapped_buttons(buttons: u32) -> u32 {
    [(LEFT_SHOULDER, RIGHT_SHOULDER), (LEFT_STICK, RIGHT_STICK)].into_iter().fold(buttons, |all, (left, right)| {
        let (l, r) = (all & left != 0, all & right != 0);
        all & !(left | right) | if l { right } else { 0 } | if r { left } else { 0 }
    })
}

/// The pad with its two sides exchanged, for the southpaw layout.
pub(super) fn swapped(pad: PadState) -> PadState {
    PadState {
        buttons: swapped_buttons(pad.buttons),
        left_trigger: pad.right_trigger,
        right_trigger: pad.left_trigger,
        left_x: pad.right_x,
        left_y: pad.right_y,
        right_x: pad.left_x,
        right_y: pad.left_y,
    }
}

/// What a held action does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Press {
    pub(super) buttons: u32,
    pub(super) controls: &'static [u32],
    /// What the buttons mean besides, and this key must not do.
    pub(super) not: &'static [u32],
}

const fn button(buttons: u32) -> Press {
    Press { buttons, controls: &[], not: &[] }
}

const fn only(controls: &'static [u32]) -> Press {
    Press { buttons: 0, controls, not: &[] }
}

/// A mouse button at the wheel or the stick of a vehicle: the triggers are
/// its pedals there.
pub(super) const VEHICLE_FIRE: Press =
    Press { buttons: RIGHT_SHOULDER, controls: &[], not: &[VEH_HANDBRAKE_ALT] };
/// The aim of a car or a boat, by its own controls alone: their button is the
/// weapon wheel's too, which opened under a held aim.
pub(super) const DRIVER_AIM: Press = only(VEHICLE_AIMS);
pub(super) const PILOT_AIM: Press =
    Press { buttons: LEFT_SHOULDER, controls: &[], not: &[TOGGLE_HOLSTER, VEH_TOGGLE_HOLSTER, OPEN_WHEEL] };

/// What `action` does at `place`. The sticks, the triggers and the lights are
/// not here: they are more than a press.
pub(super) fn press(action: Action, place: Place, aiming: bool, layout: Layout) -> Press {
    let nothing = Press::default();
    // The four that follow the layout. Their button turns an aircraft, and in
    // a menu it must not go back.
    let moved = |bit: u32| match place {
        Place::Pilot => nothing,
        Place::Menu if bit == B => nothing,
        _ => button(bit),
    };
    let zooms = aiming && place == Place::Foot;
    match action {
        Action::Reload => moved(layout.reload),
        // A opens the parachute in every layout, also where A does not jump.
        Action::Jump if place == Place::Foot => Press { controls: &[PARACHUTE], ..moved(layout.jump) },
        Action::Jump => moved(layout.jump),
        Action::Sprint => moved(layout.sprint),
        Action::Crouch if place == Place::Foot => Press { controls: &[DIVE], ..moved(layout.crouch) },
        Action::Crouch => moved(layout.crouch),
        Action::A => button(A),
        Action::B | Action::MenuBack | Action::YawRight => button(B),
        Action::X | Action::YawLeft => button(X),
        Action::Y => Press { not: &[QUICK_SWAP], ..button(Y) },
        Action::Lb if place == Place::Pilot => only(&[FLY_NEXT_WEAPON]),
        Action::Lb if place == Place::Driver => Press { not: VEHICLE_AIMS, ..button(LEFT_SHOULDER) },
        Action::Lb => button(LEFT_SHOULDER),
        Action::Rb if aiming => Press { not: &[QUICK_THROW_AIM], ..button(RIGHT_SHOULDER) },
        Action::Rb => Press { not: &[QUICK_THROW_AIM, WEAPON_SUB_ACTION], ..button(RIGHT_SHOULDER) },
        Action::AirFire => button(RIGHT_SHOULDER),
        Action::Ls | Action::Horn | Action::Gear => button(LEFT_STICK),
        Action::Rs => button(RIGHT_STICK),
        Action::LookBehind if place == Place::Foot => only(&[LOOK_BEHIND]),
        Action::LookBehind => button(RIGHT_STICK),
        Action::Interact if aiming => {
            Press { not: &[SWITCH_CHARACTER, DETONATE, QUICK_SWAP], ..button(RIGHT) }
        }
        Action::Interact => Press {
            not: &[SWITCH_CHARACTER, DETONATE, QUICK_SWAP, WEAPON_SPECIAL_TWO, VEH_NEXT_WEAPON, VEH_LIGHTS_TOO, VEH_ROOF],
            ..button(RIGHT)
        },
        Action::Menu => button(MENU),
        Action::View => Press { controls: &[MAP], not: &[NEXT_CAMERA, SPECIAL_ABILITY], ..button(VIEW) },
        Action::PadUp => button(UP),
        Action::PadDown => button(DOWN),
        Action::PadLeft => button(LEFT),
        Action::PadRight => button(RIGHT),
        Action::Handbrake => Press { controls: &[VEH_JUMP], ..button(A) },
        Action::Radio => Press { not: &[VEH_SHUFFLE, SWITCH_SHOULDER], ..button(LEFT) },
        Action::RadioNext => only(&[NEXT_RADIO]),
        Action::RadioPrev => only(&[PREV_RADIO]),
        Action::Duck => only(&[VEH_DUCK]),
        Action::Shoulder => only(&[SWITCH_SHOULDER]),
        // Through a scope the title has another control for it.
        Action::Throw => only(&[QUICK_THROW_AIM, DETONATE, SCOPED_DETONATE]),
        Action::Focus => only(&[SPECIAL_ABILITY]),
        Action::Camera => only(&[NEXT_CAMERA]),
        Action::Radar => only(&[RADAR]),
        Action::Waink => only(&[PHONE_CAMERA]),
        Action::SwitchCharacter => only(&[SWITCH_CHARACTER]),
        // The one button of the choice, for either character.
        Action::ToJason | Action::ToLucia => Press {
            controls: &[CHOOSE_OTHER],
            not: &[QUICK_THROW_AIM, WEAPON_SUB_ACTION],
            ..button(RIGHT_SHOULDER)
        },
        Action::PartnerInDanger => Press { controls: &[CHOOSE_X], ..button(X) },
        Action::PartnerMeet => Press { controls: &[CHOOSE_Y], not: &[QUICK_SWAP], ..button(Y) },
        Action::PartnerBag => Press { controls: &[CHOOSE_B], ..button(B) },
        Action::PartnerAsk => Press { controls: &[CHOOSE_A], ..button(A) },
        // Without its button, which is the weapon wheel's and the aim's too.
        Action::TakeWeapon => only(&[CHOOSE_LB]),
        Action::WeaponNext | Action::WeaponPrev if place == Place::Pilot => only(&[FLY_NEXT_WEAPON]),
        Action::WeaponNext | Action::WeaponPrev if place != Place::Foot => only(&[VEH_NEXT_WEAPON]),
        Action::WeaponNext if zooms => only(&[ZOOM_OUT]),
        Action::WeaponPrev if zooms => only(&[ZOOM_IN]),
        Action::WeaponNext => only(&[NEXT_WEAPON]),
        Action::WeaponPrev => only(&[PREV_WEAPON]),
        Action::Forward
        | Action::Back
        | Action::Left
        | Action::Right
        | Action::Fire
        | Action::Aim
        | Action::LookUp
        | Action::LookDown
        | Action::LookLeft
        | Action::LookRight
        | Action::MouseStick
        | Action::Reel
        | Action::ReelOut
        | Action::FirstPerson
        | Action::Lights
        | Action::LeanForward
        | Action::LeanBack
        | Action::PitchForward
        | Action::PitchBack
        | Action::RollLeft
        | Action::RollRight => nothing,
    }
}

/// A few of the title's controls, without an allocation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Few {
    all: [u32; Few::MOST],
    count: usize,
}

impl Few {
    /// As many as the title's side takes.
    const MOST: usize = 24;

    pub(super) fn add(&mut self, names: &[u32]) {
        for &name in names {
            if self.count < Few::MOST && !self.has(name) {
                self.all[self.count] = name;
                self.count += 1;
            }
        }
    }

    pub(super) fn has(&self, name: u32) -> bool {
        self.as_slice().contains(&name)
    }

    pub(super) fn as_slice(&self) -> &[u32] {
        &self.all[..self.count]
    }
}

/// The controls held back, for a little longer than their key is down. The
/// title knows a tap only once the button is up: a control let go together with
/// the key would then do what the key must not.
#[derive(Debug, Default)]
pub(super) struct HeldBack {
    /// The control, the buttons down with it, and until when.
    kept: [(u32, u32, u64); Few::MOST],
    buttons: u32,
}

impl HeldBack {
    /// A few frames, also of a slow PC.
    const AFTER_US: u64 = 100_000;

    /// What is held back at `now`, in microseconds. `buttons`: those the keys
    /// press. One of them that goes down again is another key's, with all that
    /// the button means to it.
    pub(super) fn step(&mut self, held_back: &Few, pressed: &Few, buttons: u32, now: u64) -> Few {
        let again = buttons & !self.buttons;
        self.buttons = buttons;
        for kept in &mut self.kept {
            if now >= kept.2 || kept.1 & again != 0 || pressed.has(kept.0) || held_back.has(kept.0) {
                *kept = (0, 0, 0);
            }
        }
        let mut free = self.kept.iter_mut().filter(|kept| kept.0 == 0);
        for (&name, place) in held_back.as_slice().iter().zip(&mut free) {
            *place = (name, buttons, now + Self::AFTER_US);
        }
        let mut all = *held_back;
        self.kept.iter().filter(|kept| kept.0 != 0).for_each(|kept| all.add(&[kept.0]));
        all
    }
}

/// How the program reaches the title's controls.
#[derive(Clone, Copy)]
pub struct TitleControls {
    /// The controls pressed and those held back, from now on.
    pub want: fn(&[u32], &[u32]),
    /// The title's codes of the pad buttons of [`LAYOUT_CONTROLS`]; 0: not
    /// read yet.
    pub buttons: fn() -> [u32; 5],
    /// How the title has each of [`ASKED`]: 0 off, else on, with the code of
    /// its stick's axis if a stick moves it.
    pub asked: fn() -> [u32; 32],
    /// The stick of these two controls, across and down, is there from now on,
    /// turned by so many degrees more each frame of the title; in the middle it
    /// is the pad's.
    pub steer: fn([u32; 2], [f32; 2], f32),
    /// How the title wants the reel moved: 0 no rod is out, 1 the stick turned,
    /// 2 a button held, 3 the stick tilted.
    pub reel_asks: fn() -> u32,
    /// The key of the first person view went down.
    pub first_person: fn(),
    /// The character the title would switch to, by the hash of the name; 0:
    /// nobody, or not read yet.
    pub partner: fn() -> u32,
    /// What the title's prompts offer: the code of the pad button of each of
    /// [`INTERACTIONS`], 0 without a prompt, and the buttons of all prompts, a
    /// bit for each code from `0x3000` on.
    pub offered: fn() -> ([u32; 16], u32),
}

static TITLE: OnceLock<TitleControls> = OnceLock::new();

pub fn use_title_controls(title: TitleControls) {
    if TITLE.set(title).is_err() {
        tracing::warn!("the title's controls were given twice: the first ones stay");
    }
}

pub(super) fn say(pressed: &Few, held_back: &Few) {
    if let Some(title) = TITLE.get() {
        (title.want)(pressed.as_slice(), held_back.as_slice());
    }
}

pub(super) fn first_person_key() {
    if let Some(title) = TITLE.get() {
        (title.first_person)();
    }
}

pub(super) fn pad_layout() -> Layout {
    TITLE.get().map_or(Layout::STANDARD, |title| Layout::of((title.buttons)()))
}

pub(super) fn asked_now() -> AskedNow {
    TITLE.get().map_or(AskedNow::default(), |title| AskedNow { controls: (title.asked)(), reel: (title.reel_asks)() })
}

pub(super) fn partner() -> Partner {
    TITLE.get().map_or(Partner::Unknown, |title| Partner::of((title.partner)()))
}

pub(super) fn offered_now() -> Offered {
    TITLE.get().map_or(Offered::default(), |title| Offered::of((title.offered)(), pad_layout()))
}

pub(super) fn steer(to: Steer) {
    if let Some(title) = TITLE.get() {
        (title.steer)(to.controls, to.from, to.degrees_a_frame);
    }
}

pub(super) fn sight() -> Sight {
    let asked = asked_now();
    Sight::of([Asked::PhoneZoom, Asked::SightZoom, Asked::ChangeWeapon].map(|a| asked.on(a)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_hash_as_the_title_has_them() {
        assert_eq!((NEXT_WEAPON, PREV_WEAPON), (0xFD0F_0C2C, 0xCC10_75A7));
        assert_eq!((LAYOUT_CONTROLS[0], LAYOUT_CONTROLS[1]), (0xE30C_D707, 0xD9D0_E1C0));
        let asked = |asked: Asked| ASKED[asked as usize];
        use Asked as Q;
        assert_eq!((asked(Q::LockLeftAcross), asked(Q::LockRightUp), asked(Q::LockOneAcross)), (0xF742_C141, 0x1AAA_E62A, 0x8CA2_E22A));
        assert_eq!((PHONE_CAMERA, SWITCH_CHARACTER), (0xBD38_566B, 0xF72F_6DE8));
        assert_eq!((SPECIAL_ABILITY, VEH_LIGHTS), (0xCEE1_2B50, 0xDE54_E22B));
        assert_eq!((asked(Q::LeftPull), asked(Q::RightPull)), (0x2B31_4A1E, 0x26E9_CD17));
        assert_eq!(REEL_CONTROLS, [0x4FD4_E558, 0x95F2_F193]);
        assert_eq!((REEL_IN, REEL_OUT_TOO, KEEP_FISH), (0xA303_F462, 0x33B2_A8CC, 0x52C5_C34A));
        assert_eq!([Q::LeftAction, Q::MoveAcross, Q::MoveUp].map(asked), [0x296A_FCEA, 0xB291_5FE0, 0x597C_337F]);
        assert_eq!([Q::ShopLeft, Q::ShopCurrency, Q::MenuRightStick].map(asked), [0xCBBC_B0CB, 0x90FA_19AB, 0x4685_AA33]);
    }
}
