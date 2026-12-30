//! Plays the rows of `scenes.rs`: finds the scene that is on, and puts what the
//! keys and the mouse do in it on the pad.

use enginehook_keys::bindings::{Action, Bindings, MOUSE_MOVES};

use super::*;

/// Of the way, a notch of the wheel.
const NOTCH: f32 = 0.05;
/// The most one poll moves, should the polls have stopped for a while.
const LONGEST_STEP_US: u64 = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stick {
    Left,
    Right,
}

impl Stick {
    /// Of the title's code of one of its axes.
    pub(super) fn of(code: u32) -> Option<Stick> {
        match code {
            0x3010 | 0x3011 => Some(Stick::Left),
            0x3012 | 0x3013 => Some(Stick::Right),
            _ => None,
        }
    }

    fn on(self, pad: &mut PadState) -> (&mut f32, &mut f32) {
        match self {
            Stick::Left => (&mut pad.left_x, &mut pad.left_y),
            Stick::Right => (&mut pad.right_x, &mut pad.right_y),
        }
    }

    /// Up, down, left, right.
    fn directions(self) -> [PadControl; 4] {
        use PadControl as C;
        match self {
            Stick::Left => [C::LeftStickUp, C::LeftStickDown, C::LeftStickLeft, C::LeftStickRight],
            Stick::Right => [C::RightStickUp, C::RightStickDown, C::RightStickLeft, C::RightStickRight],
        }
    }

    /// The stick that walks in this pad layout.
    fn walking(southpaw: bool) -> Stick {
        if southpaw { Stick::Right } else { Stick::Left }
    }
}

fn set((x, y): (&mut f32, &mut f32), to: (f32, f32)) {
    (*x, *y) = to;
}

/// The stick is where the mouse pushed it, unless keys push it.
pub(super) fn hold(stick: Stick, mouse: (f32, f32), pad: &mut PadState) {
    let (x, y) = stick.on(pad);
    if (*x, *y) == (0.0, 0.0) {
        set((x, y), mouse);
    }
}

/// A scene that is on, and which hand has which stick in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Running {
    pub(super) scene: &'static Scene,
    pub(super) mouse: Option<Stick>,
    pub(super) keys: Option<Stick>,
}

impl PartialEq for Running {
    fn eq(&self, other: &Running) -> bool {
        std::ptr::eq(self.scene, other.scene) && (self.mouse, self.keys) == (other.mouse, other.keys)
    }
}

impl Scene {
    /// The keys that pull a trigger in it.
    pub(super) fn pulls(&self) -> impl Iterator<Item = Action> {
        self.gives.iter().filter_map(|give| match *give {
            Gives::Trigger { key, .. } => Some(key),
            _ => None,
        })
    }

    /// `lasts`: it was on before.
    fn running(&'static self, asked: &AskedNow, lasts: bool) -> Option<Running> {
        let all = |controls: &[Asked]| controls.iter().all(|&control| asked.on(control));
        let told = all(self.all)
            && (self.reel == 0 || self.reel == asked.reel)
            && (self.any.is_empty() || self.any.iter().any(|&control| asked.on(control)));
        if self.without.iter().any(|&control| asked.on(control)) {
            return None;
        }
        if !(told || lasts && !self.lasts.is_empty() && all(self.lasts)) {
            return None;
        }
        let stick = |of: &[Asked]| of.iter().find_map(|&control| Stick::of(asked.controls[control as usize]));
        let (mut mouse, mut keys, mut sticks) = (None, None, false);
        for give in self.gives {
            match *give {
                Gives::Mouse { of } => (mouse, sticks) = (stick(of), true),
                Gives::Edge { of, .. } => (keys, sticks) = (stick(of), true),
                Gives::Trigger { .. } | Gives::Either { .. } => {}
            }
        }
        keys = keys.filter(|_| keys != mouse);
        (!sticks || mouse.is_some() || keys.is_some()).then_some(Running { scene: self, mouse, keys })
    }
}

impl Family {
    pub(super) fn find(&self, asked: &AskedNow, before: Option<Running>) -> Option<Running> {
        let was = |scene: &Scene| before.is_some_and(|before| std::ptr::eq(before.scene, scene));
        self.scenes.iter().find_map(|scene| scene.running(asked, was(scene)))
    }
}

impl Running {
    /// One in which no hand has a stick for good.
    pub(super) fn plain(scene: &'static Scene) -> Running {
        Running { scene, mouse: None, keys: None }
    }

