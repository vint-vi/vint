// VINT, 2026-12-30. Load the labels for explicitly pinned keyboard pictures, including with pad-only input.
//! Keyboard and mouse as the title's one pad: which buttons the held keys
//! press, by what the player is doing. The keys are those of GTA V on PC, and
//! of Red Dead Redemption 2 for what GTA V does not have; what each action
//! does in the title is in `presses.rs`.

use enginehook_keys::bindings::{ACTIONS, ALT, Action, Bindings, Place, WHEEL_DOWN, WHEEL_UP, When};
pub(super) use enginehook_keys::bindings::{WHEEL_DOWN as WHEEL_DOWN_KEY, WHEEL_UP as WHEEL_UP_KEY};

use super::*;

const TAB: u8 = 0x09;
const ENTER: u8 = 0x0D;

/// What the player is doing, as far as the keys go.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Doing {
    pub(super) seat: VehicleSeat,
    /// The wheel of the weapons or of the radio is open: its pictures name
    /// plain buttons.
    pub(super) wheel: bool,
    /// A menu of the title or its map: plain buttons too.
    pub(super) menu: bool,
    pub(super) sight: Sight,
    pub(super) choice: Choice,
    pub(super) offered: Offered,
    pub(super) layout: Layout,
    /// The scenes with something of their own that run, a place for each of
    /// [`FAMILIES`].
    pub(super) scenes: [Option<Running>; FAMILIES.len()],
}

impl Doing {
    pub(super) fn place(self) -> Place {
        match self.seat {
            _ if self.menu => Place::Menu,
            VehicleSeat::None => Place::Foot,
            VehicleSeat::Driver | VehicleSeat::BoatDriver => Place::Driver,
            VehicleSeat::Passenger => Place::Passenger,
            VehicleSeat::AircraftPilot => Place::Pilot,
        }
    }

    /// The interactions that take a key of their own now, and whose key that is.
    pub(super) fn offers(self, b: &Bindings) -> Option<(Offered, Action)> {
        let plain = self.wheel || self.choice.shown || self.place() != Place::Foot;
        (!plain && self.offered.kept != 0).then(|| self.offered.action(b)).flatten().map(|action| (self.offered, action))
    }
}

/// What the held keys do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Typed {
    pub(super) pad: PadState,
    /// The title's own controls that are pressed, and those kept at rest.
    pub(super) pressed: Few,
    pub(super) held_back: Few,
    /// The key of the lights is down in a vehicle.
    pub(super) lights: bool,
    /// The key of the first person view is down, in no menu and with no wheel open.
    pub(super) first_person: bool,
    /// The open wheel is the radio's, by the key that holds it open.
    pub(super) radio_wheel: bool,
    pub(super) steer: Steer,
}

/// A stick moved in the title's own frames: [`TitleControls::steer`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Steer {
    pub(super) controls: [u32; 2],
    pub(super) from: [f32; 2],
    pub(super) degrees_a_frame: f32,
}

/// Whether the key `bound` is among those held. A letter is its place on the
/// keyboard, a plain Shift, Ctrl or Alt is either of the two.
pub(super) fn key_down(keys: &[KeyState], bound: u8) -> bool {
    // Alt+Tab and Alt+Enter are the window's, not the title's.
    if matches!(bound, TAB | ENTER) && key_down(keys, ALT) {
        return false;
    }
    keys.iter().any(|k| pad_key(k) == bound || k.virtual_key != bound && same_key(bound, k.virtual_key))
}

/// Whether the held key `vk` is Enter with Alt, the window's own.
pub(super) fn is_the_windows(held: &[(u8, u32)], vk: u8) -> bool {
    vk == ENTER && held.iter().any(|&(other, _)| same_key(ALT, other))
}

pub(super) fn is_mouse_button(key: u8) -> bool {
    matches!(key, 1..=6)
}

