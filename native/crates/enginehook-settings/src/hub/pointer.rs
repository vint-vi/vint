//! The mouse and the gamepad in the F10 menu, and the menu's picture: which
//! opening it is, whether it changed, and the shapes for the worker that draws
//! it. Places come from the picture last built, so a click means what the
//! user saw.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::{Hub, MENU_OPEN, follow, press_key, with};
use crate::input::{Pad, PadKeys};
use crate::menu_view::{self, Area, Hit, MenuView, Placed, Scene};
use crate::model::Settings;

/// The openings so far; the number of this one while the menu is open.
static OPENINGS: AtomicU32 = AtomicU32::new(0);
/// Counts what may have changed the picture.
static REVISION: AtomicU64 = AtomicU64::new(0);

/// The menu was open at the pads' last poll.
static PADS_SAW_OPEN: AtomicBool = AtomicBool::new(false);

/// The hub's part for the mouse and the pad.
#[derive(Default)]
pub(super) struct Hands {
    placed: Placed,
    places: Vec<(Area, Hit)>,
    /// The mouse holds the scroll bar.
    drags: bool,
    pad: PadKeys,
}

/// The menu opened, closed or changed.
pub(super) fn publish(open: bool) {
    if open && !MENU_OPEN.load(Ordering::Relaxed) {
        OPENINGS.fetch_add(1, Ordering::Release);
    }
    MENU_OPEN.store(open, Ordering::Release);
    touch();
}

/// The picture may no longer be right.
pub(super) fn touch() {
    REVISION.fetch_add(1, Ordering::Release);
}

/// Which opening of the menu shows; 0 while it is closed.
#[inline]
pub fn opening() -> u32 {
    if MENU_OPEN.load(Ordering::Acquire) { OPENINGS.load(Ordering::Acquire) } else { 0 }
}

/// A number that changes with the menu's picture.
#[inline]
pub fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

/// Whether the title's picture is not what the screen takes since HDR went on
/// or off in Windows: the title asks once, as it starts.
fn hdr_waits(settings: &Settings) -> bool {
    use enginehook_contract::{hdr, monitor};
    settings.hdr && monitor::now().is_some_and(|screen| screen.hdr.is_some() != hdr::output().is_some())
}

/// Builds the open menu into `scene` for an output of this size on a monitor
/// at `windows` scaling, and keeps where everything is for the mouse. `None`
/// while the menu is closed.
pub fn scene(output: (u32, u32), windows: f32, scene: &mut Scene) -> Option<Placed> {
    with(|hub| {
        if !hub.menu.open {
            return None;
        }
        let view = MenuView {
            menu: &hub.menu,
            settings: &hub.settings,
            live: hub.live.as_ref().map(|levels| &levels[..]),
            // Before this run asked for anything, what is live is the title's.
            own: hub.own.as_ref().or(hub.live.as_ref()).map(|levels| &levels[..]),
            unavailable: &hub.unavailable,
            status: (hub.status.as_deref())
                .or(hub.upscaler.as_ref().and_then(|live| live.note.as_deref()))
                .or(hub.held)
                .or(hub.note.map(enginehook_text::Text::get))
                .or(hdr_waits(&hub.settings).then(|| enginehook_text::t::F10_STATUS_HDR_CHANGED.get())),
        };
        menu_view::build(&view, scene);
        hub.hands.places.clone_from(&scene.places);
        hub.hands.placed = Placed::new(output, windows, hub.settings.text_size());
        Some(hub.hands.placed)
    })
    .flatten()
}

/// What the mouse is over at a share of the output's width and height.
fn hit(hub: &Hub, share: (f32, f32)) -> Option<Hit> {
    let place = hub.hands.placed.from_share(share);
    hub.hands.places.iter().rev().find(|(area, _)| area.holds(place)).map(|(_, hit)| *hit)
}

/// Runs `f` on the open menu.
fn in_menu(f: impl FnOnce(&mut Hub)) {
    with(|hub| {
        if hub.menu.open {
            f(hub);
        }
    });
}

/// The mouse moved to a share of the output's width and height: the row under
/// it takes the focus, a control under it lights up, a held scroll bar
/// follows.
pub fn pointer(share: (f32, f32)) {
    in_menu(|hub| {
        if hub.hands.drags {
            let (_, y) = hub.hands.placed.from_share(share);
            let to = menu_view::scroll_at(&hub.menu, y);
            hub.menu.scroll_to(to);
            touch();
            return;
        }
        let now = hit(hub, share);
        let row = match now {
            Some(Hit::Row(row) | Hit::Less(row) | Hit::More(row) | Hit::Reset(row) | Hit::Choice(row, _)) => row,
            _ => hub.menu.row,
        };
        // A row says it is under the mouse by its focus alone.
        let hover = now.filter(|hit| !matches!(hit, Hit::Row(_) | Hit::Ground));
        if (row, hover) != (hub.menu.row, hub.menu.hover) {
            hub.menu.sure &= row == hub.menu.row;
            (hub.menu.row, hub.menu.hover, hub.menu.by_pad) = (row, hover, false);
            touch();
        }
    });
}

/// The left button went down there.
pub fn press(share: (f32, f32)) {
    in_menu(|hub| {
        let Some(hit) = hit(hub, share) else { return };
        hub.menu.by_pad = false;
        if hit == Hit::ScrollBar {
            hub.hands.drags = true;
            let (_, y) = hub.hands.placed.from_share(share);
            let to = menu_view::scroll_at(&hub.menu, y);
            hub.menu.scroll_to(to);
        }
        let effect = hub.menu.press(hit, &mut hub.settings);
        follow(hub, effect);
    });
}

/// The left button went up, or the window lost the mouse.
pub fn release() {
    with(|hub| hub.hands.drags = false);
}

/// The wheel turned by `notches`, away from the user positive.
pub fn wheel(notches: f32) {
    in_menu(|hub| {
        let to = hub.menu.scroll - (notches * 108.0).round() as i32;
        hub.menu.scroll_to(to);
        touch();
    });
}

/// What the gamepads hold now, at `now` milliseconds: they steer the menu while
/// it is open. Answers whether it is, and the title then sees no pad input.
/// Closed: one atomic load.
pub fn pad(held: impl FnOnce() -> Pad, now: u64) -> bool {
    if !MENU_OPEN.load(Ordering::Acquire) {
        PADS_SAW_OPEN.store(false, Ordering::Relaxed);
        return false;
    }
    let opened = !PADS_SAW_OPEN.swap(true, Ordering::Relaxed);
    in_menu(|hub| {
        let held = held();
        if opened {
            hub.hands.pad.mute(held);
        }
        if let Some(key) = hub.hands.pad.step(held, now) {
            hub.menu.by_pad = true;
            press_key(hub, key);
        }
    });
    true
}