    /// The pictures of what the hands move.
    pub(super) fn picture(self, b: &Bindings, southpaw: bool, found: &mut Vec<(PadControl, Vec<u8>)>) {
        let mut draw = |control: PadControl, keys: Vec<u8>| {
            found.retain(|(before, _)| *before != control);
            if !keys.is_empty() {
                found.push((control, keys));
            }
        };
        let of = |action| b.keys(action).iter().collect::<Vec<u8>>();
        let walking = self.keys.map(|_| Stick::walking(southpaw));
        for direction in [self.mouse, self.keys, walking].into_iter().flatten().flat_map(Stick::directions) {
            draw(direction, Vec::new());
        }
        for direction in self.mouse.into_iter().flat_map(Stick::directions) {
            draw(direction, vec![MOUSE_MOVES]);
        }
        if let Some([_, _, left, right]) = self.keys.map(Stick::directions) {
            draw(left, of(Action::Left));
            draw(right, of(Action::Right));
        }
        for give in self.scene.gives {
            match *give {
                Gives::Trigger { trigger, key, .. } => {
                    draw([PadControl::LeftTrigger, PadControl::RightTrigger][trigger], of(key));
                }
                Gives::Either { keys: [first, _], moves: Moves::Press { on, .. } } => {
                    if !b.keys(first).is_empty() {
                        draw(on, of(first));
                    }
                }
                Gives::Either { keys: [first, second], moves } => {
                    let stick = Stick::walking(!southpaw).directions();
                    stick.into_iter().for_each(|direction| draw(direction, Vec::new()));
                    let [up, down, left, right] = stick;
                    let tilts = matches!(moves, Moves::Tilt { .. });
                    draw(if tilts { down } else { left }, of(first));
                    draw(if tilts { up } else { right }, of(second));
                }
                Gives::Mouse { .. } | Gives::Edge { .. } => {}
            }
        }
    }
}

impl Moves {
    /// One of the two keys is down: `back`, the second.
    fn put(self, back: bool, does: &mut Typed) {
        let way = if back { -1.0 } else { 1.0 };
        let (of, from, degrees_a_frame) = match self {
            Moves::Circle { of, degrees_a_frame } => (of, [0.0, 1.0], degrees_a_frame * way),
            Moves::Tilt { of, level } => (of, [0.0, level * way], 0.0),
            Moves::Press { controls, .. } => return does.pressed.add(controls[usize::from(back)]),
        };
        does.steer = Steer { controls: of.map(|control| ASKED[control as usize]), from, degrees_a_frame };
    }
}

/// What the player's hands do in a poll.
pub(super) struct HandsNow<'a> {
    pub(super) held: &'a dyn Fn(Action) -> bool,
    /// Where the mouse pushed its stick.
    pub(super) mouse: (f32, f32),
    /// Of the wheel, up counted positive.
    pub(super) notches: i32,
    pub(super) southpaw: bool,
    pub(super) now: u64,
}

/// The hands in the scenes of a family, from one poll to the next.
#[derive(Debug, Default)]
pub(super) struct SceneHands {
    /// The scene and when it was last seen, in microseconds.
    seen: Option<(Running, u64)>,
    paused: bool,
    stepped: u64,
    /// How far each trigger is.
    level: [f32; 2],
    held: [bool; 2],
    /// The wheel said how far a held trigger is.
    set: [bool; 2],
    last: usize,
    /// How far the keys have turned their stick from straight down, towards
    /// the right; `None` while it rests in the middle.
    turned: Option<f32>,
    /// The scene whose [`Hold`]s count, since when one of their keys is down.
    holding: Option<(&'static Scene, u64)>,
}

impl SceneHands {
    /// Looks at the title's controls. `ours`: the player is where the family
    /// has its scenes, with keyboard and mouse; `paused`: it waits, with
    /// nothing held. Whether a scene has just ended.
    pub(super) fn find(&mut self, family: &Family, ours: bool, paused: bool, asked: &AskedNow, now: u64) -> bool {
        let before = self.seen.map(|(scene, _)| scene);
        if !ours || paused {
            let seen = before.filter(|_| ours).map(|scene| (scene, now));
            *self = SceneHands { seen, paused: ours, holding: self.holding, ..Default::default() };
            return !ours && before.is_some();
        }
        self.paused = false;
        match (family.find(asked, before), self.seen) {
            (Some(scene), _) => {
                if before.is_none_or(|before| !std::ptr::eq(before.scene, scene.scene)) {
                    tracing::info!(scene = scene.scene.name, "a scene with something of its own for keyboard and mouse");
                }
                self.seen = Some((scene, now));
            }
            (None, Some((_, last))) if now.saturating_sub(last) < family.gap_us => {}
            _ => *self = SceneHands { holding: self.holding, ..Default::default() },
        }
        before.is_some() && self.seen.is_none()
    }