/// What the held keys do.
pub(super) fn typed(b: &Bindings, held: impl Fn(u8) -> bool, doing: Doing) -> Typed {
    let seat = doing.place();
    let (driving, flying) = (seat == Place::Driver, seat == Place::Pilot);
    // The open wheel names plain buttons, wherever the player is.
    let place = if doing.wheel && seat != Place::Menu { Place::Foot } else { seat };
    let pitching = flying && !b.keys(Action::PitchForward).is_empty() && !b.keys(Action::PitchBack).is_empty();
    // The radio's key must go on pressing its button while its wheel is open:
    // read as on foot it lets go, the wheel closes, the key opens it again.
    let radio_wheel = doing.wheel
        && Action::Radio.about().when.only_in(seat)
        && b.keys(Action::Radio).iter().any(&held)
        && !b.keys(Action::Lb).iter().any(&held);
    // The phone has a back of its own, and the keys of the menus go back in it.
    let phone_back = doing.sight == Sight::Phone && !doing.wheel;
    let own = |action: Action| {
        action == Action::Radio && radio_wheel || action == Action::MenuBack && phone_back || action.about().when.only_in(place) && (pitching || !matches!(action, Action::PitchForward | Action::PitchBack))
    };
    // A key of this place's own actions is only theirs.
    let taken = |key: u8| {
        ACTIONS.iter().any(|a| own(a.action) && b.keys(a.action).iter().any(|k| same_key(k, key) || same_key(key, k)))
    };
    let by = |action: Action, wanted: &dyn Fn(u8) -> bool| {
        if action.about().when == When::Choosing {
            return doing.choice.takes(action) && choice_keys(b, action).any(|key| held(key) && wanted(key));
        }
        // Asking the partner has a key of its own then: that of A is Enter,
        // which with Alt is the window's.
        if action == Action::A && doing.choice.shown {
            return false;
        }
        let own = own(action);
        (own || action.about().when.reads(place))
            && b.keys(action).iter().any(|key| held(key) && wanted(key) && !doing.choice.has(b, key) && (own || !taken(key)))
    };
    let on = |action: Action| by(action, &|_| true);
    let clicked = |action: Action| by(action, &is_mouse_button);
    let typed = |action: Action| by(action, &|key| !is_mouse_button(key));
    let one = |held: bool| f32::from(u8::from(held));

    let aiming = on(Action::Aim);
    let in_vehicle = driving || flying;
    // An aim does not end because a wheel is on the screen, only by the key
    // that holds one open: let go and pressed again it would flicker.
    let driver_aims = driving && clicked(Action::Aim) && !(doing.wheel && (radio_wheel || on(Action::Lb)));
    let vehicle_mouse = [
        (in_vehicle && !doing.wheel && clicked(Action::Fire), VEHICLE_FIRE),
        (driver_aims, DRIVER_AIM),
        (flying && !doing.wheel && clicked(Action::Aim), PILOT_AIM),
    ]
    .into_iter()
    .filter_map(|(on, press)| on.then_some(press));
    let offers = doing.offers(b);
    let interacts = offers.filter(|(offered, _)| offered.named != 0);
    let presses = || {
        ACTIONS
            .iter()
            .filter(|a| on(a.action) && interacts.is_none_or(|(_, action)| action != a.action))
            .map(|a| doing.sight.press(a.action).unwrap_or_else(|| press(a.action, place, aiming, doing.layout)))
            .chain(vehicle_mouse.clone())
    };
    let mut out = Typed { lights: seat != Place::Menu && seat != Place::Foot && on(Action::Lights), radio_wheel, ..Typed::default() };
    out.first_person = seat != Place::Menu && !doing.wheel && on(Action::FirstPerson);
    let buttons = presses().fold(0, |all, press| all | press.buttons);
    if seat != Place::Menu && !doing.wheel {
        for press in presses() {
            out.pressed.add(press.controls);
        }
        for press in presses() {
            for &name in press.not {
                // Another key on the same button may mean it.
                let meant = presses().any(|other| other.buttons & press.buttons != 0 && !other.not.contains(&name));
                if !meant && !out.pressed.has(name) {
                    out.held_back.add(&[name]);
                }
            }
        }
        if doing.choice.shown {
            CHOICES.into_iter().filter(|&name| !out.pressed.has(name)).for_each(|name| out.held_back.add(&[name]));
        }
        if let Some((offered, _)) = interacts.filter(|&(_, action)| on(action)) {
            Offered::names(offered.named).for_each(|name| out.pressed.add(&[name]));
        }
        // The key of the button itself does whatever the button does.
        let by_button = [Action::X, Action::B].into_iter().any(|a| on(a) && press(a, place, aiming, doing.layout).buttons == doing.layout.reload);
        if let Some((offered, _)) = offers.filter(|_| on(Action::Reload) && !by_button) {
            Offered::names(offered.kept).filter(|&name| !out.pressed.has(name)).for_each(|name| out.held_back.add(&[name]));
        }
    } else if doing.wheel {
        // What the key that holds the wheel open must not do, it must not do
        // now either: in a car its button would begin to aim.
        for action in [Action::Lb, Action::Radio].into_iter().filter(|&action| on(action)) {
            out.held_back.add(press(action, seat, aiming, doing.layout).not);
        }
        if driver_aims {
            out.pressed.add(DRIVER_AIM.controls);
        }
    }

    let (forward, back) = (one(on(Action::Forward)), one(on(Action::Back)));
    let (left_trigger, right_trigger, left_y) = if driving {
        // The mouse buttons fire and aim: the triggers are the pedals.
        (
            back.max(one(typed(Action::Aim))),
            forward.max(one(typed(Action::Fire))),
            one(on(Action::LeanForward)) - one(on(Action::LeanBack)),
        )
    } else if pitching {
        (
            back.max(one(typed(Action::Aim))),
            forward.max(one(typed(Action::Fire))),
            one(on(Action::PitchForward)) - one(on(Action::PitchBack)),
        )
    } else {
        (one(on(Action::Aim) && !flying), one(on(Action::Fire) && !flying), forward - back)
    };
    let (left_x, left_y) = in_circle(
        one(on(Action::Right) || on(Action::RollRight)) - one(on(Action::Left) || on(Action::RollLeft)),
        left_y,
    );
    let (right_x, right_y) = in_circle(
        one(on(Action::LookRight)) - one(on(Action::LookLeft)),
        one(on(Action::LookUp)) - one(on(Action::LookDown)),
    );
    out.pad = PadState { buttons, left_trigger, right_trigger, left_x, left_y, right_x, right_y };
    if doing.layout.southpaw {
        out.pad = swapped(out.pad);
    }
    out
}

