//! What the player has in front of him: the map, a menu, the weapon wheel, a
//! seat. The title updates these objects on several threads at once and frees
//! them, so no moment of its frame is safe for a stranger to follow their
//! pointers. The input thread takes one look per poll through guarded copies
//! ([`peek`]) and publishes it ([`look`]); everybody else, the hooks in the
//! title's frame too, reads that ([`now`]).

use std::sync::atomic::AtomicU32;

use super::*;

/// The last look, as [`Now::bits`].
static NOW: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Now {
    pub(super) map: bool,
    /// A menu, a pause, or no player yet; the wheel is none.
    pub(super) menu: bool,
    /// The pause menu or a pause.
    pub(super) paused: bool,
    /// The weapon wheel.
    pub(super) wheel: bool,
    /// The screen of the pause menu itself.
    pub(super) pause_screen: bool,
    /// No player yet: the title's start screen, from which it loads the last
    /// save. VINT, 2027-01-01: seen in the game, where the front end's flag
    /// stays off on that screen.
    pub(super) main_menu: bool,
    /// None in a menu.
    pub(super) seat: VehicleSeat,
}

impl Now {
    pub(super) fn bits(self) -> u32 {
        u32::from(self.map)
            | u32::from(self.menu) << 1
            | u32::from(self.paused) << 2
            | u32::from(self.wheel) << 3
            | u32::from(self.pause_screen) << 4
            | u32::from(self.main_menu) << 5
            | (self.seat as u32) << 6
    }

    pub(super) fn of_bits(bits: u32) -> Now {
        let bit = |n: u32| bits >> n & 1 != 0;
        let seat = VehicleSeat::ALL.get((bits >> 6) as usize).copied().unwrap_or_default();
        Now { map: bit(0), menu: bit(1), paused: bit(2), wheel: bit(3), pause_screen: bit(4), main_menu: bit(5), seat }
    }
}

fn now() -> Now {
    Now::of_bits(NOW.load(Ordering::Acquire))
}

/// Until the first look a title that just started counts as in a menu.
pub(super) fn before_the_first_look() {
    NOW.store(Now { menu: true, ..Now::default() }.bits(), Ordering::Release);
}

/// Looks at the title's objects and publishes what is there: once per poll, on
/// the input thread.
pub fn look() {
    let base = READ_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let hooked = BASE.load(Ordering::Acquire) != 0;
    let map = hooked && {
        let handler = LIVE_MAP_HANDLER.load(Ordering::Acquire) as u64;
        let map_cam = LIVE_MAP_CAM.load(Ordering::Acquire) as u64;
        let last_us = LAST_MAP_UPDATE_US.load(Ordering::Acquire);
        let recent = last_us != 0 && gameinput::monotonic_us().saturating_sub(last_us) <= MAP_UPDATE_STALE_US;
        is_map_active_at(base, handler, map_cam, recent)
    };
    let mut new = look_at(base, map);
    if !hooked {
        // Without the mouse hook only a pause and the main menu count.
        new = Now { paused: new.paused, main_menu: new.main_menu, ..Now::default() };
    }
    let old = Now::of_bits(NOW.swap(new.bits(), Ordering::AcqRel));
    if old.seat != new.seat {
        tracing::info!(seat = ?new.seat, "vehicle seat state changed");
    }
}

pub(super) fn look_at(base: usize, map: bool) -> Now {
    let on = |rva: usize| global::<u8>(base, rva).is_some_and(|on| on != 0);
    let paused = on(USER_PAUSE) || on(MENU_PAUSE) || on(SYS_PAUSE);
    let front_end = on(UI_FRONTEND_ACTIVE);
    let extra = global::<u32>(base, EXTRA_PAUSE).is_some_and(|n| n != 0);
    let player = global::<u64>(base, LOCAL_PLAYER).unwrap_or(0);
    let [pause_menu, shop, wheel] = hud_shows(base, [HUD_PAUSE_MENU, HUD_SHOP_MENU, HUD_QUICK_SELECT]);
    let modal = || {
        peek_ptr((base + UI_MODAL_MGR) as u64).and_then(|mgr| peek::<u32>(mgr + 0x14)).is_some_and(|open| open != 0)
    };
    let stopped = front_end || paused || player == 0;
    let menu = map || stopped || pause_menu || shop || !wheel && (extra || modal());
    Now {
        map,
        menu,
        paused: map || player != 0 && (paused || extra || pause_menu),
        wheel: !(map || stopped || pause_menu || shop) && wheel,
        pause_screen: pause_menu,
        main_menu: player == 0,
        seat: if menu { VehicleSeat::None } else { vehicle_seat_for_player(base, player) },
    }
}