    /// The scene that is on, also while it waits.
    pub(super) fn scene(&self) -> Option<Running> {
        self.seen.map(|(scene, _)| scene)
    }

    /// The scene the player is at.
    pub(super) fn runs(&self) -> Option<Running> {
        self.scene().filter(|_| !self.paused)
    }

    /// Adds what the hands do in the scene to what the keys do anyway.
    pub(super) fn put(&mut self, hands: &HandsNow, does: &mut Typed) {
        self.hold_back(hands, &mut does.held_back);
        let Some(running) = self.runs() else { return };
        let step = hands.now.saturating_sub(self.stepped).min(LONGEST_STEP_US) as f32 / 1e6;
        self.stepped = hands.now;
        for give in running.scene.gives {
            match *give {
                Gives::Trigger { trigger, key, down, back } => self.pull(trigger, (hands.held)(key), step, [down, back]),
                Gives::Edge { degrees_a_second, .. } => {
                    let Some(stick) = running.keys else { continue };
                    set(Stick::walking(hands.southpaw).on(&mut does.pad), (0.0, 0.0));
                    self.turn([Action::Left, Action::Right].map(hands.held), step * degrees_a_second.to_radians());
                    set(stick.on(&mut does.pad), self.turned.map_or((0.0, 0.0), |at| (at.sin(), -at.cos())));
                }
                Gives::Either { keys, moves } => {
                    let [first, second] = keys.map(hands.held);
                    if first != second {
                        moves.put(second, does);
                    }
                }
                Gives::Mouse { .. } => {}
            }
        }
        let pad = &mut does.pad;
        // After the keys, which took their hands off the stick that walks.
        if let Some(stick) = running.mouse {
            hold(stick, hands.mouse, pad);
        }
        if let Some(wheel) = running.scene.wheel {
            self.wheel(wheel, hands.notches);
        }
        for give in running.scene.gives {
            if let Gives::Trigger { trigger, .. } = *give {
                *[&mut pad.left_trigger, &mut pad.right_trigger][trigger] = self.level[trigger];
            }
        }
    }

    fn hold_back(&mut self, hands: &HandsNow, held_back: &mut Few) {
        let runs = self.runs();
        let down = |hold: &Hold| hold.keys.iter().any(|&key| (hands.held)(key));
        self.holding = self.holding.or(runs.map(|running| (running.scene, hands.now)));
        self.holding = self.holding.filter(|(scene, _)| scene.holds.iter().any(down));
        let Some((scene, since)) = self.holding else { return };
        for hold in scene.holds {
            if down(hold) && hands.now - since >= hold.after_us && (hold.outlasts || runs.is_some()) {
                held_back.add(hold.controls);
            }
        }
    }

    /// One poll of a key that pulls trigger `i`.
    fn pull(&mut self, i: usize, held: bool, step: f32, [down, back]: [f32; 2]) {
        let moved = |a_second: f32| if a_second == AT_ONCE { 1.0 } else { step * a_second };
        let pressed = held && !self.held[i];
        if pressed {
            self.last = i;
        }
        self.held[i] = held;
        self.set[i] &= held && !pressed;
        let at = self.level[i];
        self.level[i] = match held {
            true if self.set[i] => at,
            true => at + moved(down),
            false => at - moved(back),
        }
        .clamp(0.0, 1.0);
    }

    fn wheel(&mut self, wheel: Wheel, notches: i32) {
        let i = match wheel {
            Wheel::PressedLast => self.last,
            Wheel::Always(trigger) => trigger,
        };
        if notches != 0 && (self.held[i] || self.level[i] > 0.0) {
            self.level[i] = (self.level[i] + notches as f32 * NOTCH).clamp(0.0, 1.0);
            self.set[i] = self.held[i];
        }
    }

    /// One poll of the two keys that turn a stick round its edge.
    fn turn(&mut self, keys: [bool; 2], by: f32) {
        if let [true, false] | [false, true] = keys {
            let way = if keys[1] { by } else { -by };
            // The first press brings it to its edge.
            self.turned = Some(self.turned.map_or(0.0, |at| (at + way).rem_euclid(std::f32::consts::TAU)));
        }
    }
}