/// One key of two meanings: let go soon it is a tap, else it is held.
#[derive(Debug, Default)]
pub(super) struct TapOrHold {
    since: Option<u64>,
    tapped_until: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tapped {
    Tap,
    Hold,
}

impl TapOrHold {
    const HOLD_US: u64 = 300_000;
    const TAP_US: u64 = 70_000;

    /// What the key means at `now`, in microseconds.
    pub(super) fn step(&mut self, down: bool, now: u64) -> Option<Tapped> {
        match (down, self.since) {
            (true, None) => self.since = Some(now),
            (true, Some(since)) if now - since >= Self::HOLD_US => return Some(Tapped::Hold),
            (true, Some(_)) => {}
            (false, since) => {
                if since.is_some_and(|since| now - since < Self::HOLD_US) {
                    self.tapped_until = now + Self::TAP_US;
                }
                self.since = None;
            }
        }
        (now < self.tapped_until).then_some(Tapped::Tap)
    }
}

/// A stick cannot go further than its edge: two keys at once do not either.
fn in_circle(x: f32, y: f32) -> (f32, f32) {
    let far = x.hypot(y);
    if far > 1.0 { (x / far, y / far) } else { (x, y) }
}

/// The right stick while [`Action::MouseStick`] is held: it goes where the
/// mouse pushes it and stays there.
pub(super) fn push_stick(at: (f32, f32), (dx, dy): (i32, i32), speed: f32) -> (f32, f32) {
    in_circle(at.0 + dx as f32 * speed, at.1 - dy as f32 * speed)
}

const WHEEL_NOTCH: i32 = 120;
const WHEEL_HELD_US: u64 = 70_000;
const WHEEL_BETWEEN_US: u64 = 40_000;
const WHEEL_MOST: i32 = 16;
/// The title zooms for as long as its control is held. Notches one after the
/// other keep it held; it ends this long after the last one.
const WHEEL_ZOOM_US: u64 = 150_000;

/// The mouse wheel as a key: every notch is one short press, and while the
/// wheel zooms its key stays down as long as the wheel turns.
#[derive(Debug, Default)]
pub(super) struct WheelKeys {
    rest: i32,
    /// Notches still to press, up counted positive.
    waiting: i32,
    pressed: Option<(u8, u64)>,
    free_at: u64,
    zooms: bool,
}

impl WheelKeys {
    pub(super) fn turn(&mut self, delta: i32) {
        if self.rest.signum() * delta.signum() < 0 {
            self.rest = 0;
        }
        // Who turns back has seen enough of the other way.
        if self.waiting.signum() * delta.signum() < 0 {
            self.waiting = 0;
        }
        self.rest += delta;
        self.waiting = (self.waiting + self.rest / WHEEL_NOTCH).clamp(-WHEEL_MOST, WHEEL_MOST);
        self.rest %= WHEEL_NOTCH;
    }