/// Which of these parts of the HUD are on the screen.
fn hud_shows(base: usize, parts: [u32; 3]) -> [bool; 3] {
    let table = || {
        let mgr = peek_ptr((base + UI_HUD_MGR) as u64)?;
        let entries = peek_ptr(mgr + 0x20)?;
        let count = usize::from(peek::<u16>(mgr + 0x28)?);
        (1..=4096).contains(&count).then_some((entries, count))
    };
    let Some((entries, count)) = table() else {
        return [false; 3];
    };
    parts.map(|hash| hud_comp_visible(base, entries, count, hash))
}

/// `entries`: `{u32 hash, u32, component}` by growing hash.
pub(super) fn hud_comp_visible(base: usize, entries: u64, count: usize, hash: u32) -> bool {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let Some([name, comp]) = peek::<[u64; 2]>(entries + (mid * 16) as u64) else {
            return false;
        };
        match (name as u32).cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return is_shown(base, comp).unwrap_or(false),
        }
    }
    false
}

fn is_shown(base: usize, comp: u64) -> Option<bool> {
    if !ptr_ok(comp) {
        return None;
    }
    let vfn: u64 = peek(peek_ptr(comp)? + 0x28)?;
    let state: u8 = peek(comp + 0x3a)?;
    let suppress: u16 = peek(comp + 0x38)?;
    let vis: u32 = peek(comp + 0x34)?;
    let standard = vfn == (base + HUD_STD_STATE_VFN) as u64;
    Some(standard && state == 2 && suppress == 0 && ((vis & 2) != 0 || (vis & 1) == 0))
}

pub(super) fn is_map_active_at(base: usize, handler: u64, map_cam_override: u64, recent_update: bool) -> bool {
    recent_update && base != 0 && ptr_ok(handler) && map_shown(base, handler, map_cam_override).unwrap_or(false)
}

/// As [`is_map_handler_bound`] and [`is_widget_visible`], through copies.
fn map_shown(base: usize, handler: u64, map_cam_override: u64) -> Option<bool> {
    if peek::<u64>(handler)? != (base + MAP_INPUT_HANDLER_VTABLE) as u64 || peek::<u8>(handler + 0x3c)? == 0 {
        return None;
    }
    peek_ptr(handler + 0x48)?;
    let map_cam = if ptr_ok(map_cam_override) && (map_cam_override & 0x0f) == 0 {
        map_cam_override
    } else {
        peek_ptr(peek_ptr(handler + 0x30)? + 0x10)?
    };
    peek_ptr(map_cam)?;
    let flags: u32 = peek(map_cam + 0x148)?;
    let [shown, _, active]: [u8; 3] = peek(map_cam + 0x153)?;
    peek_ptr(map_cam + 0x1c0)?;
    Some((flags & 0x400) == 0 && shown == 1 && active == 1)
}

pub fn is_map_active() -> bool {
    now().map
}

pub fn is_radial_wheel_active() -> bool {
    now().wheel
}

pub fn is_pause_menu_open() -> bool {
    now().paused
}

pub fn is_pause_screen_shown() -> bool {
    now().pause_screen
}

pub fn is_main_menu() -> bool {
    now().main_menu
}

pub fn is_menu_or_paused() -> bool {
    now().menu
}

pub fn vehicle_seat() -> VehicleSeat {
    now().seat
}