    /// The wheel key held at `now`, in microseconds. `zooms`: the wheel is
    /// the zoom now. Notches meant for one of the two are none of the other.
    pub(super) fn held(&mut self, zooms: bool, now: u64) -> Option<u8> {
        if zooms != self.zooms {
            *self = WheelKeys { zooms, ..WheelKeys::default() };
        }
        if zooms {
            if let Some(key) = self.next() {
                self.pressed = Some((key, now + WHEEL_ZOOM_US));
            }
            self.waiting = 0;
            return self.pressed.filter(|&(_, until)| now < until).map(|(key, _)| key);
        }
        if let Some((key, until)) = self.pressed {
            if now < until {
                return Some(key);
            }
            (self.pressed, self.free_at) = (None, until + WHEEL_BETWEEN_US);
        }
        if now < self.free_at {
            return None;
        }
        let key = self.next()?;
        self.waiting -= self.waiting.signum();
        self.pressed = Some((key, now + WHEEL_HELD_US));
        Some(key)
    }

    /// Takes the whole notches turned since, up counted positive: no key
    /// presses them any more.
    pub(super) fn notches(&mut self) -> i32 {
        let turned = self.waiting;
        *self = WheelKeys { rest: self.rest, ..WheelKeys::default() };
        turned
    }

    fn next(&self) -> Option<u8> {
        match self.waiting.signum() {
            1 => Some(WHEEL_UP),
            -1 => Some(WHEEL_DOWN),
            _ => None,
        }
    }
}

pub(super) static WHEEL_KEYS: Mutex<WheelKeys> =
    Mutex::new(WheelKeys { rest: 0, waiting: 0, pressed: None, free_at: 0, zooms: false });

/// Set while the mouse moves the right stick: the camera must not have it.
pub(super) static STICK_HAS_MOUSE: AtomicBool = AtomicBool::new(false);

static BINDINGS: RwLock<Option<Bindings>> = RwLock::new(None);

pub(super) fn bindings() -> Bindings {
    BINDINGS.read().unwrap_or_else(kept).unwrap_or_default()
}

/// Reads the player's bindings from `path`, written with the defaults when
/// it is not there, and reads them again whenever the file changes.
pub fn follow_bindings(path: std::path::PathBuf) {
    use enginehook_keys::bindings::{bring_up_to_date, file_text, save};
    if !key_prompts() {
        return;
    }
    match bring_up_to_date(&path) {
        Ok(true) => tracing::info!("the key bindings file had the first defaults: it has today's now, the old one is beside it"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "the key bindings file could not be brought up to date"),
    }
    if matches!(path.try_exists(), Ok(false))
        && let Err(error) = save(&path, &file_text(&Bindings::default()))
    {
        tracing::warn!(%error, "the key bindings file could not be written: the defaults are used");
    }
    let stamp = |path: &std::path::Path| std::fs::metadata(path).and_then(|m| Ok((m.modified()?, m.len()))).ok();
    let mut read = stamp(&path);
    take_bindings(&path);
    let started = std::thread::Builder::new().name("eh-keys".into()).spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            // A file that is gone or cannot be read leaves the last one.
            let now = stamp(&path);
            if now.is_some() && now != read && take_bindings(&path) {
                read = now;
            }
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, "the key bindings are read once only");
    }
}

fn take_bindings(path: &std::path::Path) -> bool {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            tracing::warn!(%error, "the key bindings could not be read");
            return false;
        }
    };
    let (read, wrong) = Bindings::parse(&text);
    *BINDINGS.write().unwrap_or_else(kept) = Some(read);
    tracing::info!(wrong_lines = wrong.len(), "key bindings read");
    for line in wrong.iter().take(8) {
        tracing::warn!("{}: {line}; its default is used", enginehook_host::layout::KEYS);
    }
    true
}
