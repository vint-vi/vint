//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While the menu owns input the
//! title gets no pad or keyboard input. At close
//! only the keys and buttons still held wait for release. Drawn by
//! `vint_gpu::overlay`.
//!
//! Its fourth page, HUD, sets what the F9 panel (`vint_gpu::overlay::perf`) shows: its state, and each of its
//! parts on or off (kept in hud.ini beside the settings file); the panel resizes to what is left.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use vint_game::settings::{Page, Target, When};
use vint_gpu::overlay::{self, Band, Panel, Row, Span, Tone, perf};
use vint_gpu::play_profile::{self as profile, Phase};

use crate::modules::gameinput::mnk;
use crate::modules::gameinput::padcfg;

use super::{Pick, QUEUED, State, file, save, state};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// Optional first-person action for callers of `input`. The game uses
/// the bound camera key directly, leaving F7 available for other hooks.
pub const FIRST_PERSON: u32 = 0x200;

pub const HANDOFF: u32 = 0x400;

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);

const COLUMNS: u16 = 76;
/// Options shown at once; the list scrolls past them.
const VISIBLE: usize = 10;
const LABEL_AT: u16 = 2;
const VALUE_AT: u16 = 34;
const WHEN_AT: u16 = 60;
/// Rows of the selected option's description.
const ABOUT_ROWS: usize = 3;
/// Rows of when its change takes effect.
const EFFECT_ROWS: usize = 2;

const PAGE_COUNT: usize = 6;
const TAB_PICTURE: usize = 0;
const TAB_CONTROLS: usize = 1;
const TAB_UNTESTED: usize = 2;
const TAB_HUD: usize = 3;
const TAB_PAD: usize = 4;
const TAB_EXPERIMENTS: usize = 5;
/// The pages' names in the title row, as translation keys.
const TAB_NAMES: [&str; PAGE_COUNT] = [
    "menu.tab.picture",
    "menu.tab.controls",
    "menu.tab.untested",
    "menu.tab.hud",
    "menu.tab.pad",
    "menu.tab.experiments",
];

/// Recording actions come first. They never edit hud.ini or change the F9 mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudRow {
    Record,
    Mark,
    Mode,
    Item(usize),
    ShowAll,
}

// These three tabs have a fixed row order. Only their labels and values
// depend on the active profile, device and language.
static HUD_ROWS: LazyLock<Vec<HudRow>> = LazyLock::new(|| {
    let mut rows = vec![HudRow::Record, HudRow::Mark, HudRow::Mode];
    rows.extend((0..perf::ITEMS.len()).map(HudRow::Item));
    rows.push(HudRow::ShowAll);
    rows
});

/// The F9 panel's states in the order the HUD tab offers them (`perf::state`'s numbers) and their names' keys.
const HUD_MODES: [(u32, &str); 4] = [
    (1, "menu.hud.mode.compact"),
    (2, "menu.hud.mode.full"),
    (3, "menu.hud.mode.fps"),
    (0, "menu.hud.mode.hidden"),
];

/// Native mouse sensitivity presets offered in `F10 -> Controls`.
const SENS_STEPS: &[f32] = &[
    0.0004, 0.0006, 0.0008, 0.0010, 0.0012, 0.0015, 0.0020, 0.0025, 0.0030, 0.0040, 0.0050, 0.0070,
    0.0100,
];

/// Rows of the `Controls` tab: MnK options, rebindable actions, and Reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControlRow {
    Enabled,
    Sensitivity,
    InvertY,
    VehicleAutoCenter,
    MenuMouse,
    Prompts,
    Bind(usize),
    ResetDefaults,
    Restart,
    Quit,
}

static CONTROL_ROWS: LazyLock<Vec<ControlRow>> = LazyLock::new(|| {
    let mut rows = vec![
        ControlRow::Enabled,
        ControlRow::Sensitivity,
        ControlRow::InvertY,
        ControlRow::VehicleAutoCenter,
        ControlRow::MenuMouse,
        ControlRow::Prompts,
    ];
    rows.extend((0..mnk::CONTROLS.len()).map(ControlRow::Bind));
    rows.extend([
        ControlRow::ResetDefaults,
        ControlRow::Restart,
        ControlRow::Quit,
    ]);
    rows
});

#[derive(Clone, Copy, Debug)]
struct Rebind {
    control_idx: usize,
    pad_key: usize,
    /// Wait for the Enter/A press that started rebinding to be released first.
    wait_release: bool,
}

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    pinned: bool,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; PAGE_COUNT],
    top: [usize; PAGE_COUNT],
    /// While a value is being chosen: its index in the option's picks.
    edit: Option<usize>,
    /// While waiting for the user to press a key / mouse button / wheel to rebind.
    rebind: Option<Rebind>,
    /// Ignore navigation keys until all keys are released after a rebind finishes.
    rebind_swallow: bool,
    /// F10 > Pad: waiting for a press on the pad to bind a button to.
    pad_bind: Option<PadBind>,
    /// What was held at the last poll.
    held: u32,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// A line for the next panel (a confirmation or refused change).
    note: Option<String>,
    /// Recheck live GPU status with the pad at rest. Rebuild the overlay
    /// only when the message changes.
    watch: Option<(Target, String, Instant)>,
    profile: Option<(profile::Status, Instant)>,
}

static BIND_KEYS: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (b'A'..=b'Z')
        .chain(b'0'..=b'9')
        .chain([
            32, 16, 17, 18, 20, 8, 9, 13, 33, 34, 35, 36, 37, 38, 39, 40, 45, 1, 2, 4, 5, 6, 14, 15,
        ])
        .chain(0x70..=0x7B)
        .filter(|&vk| vk != 0x79)
        .chain([46])
        .collect()
});

/// The options of a settings page, by index.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    let target = match page {
        TAB_PICTURE => Page::Picture,
        TAB_UNTESTED => Page::Untested,
        TAB_EXPERIMENTS => Page::Experiments,
        _ => return Vec::new(),
    };
    (0..s.opts.len())
        .filter(|&i| s.opts[i].def.page == target && !HIDDEN.contains(&s.opts[i].def.key))
        .filter(|&i| s.opts[i].def.key != "ultrawide" || ultrawide_started())
        .collect()
}

/// The launcher started the game with the ultrawide mod (`VINT_ULTRAWIDE_DLL`): only then does the menu list its
/// size; off in the launcher, the menu gives no way to it.
fn ultrawide_started() -> bool {
    std::env::var_os("VINT_ULTRAWIDE_DLL").is_some_and(|p| !p.is_empty())
}

/// Options the menu does not list: the upscaler (the launcher picks it; `fsr_version`'s off and FSR take its place
/// in the menu), the two frame generation lines the one `frame_gen` line took the place of, and the borderless switch
/// `display_mode` took the place of. They still read their switches and the file, as the launcher starts the game
/// with them; `fsr_version`, `upscaler_mode`, `frame_gen`, `frame_rate`, `display_mode`, `anti_lag`, `resolution` and
/// `ultrawide` are the menu's, shared with the launcher through the settings file.
const HIDDEN: &[&str] = &[
    "upscaler",
    "frame_generation",
    "frame_generator",
    "borderless",
    // The launcher needs the native title path for Upscaler = Off.
    // All user-facing input sizes come from the one FSR preset.
    "scaling_mode",
    // File compatibility and temporary renderer resets only. Persisting
    // the title's mode 0 can leave the FSR output black or blurred.
    "taa",
];

/// Where `pick` stands in an option's picks: the default first.
fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Whether the menu is shown (mouse and keyboard lets the mouse go while it is).
pub fn is_open() -> bool {
    super::menu_open()
}

fn nearest_sens_idx(sens: f32) -> usize {
    SENS_STEPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            ((*a - sens).abs())
                .partial_cmp(&((*b - sens).abs()))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map_or(5, |(i, _)| i)
}

/// Legacy signature kept for tests/callers without raw key list.
#[allow(dead_code)]
pub fn input(held: u32, anything: bool) -> bool {
    input_with_keys(held, anything, &[])
}

/// Asked for when the pause menu's store entry is chosen (`crate::mousehook::watch_store_page`): the menu opens at
/// its next poll on Quit to desktop, "quit now" picked, so the next confirm quits and Back closes it.
static ASK_QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Only the transient queue changes. The title still sees the same reset
/// pulse, but saving an unrelated F10 setting in the middle cannot persist
/// the temporary TAA value. Restore the actual preference, even if changed.
fn queue_reset(s: &mut State, start: bool) -> bool {
    let Some(opt) = s.opts.iter_mut().find(|o| o.def.key == "taa") else {
        return false;
    };
    if opt.when(s.live) != When::Reset {
        return false;
    }
    let to = if start {
        Some(opt.wanted.map_or(0, |i| (i + 1) % opt.def.choices.len()))
    } else {
        opt.wanted
    };
    println!(
        "settings       menu: taa {} -> {}, temporary renderer reset",
        opt.text(opt.running),
        opt.text(to)
    );
    opt.queued = Some(to);
    QUEUED.store(true, std::sync::atomic::Ordering::Release);
    true
}

/// The title's frame reset (the renderer's resources made again), the way an F10 change of a restart-list option
/// asks for it: "taa" toggled and put back 2 s later. Fixes the flickering shadows and lights some starts have after
/// a loading screen (testers: any F10 change of that kind cured it). On its own thread; a second ask while one runs
/// is dropped.
pub fn reset_frame(why: &'static str) {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("VINT frame reset".into())
        .spawn(move || {
            tracing::info!(
                why,
                "settings: frame reset asked (taa toggled and put back)"
            );
            for step in 0..2 {
                {
                    let mut g = state();
                    let Some(s) = g.as_mut() else { break };
                    if !queue_reset(s, step == 0) {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            RUNNING.store(false, std::sync::atomic::Ordering::Release);
        })
    {
        RUNNING.store(false, std::sync::atomic::Ordering::Release);
        tracing::warn!(%error, "settings: could not start renderer reset");
    }
}

/// Test switch `VINT_RESET_AT_S=<s>`: that many seconds after the start, the title's frame reset an F10 change of
/// a restart-list option asks for (the renderer's resources made again), by toggling "taa" and back 2 s later.
pub fn reset_test_thread() {
    let Some(secs) = std::env::var("VINT_RESET_AT_S")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("VINT reset test".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            reset_frame("VINT_RESET_AT_S");
        });
}

pub fn ask_quit() {
    ASK_QUIT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The menu's share of a poll of the input: `held` actions, `anything` pressed,
/// and `raw_vks` (currently held keyboard virtual keys for live key rebinding).
/// Returns true if the title is to get no input from this poll.
pub fn input_with_keys(held: u32, anything: bool, raw_vks: &[u8]) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    if ASK_QUIT.swap(false, std::sync::atomic::Ordering::Relaxed)
        && let Some(at) = CONTROL_ROWS.iter().position(|&r| r == ControlRow::Quit)
    {
        discard_preview(s);
        s.menu.pinned = false;
        s.menu.open = true;
        super::set_menu_open(true);
        s.menu.page = TAB_CONTROLS;
        s.menu.cursor[TAB_CONTROLS] = at;
        s.menu.edit = Some(1);
        s.menu.rebind = None;
        s.menu.pad_bind = None;
        s.menu.rebind_swallow = false;
        mnk::set_capturing_rebind(false);
        // The confirm that asked is still held: it must not confirm here too.
        s.menu.held = held;
        s.menu.note = Some("Quit to Desktop? Confirm to quit, Back to stay.".to_owned());
        keep_cursor_in_view(s);
        show(s);
        tracing::info!("pause menu: Quit to Desktop chosen; asking to quit");
        return true;
    }
    // While listening for a keybind press, capture any key, mouse button, or scroll wheel.
    if s.menu.open
        && let Some(mut rb) = s.menu.rebind
    {
        if rb.wait_release {
            let _ = mnk::take_rebind_mouse_vk();
            if !anything {
                rb.wait_release = false;
                s.menu.rebind = Some(rb);
            }
            s.menu.held = held;
            return true;
        }
        let mouse_vk = mnk::take_rebind_mouse_vk();
        // A controller-only player can also assign a keyboard or mouse
        // binding. A real keyboard key keeps priority over the selector.
        let pressed = held & !s.menu.held;
        s.menu.held = held;
        let key_vk = raw_vks.iter().copied().find(|&vk| vk != 0x79).or_else(|| {
            if pressed & (BACK | TOGGLE) != 0 {
                return Some(0x1B);
            }
            if pressed & CONFIRM != 0 {
                return Some(BIND_KEYS[rb.pad_key]);
            }
            if pressed & DIRECTIONS != 0 {
                let step = if pressed & (UP | DOWN) != 0 { 10 } else { 1 };
                let n = BIND_KEYS.len();
                rb.pad_key = (rb.pad_key
                    + if pressed & (UP | LEFT) != 0 {
                        n - step
                    } else {
                        step
                    })
                    % n;
                s.menu.rebind = Some(rb);
                show(s);
            }
            None
        });
        if let Some(vk) = mouse_vk.or(key_vk) {
            s.menu.rebind = None;
            mnk::set_capturing_rebind(false);
            s.menu.rebind_swallow = true;
            s.menu.held = held;
            let meta = mnk::CONTROLS[rb.control_idx];
            if vk == 0x1B {
                s.menu.note = Some("Rebind cancelled.".to_owned());
            } else if vk == 0x2E {
                match mnk::update(|b| {
                    b.set_keys_for(meta.key, Vec::new());
                }) {
                    Ok(path) => {
                        s.menu.note = Some(format!(
                            "Cleared {} (saved to {}).",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!("Cleared {} (save failed: {e}).", meta.label));
                    }
                }
            } else {
                match mnk::rebind_control(meta.key, vk) {
                    Ok((name, path)) => {
                        println!(
                            "mnk            rebound {} -> {} (written to {})",
                            meta.key,
                            name,
                            path.display()
                        );
                        s.menu.note = Some(format!(
                            "Bound {} -> {name} (saved to {}).",
                            meta.label,
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(format!(
                            "Bound {} live, but could not save bindings.ini ({e}).",
                            meta.label
                        ));
                    }
                }
            }
            show(s);
        }
        return true;
    }

    // F10 > Pad: the next button pressed on the pad is bound (after the one that chose the row is let go); Esc, or
    // no press for a while, gives up.
    if s.menu.open
        && let Some(mut pb) = s.menu.pad_bind
    {
        s.menu.held = held;
        let raw = padcfg::menu_raw();
        if raw_vks.contains(&0x1B) || held & TOGGLE != 0 || pb.since.elapsed() >= PAD_BIND_WAIT {
            s.menu.pad_bind = None;
            s.menu.rebind_swallow = true;
            s.menu.note = Some(vint_core::i18n::text("menu.pad.bind.cancelled").to_owned());
            show(s);
            return true;
        }
        if pb.wait_release {
            if raw == 0 {
                pb.wait_release = false;
                s.menu.pad_bind = Some(pb);
            }
            return true;
        }
        if let Some(source) = padcfg::button_in(raw) {
            padcfg::bind(pb.target, source);
            s.menu.pad_bind = None;
            s.menu.rebind_swallow = true;
            let what = padcfg::name(pb.target);
            let on = padcfg::name(source);
            s.menu.note = Some(pad_note(what, on));
            tracing::info!(game = what, pad = on, "F10 > Pad: bound");
            show(s);
        }
        return true;
    }

    if s.menu.open && s.menu.rebind_swallow {
        let _ = mnk::take_rebind_mouse_vk();
        if !anything {
            s.menu.rebind_swallow = false;
            s.menu.held = 0;
        } else {
            s.menu.held = held;
        }
        return true;
    }

    let pressed = held & !s.menu.held;
    s.menu.held = held;
    if pressed & FIRST_PERSON != 0
        && let Some(o) = s
            .opts
            .iter()
            .position(|o| o.def.target == Target::FirstPerson)
    {
        // Its choices are off, on.
        change(s, o, Some(usize::from(!crate::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close(s);
        } else {
            s.menu.open = true;
            super::set_menu_open(true);
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        // (What was held as it closed waits for its release in the input hub: `HELD_AT_CLOSE`.)
        return false;
    }
    if pressed & HANDOFF != 0 && s.menu.page == TAB_PICTURE && s.menu.edit.is_some() {
        s.menu.pinned = !s.menu.pinned;
        s.menu.repeat = None;
        super::set_menu_open(!s.menu.pinned);
        show(s);
        return true;
    }
    let now = Instant::now();
    let mut act = if s.menu.pinned { 0 } else { pressed & !HANDOFF };
    match s.menu.repeat {
        _ if !s.menu.pinned && pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        if !picture_action(s, act) {
            act_on(s, act);
        }
        if s.menu.open {
            show(s);
        }
    } else if let Some((last, at)) = s.menu.profile.as_mut()
        && now >= *at
    {
        *at = now + Duration::from_millis(250);
        if *last != profile::status() {
            show(s);
        }
    } else if let Some((target, status, at)) = s.menu.watch.as_mut()
        && now >= *at
    {
        // A live change can switch from pending to active or fallback
        // after confirmation. No navigation is needed to see the result.
        *at = now + Duration::from_millis(250);
        if super::ours_status(*target) != *status {
            show(s);
        }
    }
    !s.menu.pinned
}

pub(super) fn reset_previous(s: &mut State) {
    // The previous menu may still own the overlay or be listening for
    // a key. Discard its pending actions with its settings block.
    if s.menu.open {
        close(s);
    }
    ASK_QUIT.store(false, std::sync::atomic::Ordering::Relaxed);
    QUEUED.store(false, std::sync::atomic::Ordering::Release);
}

fn close(s: &mut State) {
    discard_preview(s);
    s.menu.pinned = false;
    s.menu.open = false;
    s.menu.pad_bind = None;
    super::set_menu_open(false);
    s.menu.edit = None;
    s.menu.rebind = None;
    s.menu.rebind_swallow = false;
    mnk::set_capturing_rebind(false);
    s.menu.repeat = None;
    s.menu.watch = None;
    s.menu.profile = None;
    s.menu.note = None;
    overlay::hide();
}

fn keep_cursor_in_view(s: &mut State) {
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

/// Every F10 tab uses the same browse, edit and cancel rules. A row
/// action (including Record or a new binding) has no choice index.
enum Confirm {
    Row,
    Choice(usize),
}

fn navigate(s: &mut State, act: u32, rows: usize, choices: usize) -> Option<Confirm> {
    let page = s.menu.page;
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let n = choices.max(1);
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            return Some(Confirm::Choice(e % n));
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return None;
    }
    let at = s.menu.cursor[page].min(rows - 1);
    if act & UP != 0 {
        s.menu.cursor[page] = (at + rows - 1) % rows;
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % rows;
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (page + PAGE_COUNT - 1) % PAGE_COUNT;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (page + 1) % PAGE_COUNT;
    } else if act & CONFIRM != 0 {
        keep_cursor_in_view(s);
        return Some(Confirm::Row);
    } else if act & BACK != 0 {
        close(s);
        return None;
    }
    keep_cursor_in_view(s);
    None
}

fn act_on(s: &mut State, act: u32) {
    let page = s.menu.page;
    match page {
        TAB_CONTROLS => return act_on_controls(s, act),
        TAB_HUD => return act_on_hud(s, act),
        TAB_PAD => return act_on_pad(s, act),
        _ => {}
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&o) = list.get(at) else { return };
    // Left/right jump between common display rates. Up/down retain
    // single-FPS precision, including custom values from the launcher.
    if s.opts[o].def.key == "frame_rate"
        && let Some(e) = s.menu.edit
        && act & (LEFT | RIGHT) != 0
    {
        const STOPS: &[usize] = &[
            0, 30, 40, 45, 60, 70, 75, 90, 120, 144, 165, 180, 240, 360, 480, 1000,
        ];
        let mut stops = std::iter::once(0).chain(STOPS.iter().map(|rate| rate + 1));
        s.menu.edit = Some(if act & LEFT != 0 {
            stops.rfind(|&stop| stop < e).unwrap_or(1001)
        } else {
            stops.find(|&stop| stop > e).unwrap_or(0)
        });
        return;
    }
    let choices = s.opts[o].def.choices.len() + 1;
    match navigate(s, act, list.len(), choices) {
        Some(Confirm::Choice(e)) => change(s, o, pick(e)),
        Some(Confirm::Row) => match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
            Some(var) => {
                s.menu.note = Some(vint_core::i18n::format("menu.note.fixed_by_env", &[&var]));
            }
            None => s.menu.edit = Some(index(s.opts[o].wanted)),
        },
        None => {}
    }
}

fn previewable(opt: &super::Opt) -> bool {
    opt.env.is_none() && matches!(opt.def.target, Target::Exposure | Target::Sharpening
        | Target::HdrMode | Target::HdrMapper | Target::HdrPeak | Target::HdrGame | Target::HdrUi)
}

fn preview(opt: &super::Opt, value: Pick) {
    if previewable(opt) {
        super::ours(opt.def, value.map(|i| opt.def.choices[i].value));
    }
}

fn discard_preview(s: &State) {
    if s.menu.page == TAB_PICTURE
        && let Some(edit) = s.menu.edit
        && let Some(&o) = on_page(s, TAB_PICTURE).get(s.menu.cursor[TAB_PICTURE])
        && pick(edit) != s.opts[o].wanted
    {
        preview(&s.opts[o], s.opts[o].running);
    }
}

// Keep the editor on screen after Apply. Never publish a reset or a new
// preference until the complete file has been written successfully.
fn picture_action(s: &mut State, act: u32) -> bool {
    let Some(e) = s.menu.edit.filter(|_| s.menu.page == TAB_PICTURE) else {
        return false;
    };
    let list = on_page(s, TAB_PICTURE);
    let Some(&o) = list.get(s.menu.cursor[TAB_PICTURE]) else {
        return false;
    };
    let opt = &s.opts[o];
    let dirty = pick(e) != opt.wanted;
    s.menu.note = None;
    if act & BACK != 0 {
        if dirty {
            preview(opt, opt.running);
        }
        s.menu.edit = dirty.then(|| index(opt.wanted));
    } else if act & CONFIRM != 0 {
        if dirty {
            let def = opt.def;
            let mut next = s.file.clone();
            next.set(
                def.key,
                pick(e).map_or("default", |i| def.choices[i].text),
                def.page,
            );
            match save(&s.path, &next.text()) {
                Ok(()) => {
                    s.file = next;
                    apply_change(s, o, pick(e), "saved");
                    s.menu.note = Some("Saved".into());
                }
                Err(err) => s.menu.note = Some(format!("Save failed. Retry or cancel. {err}")),
            }
        }
    } else if act & (PREV_PAGE | NEXT_PAGE) != 0 {
        if dirty {
            s.menu.note = Some("Apply or cancel before switching settings.".into());
        } else {
            let at = s.menu.cursor[TAB_PICTURE];
            for i in 1..list.len() {
                let offset = if act & NEXT_PAGE != 0 {
                    i
                } else {
                    list.len() - i
                };
                let next = (at + offset) % list.len();
                let option = &s.opts[list[next]];
                if option.env.is_none() {
                    s.menu.cursor[TAB_PICTURE] = next;
                    s.menu.edit = Some(index(option.wanted));
                    keep_cursor_in_view(s);
                    break;
                }
            }
        }
    } else if act & DIRECTIONS != 0 {
        // Auto exposure is neutral. Start with the adjacent EV step.
        if e == 0
            && opt.def.target == Target::Exposure
            && let Some(zero) = opt.def.choices.iter().position(|c| c.value == 0.)
        {
            s.menu.edit = Some(zero + 1);
        }
        act_on(s, act & DIRECTIONS);
        if let Some(value) = s.menu.edit {
            preview(&s.opts[o], pick(value));
        }
    }
    true
}

fn show_picture(s: &mut State, o: usize, e: usize) {
    let opt = &s.opts[o];
    let when = opt.when(s.live);
    let pinned = s.menu.pinned;
    let dirty = pick(e) != opt.wanted;
    let live = dirty && previewable(opt);
    let status = super::ours_status(opt.def.target);
    s.menu.watch = Some((
        opt.def.target,
        status.clone(),
        Instant::now() + Duration::from_millis(250),
    ));
    let title = vint_core::i18n::text(TAB_NAMES[TAB_PICTURE]);
    let mut rows = vec![row(
        Band::Title,
        vec![
            span(0, format!("VINT  /  {title}"), Tone::Heading),
            span(
                26,
                if pinned {
                    "Game control"
                } else {
                    "Menu control"
                },
                Tone::Value,
            ),
        ],
    )];
    let list = on_page(s, TAB_PICTURE);
    let at = s.menu.cursor[TAB_PICTURE];
    let neighbour = |step: usize| {
        let opt = &s.opts[list[(at + step) % list.len()]];
        let value = opt
            .env
            .as_ref()
            .map_or_else(|| opt.display_text(opt.wanted), |v| v.0.clone());
        row(
            Band::Plain,
            vec![
                span(0, setting_label(opt.def), Tone::Dim),
                span(23, value, Tone::Dim),
            ],
        )
    };
    rows.push(neighbour(list.len() - 1));
    rows.push(row(
        if pinned { Band::Plain } else { Band::Selected },
        vec![
            span(0, setting_label(opt.def), Tone::Text),
            span(
                21,
                if pinned {
                    opt.display_text(pick(e))
                } else {
                    edit_value(opt, e)
                },
                Tone::Value,
            ),
        ],
    ));
    let n = opt.def.choices.len();
    if previewable(opt) && n > 1 && !matches!(opt.def.target, Target::HdrMode | Target::HdrMapper) {
        let i = pick(e)
            .or_else(|| opt.def.choices.iter().position(|c| c.value == 0.))
            .unwrap_or(0);
        let pos = (i * 65535 / (n - 1)) as u16;
        rows.push(row(
            Band::Meter {
                parts: vec![(pos, overlay::accent())],
                mark: Some(pos),
                thick: 7,
            },
            vec![],
        ));
    }
    rows.push(neighbour(1));
    rows.push(rule());
    if dirty {
        rows.push(row(
            Band::Plain,
            vec![
                span(0, if live { "Preview" } else { "Unapplied" }, Tone::Value),
                span(
                    12,
                    format!("Saved   {}", opt.display_text(opt.wanted)),
                    Tone::Text,
                ),
            ],
        ));
    }
    if opt.queued.is_some() || opt.running != opt.wanted {
        rows.push(row(
            Band::Plain,
            vec![
                span(0, "This run", Tone::Dim),
                span(12, opt.display_text(opt.running), Tone::Text),
            ],
        ));
    }

    let mut lines = |message: &str, count, tone| {
        for line in wrap(message, 39).into_iter().take(count) {
            rows.push(row(Band::Plain, vec![span(0, line, tone)]));
        }
    };
    if let Some(note) = &s.menu.note {
        lines(note, 2, Tone::Later);
    }
    if !previewable(opt) || status.is_empty() && !dirty {
        lines(&file::when_localized(when), 3, Tone::Text);
    }
    lines(&status, 3, Tone::Dim);
    rows.push(rule());
    let sony = padcfg::playstation_names();
    if !pinned {
        if !dirty {
            let tabs = if sony { "L1 / R1" } else { "LB / RB" };
            rows.push(row(
                Band::Plain,
                vec![span(
                    0,
                    format!("{tabs}   Previous / next setting"),
                    Tone::Dim,
                )],
            ));
        }
        let apply = if sony { "Cross" } else { "A" };
        let back = if sony { "Circle" } else { "B" };
        let action = if dirty { "Cancel" } else { "Back" };
        let left = if dirty {
            format!("{apply}/Enter Apply")
        } else {
            "Left / Right Adjust".into()
        };
        rows.push(row(
            Band::Plain,
            vec![span(0, format!("{left}   {back}/Esc {action}"), Tone::Text)],
        ));
    }
    let stick = if sony { "R3" } else { "RS" };
    let target = if pinned {
        "Return to settings"
    } else {
        "Control game"
    };
    rows.push(row(
        Band::Plain,
        vec![span(0, format!("{stick}/F6   {target}"), Tone::Value)],
    ));
    overlay::show_picture(Panel { columns: 40, rows }, pinned);
}

fn control_choice_count(row: ControlRow) -> usize {
    match row {
        ControlRow::Enabled
        | ControlRow::InvertY
        | ControlRow::MenuMouse
        | ControlRow::Quit
        | ControlRow::Restart => 2,
        ControlRow::VehicleAutoCenter | ControlRow::Prompts => 3,
        ControlRow::ResetDefaults => 4,
        ControlRow::Sensitivity => SENS_STEPS.len(),
        ControlRow::Bind(_) => 0,
    }
}

fn control_current_edit_idx(row: ControlRow) -> usize {
    let b = mnk::current();
    match row {
        ControlRow::Enabled => usize::from(b.enabled),
        ControlRow::Sensitivity => nearest_sens_idx(b.mouse_sensitivity),
        ControlRow::InvertY => usize::from(b.invert_y),
        ControlRow::VehicleAutoCenter => b.vehicle_auto_center.to_index(),
        ControlRow::MenuMouse => usize::from(b.menu_mouse),
        ControlRow::Prompts => b.prompts.to_index(),
        ControlRow::ResetDefaults => 0, // 0 = cancel, 1 = Standard, 2 = Standard FPS, 3 = everything
        ControlRow::Quit | ControlRow::Restart => 0,
        ControlRow::Bind(_) => 0,
    }
}

fn control_edit_choice_text(row: ControlRow, idx: usize) -> String {
    match row {
        ControlRow::Enabled | ControlRow::InvertY | ControlRow::MenuMouse => {
            if idx == 0 {
                "off".to_owned()
            } else {
                "on".to_owned()
            }
        }
        ControlRow::VehicleAutoCenter => mnk::AutoCenterMode::from_index(idx)
            .display_label()
            .to_owned(),
        ControlRow::Prompts => mnk::PromptMode::from_index(idx).as_str().to_owned(),
        ControlRow::Sensitivity => format!("{:.4}", SENS_STEPS[idx.min(SENS_STEPS.len() - 1)]),
        ControlRow::Quit => {
            if idx == 1 {
                "quit now".to_owned()
            } else {
                "cancel".to_owned()
            }
        }
        ControlRow::Restart => vint_core::i18n::text(if idx == 1 {
            "menu.restart.now"
        } else {
            "menu.restart.cancel"
        })
        .to_owned(),
        ControlRow::ResetDefaults => match idx {
            1 => "Standard".to_owned(),
            2 => "Standard FPS".to_owned(),
            3 => "every setting to default".to_owned(),
            _ => "cancel".to_owned(),
        },
        ControlRow::Bind(_) => String::new(),
    }
}

fn apply_control_edit(s: &mut State, row: ControlRow, idx: usize) {
    if row == ControlRow::Restart {
        if idx == 1 {
            if !crate::modules::lifecycle::restart_desktop() {
                s.menu.note = Some(vint_core::i18n::format(
                    "menu.restart.failed",
                    &[&"Start the game from the VINT desktop launcher."],
                ));
            }
        }
        return;
    }
    if row == ControlRow::Quit {
        if idx == 1 {
            // The same end as closing the window: the title suspends, compiled pipelines go to disk, the process ends.
            crate::modules::lifecycle::end_title("quit from the menu", || {});
        }
        return;
    }
    if row == ControlRow::ResetDefaults && idx == 3 {
        // Every setting of every page back to its default (the game's own or the layer's), and the controls too.
        change_many(s, 0..s.opts.len(), None);
        let _ = mnk::reset_defaults();
        crate::mousehook::sync_vehicle_auto_center_from_env();
        println!("settings       menu: every setting and control back to its default");
        return;
    }
    let res = match row {
        ControlRow::Quit | ControlRow::Restart => return,
        ControlRow::Enabled => {
            let on = idx != 0;
            mnk::update(|b| b.enabled = on).map(|p| {
                format!(
                    "Mouse & keyboard -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::Sensitivity => {
            let sens = SENS_STEPS[idx.min(SENS_STEPS.len() - 1)];
            mnk::update(|b| b.mouse_sensitivity = sens).map(|p| {
                format!(
                    "Mouse sensitivity -> {sens:.4} ({})",
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::InvertY => {
            let on = idx != 0;
            mnk::update(|b| b.invert_y = on).map(|p| {
                format!(
                    "Invert mouse Y -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::VehicleAutoCenter => {
            let mode = mnk::AutoCenterMode::from_index(idx);
            crate::mousehook::set_vehicle_auto_center_mode(mode);
            mnk::update(|b| b.vehicle_auto_center = mode).map(|p| {
                format!(
                    "Vehicle auto-center -> {} ({})",
                    mode.display_label(),
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::MenuMouse => {
            let on = idx != 0;
            mnk::update(|b| b.menu_mouse = on).map(|p| {
                format!(
                    "Menu & map mouse -> {} ({})",
                    if on { "on" } else { "off" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::Prompts => {
            let mode = mnk::PromptMode::from_index(idx);
            mnk::update(|b| b.prompts = mode).map(|p| {
                format!(
                    "Button prompts -> {} (next start; {})",
                    mode.as_str(),
                    p.file_name().unwrap_or_default().to_string_lossy()
                )
            })
        }
        ControlRow::ResetDefaults => match idx {
            1 => match mnk::reset_defaults() {
                Ok(p) => {
                    crate::mousehook::sync_vehicle_auto_center_from_env();
                    Ok(format!(
                        "Reset all controls to Standard PC defaults ({}).",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    ))
                }
                Err(e) => Err(e),
            },
            2 => match mnk::reset_standard_fps() {
                Ok(p) => {
                    crate::mousehook::sync_vehicle_auto_center_from_env();
                    Ok(format!(
                        "Applied Standard FPS preset (LS=Shift, A=Ctrl,Enter; {}).",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    ))
                }
                Err(e) => Err(e),
            },
            _ => return,
        },
        ControlRow::Bind(_) => return,
    };
    match res {
        Ok(msg) => {
            println!("mnk            menu: {msg}");
            s.menu.note = Some(msg);
        }
        Err(e) => {
            s.menu.note = Some(format!(
                "Applied live, but failed to save bindings.ini ({e})."
            ));
        }
    }
}

fn act_on_controls(s: &mut State, act: u32) {
    let rows = &*CONTROL_ROWS;
    let at = s.menu.cursor[TAB_CONTROLS].min(rows.len().saturating_sub(1));
    let Some(&cur) = rows.get(at) else { return };
    match navigate(s, act, rows.len(), control_choice_count(cur)) {
        Some(Confirm::Choice(e)) => {
            apply_control_edit(s, cur, e);
        }
        Some(Confirm::Row) => match cur {
            ControlRow::Bind(control_idx) => {
                mnk::set_capturing_rebind(true);
                let _ = mnk::take_rebind_mouse_vk();
                s.menu.rebind = Some(Rebind {
                    control_idx,
                    pad_key: 0,
                    wait_release: true,
                });
                s.menu.note = Some(
                    "Press any key, mouse button, or scroll wheel (Esc cancels, Del clears)."
                        .to_owned(),
                );
            }
            _ => {
                s.menu.edit = Some(control_current_edit_idx(cur));
            }
        },
        None => {}
    }
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
fn change(s: &mut State, o: usize, to: Pick) {
    change_many(s, [o], to);
}

/// A reset is one preference change. Write one complete settings file,
/// then apply each changed option in the original order.
fn change_many(s: &mut State, options: impl IntoIterator<Item = usize>, to: Pick) {
    let mut changed = Vec::new();
    for o in options {
        let opt = &s.opts[o];
        if opt.wanted != to {
            let def = opt.def;
            let text = to.map_or("default", |i| def.choices[i].text);
            s.file.set(def.key, text, def.page);
            changed.push(o);
        }
    }
    if changed.is_empty() {
        return;
    }
    let saved = match save(&s.path, &s.file.text()) {
        Ok(()) => format!("written to {}", s.path.display()),
        Err(e) => format!("not written to {} ({e})", s.path.display()),
    };
    for o in changed {
        apply_change(s, o, to, &saved);
    }
}

fn apply_change(s: &mut State, o: usize, to: Pick, saved: &str) {
    let opt = &mut s.opts[o];
    let (was, def) = (opt.text(opt.wanted), opt.def);
    opt.wanted = to;
    if opt.env.is_some() {
        // A reset changes the stored preference, but cannot override a
        // launcher setting while this run remains fixed by its environment.
        println!(
            "settings       menu: {} {was} -> {}, fixed by the environment; {saved}",
            def.key,
            opt.text(to)
        );
        return;
    }
    // The frame-rate cap: the layer's own cap follows the title's field at once (the title asks for its interval
    // again at the apply the change makes).
    if let Target::Field {
        at: super::FRAME_RATE_AT,
        ..
    } = def.target
    {
        super::ours(def, to.map(|i| def.choices[i].value));
    }
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def, to.map(|i| def.choices[i].value));
            if w == When::Now {
                "at once, by the layer"
            } else {
                "at the title's frame reset, which the layer asks for"
            }
            .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now {
                "at once"
            } else {
                "at once, by the title's frame reset"
            }
            .to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
}

/// Words / characters of `text` in lines of at most `width` display columns.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0usize;
    let mut is_first_word = true;
    for word in text.split_whitespace() {
        let word_w = vint_core::i18n::display_width(word);
        let need_space = usize::from(!is_first_word && col > 0);
        if col > 0 && col + need_space + word_w <= width {
            let line = lines.last_mut().expect("one line at least");
            if need_space > 0 {
                line.push(' ');
                col += 1;
            }
            line.push_str(word);
            col += word_w;
        } else if word_w <= width {
            if col > 0 {
                lines.push(String::new());
            }
            let line = lines.last_mut().expect("one line at least");
            line.push_str(word);
            col = word_w;
        } else {
            // Long CJK run or unspaced token: break on char boundaries by display width.
            if col > 0 && need_space > 0 {
                let first_cw = word.chars().next().map_or(1, vint_core::i18n::char_width);
                if col + 1 + first_cw <= width {
                    lines.last_mut().expect("one line at least").push(' ');
                    col += 1;
                } else {
                    lines.push(String::new());
                    col = 0;
                }
            }
            for ch in word.chars() {
                let cw = vint_core::i18n::char_width(ch);
                if col > 0 && col + cw > width {
                    lines.push(String::new());
                    col = 0;
                }
                lines.last_mut().expect("one line at least").push(ch);
                col += cw;
            }
        }
        is_first_word = false;
    }
    lines
}

// Keep the translated keyboard shortcuts and the original column widths.
fn pad_hints(text: &str, playstation: bool) -> String {
    if playstation {
        text.replace("A/", "X/").replace("B/", "O/")
    } else {
        text.to_owned()
    }
}

fn hint_row(text: &str) -> Row {
    let hints = pad_hints(text, padcfg::playstation_names());
    row(Band::Plain, vec![span(1, hints, Tone::Dim)])
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

/// Preserve the filename at the end of a long status. Bytes and even
/// Unicode scalar counts differ from the columns occupied by CJK paths.
fn status_row(mut status: String) -> Row {
    let max = usize::from(COLUMNS - 2);
    if vint_core::i18n::display_width(&status) > max {
        let mut columns = 3;
        let mut start = status.len();
        for (i, c) in status.char_indices().rev() {
            columns += vint_core::i18n::char_width(c);
            if columns > max {
                break;
            }
            start = i;
        }
        status.replace_range(..start, "...");
    }
    row(Band::Plain, vec![span(1, status, Tone::Later)])
}

fn rule() -> Row {
    row(Band::Rule, Vec::new())
}

fn when_text(when: When) -> (&'static str, Tone) {
    match when {
        When::Now => (vint_core::i18n::text("menu.when.now"), Tone::Now),
        When::Reset => (vint_core::i18n::text("menu.when.reset"), Tone::Now),
        When::Start(_) => (vint_core::i18n::text("menu.when.start"), Tone::Later),
    }
}

fn setting_label(def: &vint_game::settings::Setting) -> &str {
    let key = format!("setting.{}.label", def.key);
    vint_core::i18n::lookup(&key).unwrap_or(def.label)
}

fn setting_about(def: &vint_game::settings::Setting) -> &str {
    let key = format!("setting.{}.about", def.key);
    vint_core::i18n::lookup(&key).unwrap_or(def.about)
}

fn title_row(page: usize) -> Row {
    let heading = vint_core::i18n::text("menu.title");
    let mut title = Vec::new();
    let names: Vec<String> = TAB_NAMES
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let name = vint_core::i18n::text(key);
            if i == page {
                format!("[{name}]")
            } else {
                format!(" {name} ")
            }
        })
        .collect();
    // The tabs against the right edge, a column apart, after the heading whatever the language's words.
    let width = |text: &str| vint_core::i18n::display_width(text) as u16;
    let total: u16 = names.iter().map(|t| width(t) + 1).sum();
    let mut column = COLUMNS.saturating_sub(total + 1).max(1);
    let heading = if column >= width(heading) + 3 {
        heading
    } else {
        "VINT"
    };
    if column >= width(heading) + 3 {
        title.push(span(1, heading, Tone::Heading));
    }
    for (i, text) in names.into_iter().enumerate() {
        let tone = if i == page { Tone::Value } else { Tone::Dim };
        let next = column + width(&text) + 1;
        title.push(span(column, text, tone));
        column = next;
    }
    row(Band::Title, title)
}

fn control_row_info(
    item: ControlRow,
    b: &mnk::Bindings,
) -> (&'static str, String, &'static str, &'static str) {
    let on_off = |v: bool| if v { "on".to_owned() } else { "off".to_owned() };
    match item {
        ControlRow::Enabled => (
            "Mouse & keyboard",
            on_off(b.enabled),
            "now",
            "Enable native 1:1 mouse aiming, map/menu mouse, and custom keybindings (controllers still work).",
        ),
        ControlRow::Sensitivity => (
            "Mouse sensitivity",
            format!("{:.4}", b.mouse_sensitivity),
            "now",
            "Native 1:1 mouse aiming speed (also live-adjustable in-game with [ and ] keys).",
        ),
        ControlRow::InvertY => (
            "Invert mouse Y",
            on_off(b.invert_y),
            "now",
            "Invert vertical camera mouse movement.",
        ),
        ControlRow::VehicleAutoCenter => (
            "Vehicle auto-center",
            b.vehicle_auto_center.display_label().to_owned(),
            "now",
            "Auto-center driving camera: auto (after 1.5s idle, PC default), on (always), or off (F8 cycles).",
        ),
        ControlRow::MenuMouse => (
            "Menu & map mouse",
            on_off(b.menu_mouse),
            "now",
            "Enable mouse hover/click in pause & shop menus and drag/zoom on the map.",
        ),
        ControlRow::Prompts => (
            "Button prompts",
            b.prompts.as_str().to_owned(),
            "next start",
            "On-screen HUD/menu button icons: auto (keycaps when MnK is on), keyboard, or stock xbox.",
        ),
        ControlRow::Bind(i) => {
            let m = mnk::CONTROLS[i];
            (m.label, mnk::format_binding(b, m.key), "rebind", m.about)
        }
        ControlRow::Restart => (
            vint_core::i18n::text("menu.restart.label"),
            vint_core::i18n::text("menu.restart.choose").to_owned(),
            "action",
            vint_core::i18n::text("menu.restart.about"),
        ),
        ControlRow::Quit => (
            "Quit to desktop",
            "choose...".to_owned(),
            "action",
            "Ends the game cleanly (as closing the window does): pick 'quit now' and confirm.",
        ),
        ControlRow::ResetDefaults => (
            "Reset / Preset",
            "choose...".to_owned(),
            "action",
            "Reset the controls to Standard PC defaults, apply the Standard FPS preset (LS=Shift, A=Ctrl), or put every setting (graphics too) back to its default.",
        ),
    }
}

fn show_controls(s: &State) {
    let list = &*CONTROL_ROWS;
    let bindings = mnk::current();
    let mut selected_about = "";
    let at = s.menu.cursor[TAB_CONTROLS].min(list.len().saturating_sub(1));
    let top = s.menu.top[TAB_CONTROLS];
    let mut rows = Vec::new();
    rows.push(title_row(TAB_CONTROLS));
    rows.push(row(
        Band::Plain,
        vec![
            span(
                1,
                "Live MnK settings (use Standard controls in the title's settings).",
                Tone::Dim,
            ),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());

    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let (label, value, tag, about) = control_row_info(item, &bindings);
        if selected {
            selected_about = about;
        }
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, label, label_tone)];
        let tag_tone = if tag == "next start" {
            Tone::Later
        } else {
            Tone::Now
        };
        if selected && let Some(rb) = s.menu.rebind {
            let vk = BIND_KEYS[rb.pad_key];
            let name = if vk == 46 {
                "Clear binding".to_owned()
            } else {
                mnk::vk_name(vk)
            };
            spans.push(span(VALUE_AT, format!("< {name} >"), Tone::Later));
            spans.push(span(WHEN_AT, "listening", Tone::Later));
        } else if selected && let Some(e) = s.menu.edit {
            spans.push(span(
                VALUE_AT,
                format!("< {} >", control_edit_choice_text(item, e)),
                Tone::Value,
            ));
            spans.push(span(WHEN_AT, tag, tag_tone));
        } else {
            spans.push(span(VALUE_AT, value, Tone::Value));
            spans.push(span(WHEN_AT, tag, tag_tone));
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }

    rows.push(rule());
    let mut about = wrap(selected_about, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }

    let effect_text = if s.menu.rebind.is_some() {
        "Press any keyboard key, mouse button (Mouse1-Mouse5), or scroll wheel. Esc cancels; Delete clears.".to_owned()
    } else if let Some(ControlRow::Bind(i)) = list.get(at).copied() {
        format!(
            "Default: {}. Takes effect immediately and saves to bindings.ini.",
            mnk::CONTROLS[i].default_text
        )
    } else {
        "Takes effect immediately and saves to bindings.ini. Hotkeys: F8 auto-center, F11 lock, [/] sens.".to_owned()
    };
    let mut effect = wrap(&effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(
            Band::Plain,
            vec![span(
                1,
                line,
                if s.menu.rebind.is_some() {
                    Tone::Later
                } else {
                    Tone::Now
                },
            )],
        ));
    }

    let status = s
        .menu
        .note
        .clone()
        .unwrap_or_else(|| format!("File: {}", mnk::bindings_path().display()));
    rows.push(status_row(status));
    rows.push(rule());
    let hints = if s.menu.rebind.is_some() {
        "D-pad choose key   A/Enter bind   B/Esc cancel   Delete clear"
    } else if s.menu.edit.is_some() {
        "Left/Right choose   A/Enter set   B/Esc cancel"
    } else {
        "Up/Down move  Left/Right tab  A/Enter edit  B/Esc close  F10 hide"
    };
    rows.push(hint_row(hints));
    overlay::show_settings(
        s.menu.page,
        padcfg::playstation_names(),
        Panel {
            columns: COLUMNS,
            rows,
        },
    );
}

/// Editing adds two arrows. For longer localized defaults, keep the
/// editable word clear of the adjacent timing column.
fn edit_value(opt: &super::Opt, index: usize) -> String {
    let pick = pick(index);
    let text = opt.display_text(pick);
    let space = (WHEN_AT - VALUE_AT) as usize;
    if pick.is_none()
        && opt.def.target.layer_default().is_some()
        && vint_core::i18n::display_width(&text) + 4 >= space
    {
        return format!("< {} >", vint_core::i18n::text("menu.value.default"));
    }
    format!("< {text} >")
}

/// The panel for the menu as it stands, shown from the next present.
fn show(s: &mut State) {
    s.menu.watch = None;
    s.menu.profile = None;
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        show_controls(s);
        return;
    }
    if page == TAB_HUD {
        show_hud(s);
        return;
    }
    if page == TAB_PAD {
        show_pad(s);
        return;
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    if page == TAB_PICTURE
        && let Some(e) = s.menu.edit
        && let Some(&o) = list.get(at)
    {
        show_picture(s, o, e);
        return;
    }
    let top = s.menu.top[page];
    let mut rows = Vec::new();
    rows.push(title_row(page));
    let about_page = match page {
        TAB_PICTURE => vint_core::i18n::text("menu.picture.about"),
        TAB_EXPERIMENTS => vint_core::i18n::text("menu.experiments.about"),
        _ => "Read by the title; their effect on this host is not known.",
    };
    rows.push(row(
        Band::Plain,
        vec![
            span(1, about_page, Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&o) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let opt = &s.opts[o];
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, setting_label(opt.def), label_tone)];
        match (&opt.env, s.menu.edit.filter(|_| selected)) {
            (Some((text, _)), _) => {
                spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                spans.push(span(
                    WHEN_AT,
                    vint_core::i18n::text("menu.when.env"),
                    Tone::Fixed,
                ));
            }
            (None, Some(e)) => {
                spans.push(span(VALUE_AT, edit_value(opt, e), Tone::Value));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
            (None, None) => {
                spans.push(span(VALUE_AT, opt.display_text(opt.wanted), Tone::Value));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let selected = list.get(at).map(|&o| &s.opts[o]);
    let mut about = selected.map_or_else(Vec::new, |o| {
        wrap(setting_about(o.def), (COLUMNS - 2) as usize)
    });
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let (effect, effect_tone, state_line) = match selected {
        Some(o) => match (&o.env, o.def.env) {
            (Some((text, _)), Some(var)) => (
                vint_core::i18n::format("menu.effect.env", &[&var, text]),
                Tone::Fixed,
                String::new(),
            ),
            _ => {
                let when = o.when(s.live);
                let tone = if matches!(when, When::Now | When::Reset) {
                    Tone::Now
                } else {
                    Tone::Later
                };
                let running = if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                    // Controls > Restart the game takes it up now (the launcher starts the game again).
                    format!(
                        "{}  {}",
                        vint_core::i18n::format(
                            "menu.status.this_run",
                            &[&o.display_text(o.running)]
                        ),
                        vint_core::i18n::text("menu.status.restart_hint")
                    )
                } else {
                    super::ours_status(o.def.target)
                };
                (file::when_localized(when), tone, running)
            }
        },
        None => (String::new(), Tone::Dim, String::new()),
    };
    let mut effect = wrap(&effect, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, effect_tone)]));
    }
    if let Some(o) = selected
        // An edited restart-only option must keep its "next start" line.
        && o.wanted == o.running
        && o.env.is_none()
        && matches!(
            o.def.target,
            Target::UpscalePreset
                | Target::FsrVersion
                | Target::FrameGen
                | Target::FramePacing
                | Target::FgReserve
                | Target::RainFix | Target::RayRegeneration
                | Target::DepthOfField
                | Target::Vignette
                | Target::TemporalAa
                | Target::HeatHaze
        )
    {
        s.menu.watch = Some((
            o.def.target,
            state_line.clone(),
            Instant::now() + Duration::from_millis(250),
        ));
    }
    let line = s.menu.note.clone().unwrap_or(state_line);
    rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    if s.manager.is_none() && selected.is_some_and(|o| o.def.target.in_block()) {
        let last = rows.len() - 1;
        rows[last] = row(
            Band::Plain,
            vec![span(
                1,
                vint_core::i18n::text("menu.status.no_hooks"),
                Tone::Fixed,
            )],
        );
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        vint_core::i18n::text("menu.hints.edit")
    } else {
        vint_core::i18n::text("menu.hints.browse")
    };
    rows.push(hint_row(hints));
    overlay::show_settings(
        s.menu.page,
        padcfg::playstation_names(),
        Panel {
            columns: COLUMNS,
            rows,
        },
    );
}

/// Reads which of the F9 panel's parts show from hud.ini beside the settings file at `settings`: every part
/// shows unless the file sets it off. No file, all show.
pub(super) fn load_hud(settings: &std::path::Path) {
    let path = settings.with_file_name("hud.ini");
    let mut mask = perf::ALL_ITEMS;
    if let Ok(text) = std::fs::read_to_string(&path) {
        for entry in file::File::parse(&text).entries() {
            let Some(&(_, bit, _)) = perf::ITEMS
                .iter()
                .find(|(k, _, _)| k.eq_ignore_ascii_case(entry.key))
            else {
                continue;
            };
            match entry.value.to_ascii_lowercase().as_str() {
                "off" | "0" | "false" | "no" => mask &= !bit,
                "on" | "1" | "true" | "yes" => mask |= bit,
                _ => {}
            }
        }
        println!("settings       F9 panel parts from {}", path.display());
    }
    perf::set_items(mask);
}

/// Writes the F9 panel's parts to hud.ini; the file's name, or why it was not written.
fn save_hud(settings: &std::path::Path) -> Result<String, String> {
    let path = settings.with_file_name("hud.ini");
    let mask = perf::items();
    let mut text = String::from("; vint: the parts of the F9 panel (F10 > HUD), on or off.\n");
    for &(key, bit, _) in perf::ITEMS {
        text.push_str(&format!(
            "{key} = {}\n",
            if mask & bit != 0 { "on" } else { "off" }
        ));
    }
    save(&path, &text)
        .map(|()| "hud.ini".to_owned())
        .map_err(|e| e.to_string())
}

/// A HUD part's name and description in the menu's language (`menu.hud.item.<key>.label` / `.about`).
fn hud_item_text(i: usize, what: &str) -> &'static str {
    let key = perf::ITEMS[i].0;
    vint_core::i18n::lookup(&format!("menu.hud.item.{key}.{what}")).unwrap_or(key)
}

fn on_off(on: bool) -> &'static str {
    vint_core::i18n::text(if on {
        "menu.choice.on"
    } else {
        "menu.choice.off"
    })
}

/// The note after a HUD change: what changed, and where it was kept.
fn save_note(name: &str, value: &str, result: Result<String, String>) -> String {
    match result {
        Ok(file) => vint_core::i18n::format("menu.hud.note.saved", &[&name, &value, &file]),
        Err(why) => vint_core::i18n::format("menu.hud.note.not_saved", &[&name, &value, &why]),
    }
}

fn act_on_hud(s: &mut State, act: u32) {
    let rows = &*HUD_ROWS;
    let at = s.menu.cursor[TAB_HUD].min(rows.len() - 1);
    let cur = rows[at];
    match navigate(s, act, rows.len(), HUD_MODES.len()) {
        Some(Confirm::Choice(e)) => {
            let (state, key) = HUD_MODES[e];
            perf::set_state(state);
            let name = vint_core::i18n::text("menu.hud.mode.label");
            s.menu.note = Some(vint_core::i18n::format(
                "menu.hud.note.mode",
                &[&name, &vint_core::i18n::text(key)],
            ));
            println!("settings       menu: F9 panel -> state {state}");
        }
        Some(Confirm::Row) => match cur {
            HudRow::Record => profile::toggle(),
            HudRow::Mark => {
                if !profile::mark() {
                    let key = if profile::active() {
                        "profile.missed"
                    } else {
                        "profile.start_first"
                    };
                    s.menu.note = Some(vint_core::i18n::text(key).to_owned());
                }
            }
            HudRow::Mode => {
                let now = perf::state();
                s.menu.edit = Some(HUD_MODES.iter().position(|&(m, _)| m == now).unwrap_or(0));
            }
            HudRow::Item(i) => {
                let bit = perf::ITEMS[i].1;
                let mask = perf::items() ^ bit;
                perf::set_items(mask);
                let note = save_note(
                    hud_item_text(i, "label"),
                    on_off(mask & bit != 0),
                    save_hud(&s.path),
                );
                println!(
                    "settings       menu: F9 panel {} -> {}",
                    perf::ITEMS[i].0,
                    if mask & bit != 0 { "on" } else { "off" }
                );
                s.menu.note = Some(note);
            }
            HudRow::ShowAll => {
                perf::set_items(perf::ALL_ITEMS);
                let note = save_note(
                    vint_core::i18n::text("menu.hud.show_all.label"),
                    on_off(true),
                    save_hud(&s.path),
                );
                println!("settings       menu: F9 panel, every part on");
                s.menu.note = Some(note);
            }
        },
        None => {}
    }
}

fn profile_row(item: HudRow, p: &profile::Status, tone: Tone) -> Vec<Span> {
    use vint_core::i18n::text;
    let recording = p.phase == Phase::Recording;
    let (label, value, hint) = if item == HudRow::Mark {
        let value = if recording || p.marks > 0 {
            format!("#{}", p.marks)
        } else {
            "-".into()
        };
        ("profile.mark", value, "Ctrl+F9")
    } else {
        let (key, value) = match p.phase {
            Phase::Starting => ("profile.start", text("profile.opening").to_owned()),
            Phase::Saving => ("profile.stop", text("profile.saving").to_owned()),
            Phase::Recording => ("profile.stop", format!("REC  {}", p.elapsed())),
            Phase::Saved => (
                "profile.start",
                format!("{}  {}", text("profile.done"), p.elapsed()),
            ),
            Phase::Limit => ("profile.start", text("profile.full").to_owned()),
            Phase::Failed => ("profile.start", text("profile.error").to_owned()),
            Phase::Ready => ("profile.start", "A / Enter".to_owned()),
        };
        (key, value, "Shift+F9")
    };
    vec![
        span(LABEL_AT, text(label), tone),
        span(
            VALUE_AT,
            value,
            if recording { Tone::Now } else { Tone::Value },
        ),
        span(WHEN_AT, hint, Tone::Dim),
    ]
}

fn show_hud(s: &mut State) {
    let p = profile::status();
    let list = &*HUD_ROWS;
    let at = s.menu.cursor[TAB_HUD].min(list.len() - 1);
    let top = s.menu.top[TAB_HUD];
    let mask = perf::items();
    let mut rows = vec![title_row(TAB_HUD)];
    rows.push(row(
        Band::Plain,
        vec![
            span(1, vint_core::i18n::text("menu.hud.about_page"), Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = Vec::new();
        match item {
            HudRow::Record | HudRow::Mark => spans = profile_row(item, &p, label_tone),
            HudRow::Mode => {
                spans.push(span(
                    LABEL_AT,
                    vint_core::i18n::text("menu.hud.mode.label"),
                    label_tone,
                ));
                let now = perf::state();
                let value = match s.menu.edit.filter(|_| selected) {
                    Some(e) => format!(
                        "< {} >",
                        vint_core::i18n::text(HUD_MODES[e % HUD_MODES.len()].1)
                    ),
                    None => HUD_MODES
                        .iter()
                        .find(|&&(m, _)| m == now)
                        .map_or_else(String::new, |&(_, key)| {
                            vint_core::i18n::text(key).to_owned()
                        }),
                };
                spans.push(span(VALUE_AT, value, Tone::Value));
                spans.push(span(
                    WHEN_AT,
                    vint_core::i18n::text("menu.when.now"),
                    Tone::Now,
                ));
            }
            HudRow::Item(i) => {
                let (_, bit, full_only) = perf::ITEMS[i];
                let shown = mask & bit != 0;
                spans.push(span(LABEL_AT, hud_item_text(i, "label"), label_tone));
                spans.push(span(
                    VALUE_AT,
                    on_off(shown),
                    if shown { Tone::Value } else { Tone::Dim },
                ));
                let (where_key, tone) = if full_only {
                    ("menu.hud.where.full", Tone::Later)
                } else {
                    ("menu.hud.where.both", Tone::Now)
                };
                spans.push(span(WHEN_AT, vint_core::i18n::text(where_key), tone));
            }
            HudRow::ShowAll => {
                spans.push(span(
                    LABEL_AT,
                    vint_core::i18n::text("menu.hud.show_all.label"),
                    label_tone,
                ));
                let all = mask == perf::ALL_ITEMS;
                spans.push(span(
                    VALUE_AT,
                    vint_core::i18n::text("menu.hud.show_all.value"),
                    if all { Tone::Dim } else { Tone::Value },
                ));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let selected = list[at];
    let about_text = match selected {
        HudRow::Record => vint_core::i18n::text("profile.about"),
        HudRow::Mark => vint_core::i18n::text("profile.mark_about"),
        HudRow::Mode => vint_core::i18n::text("menu.hud.mode.about"),
        HudRow::Item(i) => hud_item_text(i, "about"),
        HudRow::ShowAll => vint_core::i18n::text("menu.hud.show_all.about"),
    };
    let mut about = wrap(about_text, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let effect_text = match selected {
        HudRow::Record | HudRow::Mark => vint_core::i18n::text("profile.effect"),
        HudRow::Mode => vint_core::i18n::text("menu.hud.mode.effect"),
        _ => vint_core::i18n::text("menu.hud.effect"),
    };
    let mut effect = wrap(effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Now)]));
    }
    let status = s.menu.note.clone().unwrap_or_else(|| {
        if matches!(selected, HudRow::Record | HudRow::Mark) {
            if p.phase == Phase::Failed {
                return vint_core::i18n::text("profile.failed").into();
            }
            let lost = if p.lost > 0 {
                format!("  (-{})", p.lost)
            } else {
                String::new()
            };
            return format!("logs\\profiles\\{}{lost}", p.file);
        }
        vint_core::i18n::format(
            "menu.hud.file",
            &[&s.path.with_file_name("hud.ini").display()],
        )
    });
    rows.push(status_row(status));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        vint_core::i18n::text("menu.hints.edit")
    } else {
        vint_core::i18n::text("menu.hud.hints")
    };
    rows.push(hint_row(hints));
    s.menu.profile = Some((p, Instant::now() + Duration::from_millis(250)));
    overlay::show_settings(
        s.menu.page,
        padcfg::playstation_names(),
        Panel {
            columns: COLUMNS,
            rows,
        },
    );
}

/// F10 > Pad: waiting for a button on the pad for [`PadBind::target`].
#[derive(Clone, Copy, Debug)]
struct PadBind {
    target: usize,
    /// Wait for what chose the row (A on the pad) to be let go first.
    wait_release: bool,
    since: Instant,
}

/// How long a bind waits for a press.
const PAD_BIND_WAIT: Duration = Duration::from_secs(8);

/// Rows of the `Pad` tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PadRow {
    Info,
    Layout,
    Vibration,
    TestVibration,
    DeadZone,
    Bind(usize),
    Reset,
}

static PAD_ROWS: LazyLock<Vec<PadRow>> = LazyLock::new(|| {
    let mut rows = vec![
        PadRow::Info,
        PadRow::Layout,
        PadRow::Vibration,
        PadRow::TestVibration,
        PadRow::DeadZone,
    ];
    rows.extend((0..padcfg::BUTTONS.len()).map(PadRow::Bind));
    rows.push(PadRow::Reset);
    rows
});

const PAD_LAYOUT_KEYS: [&str; 3] = [
    "menu.pad.layout.auto",
    "menu.pad.layout.xbox",
    "menu.pad.layout.playstation",
];

/// The choices a row picks from (0 for a row that has none).
fn pad_choices(row: PadRow) -> usize {
    match row {
        PadRow::Layout => padcfg::LAYOUTS.len(),
        PadRow::Vibration => padcfg::VIBRATIONS.len(),
        PadRow::DeadZone => padcfg::DEAD_ZONES.len(),
        _ => 0,
    }
}

/// A row's choice `i` as the menu shows it.
fn pad_choice_text(row: PadRow, i: usize) -> String {
    match row {
        PadRow::Layout => {
            vint_core::i18n::text(PAD_LAYOUT_KEYS[i % PAD_LAYOUT_KEYS.len()]).to_owned()
        }
        PadRow::Vibration => format!("{}%", padcfg::VIBRATIONS[i % padcfg::VIBRATIONS.len()]),
        PadRow::DeadZone => match padcfg::DEAD_ZONES[i % padcfg::DEAD_ZONES.len()] {
            0 => vint_core::i18n::text("menu.choice.off").to_owned(),
            v => format!("{v}%"),
        },
        _ => String::new(),
    }
}

/// The row's choice in use now.
fn pad_choice_now(row: PadRow) -> usize {
    match row {
        PadRow::Layout => padcfg::layout(),
        PadRow::Vibration => padcfg::VIBRATIONS
            .iter()
            .position(|&v| v == padcfg::vibration())
            .unwrap_or(4),
        PadRow::DeadZone => padcfg::DEAD_ZONES
            .iter()
            .position(|&v| v == padcfg::dead_zone())
            .unwrap_or(0),
        _ => 0,
    }
}

/// The note after a Pad change: what changed, and where it was kept.
fn pad_note(name: &str, value: &str) -> String {
    save_note(name, value, padcfg::save())
}

fn pad_label(row: PadRow) -> String {
    let t = |k: &str| vint_core::i18n::text(k).to_owned();
    match row {
        PadRow::Info => t("menu.pad.info.label"),
        PadRow::Layout => t("menu.pad.layout.label"),
        PadRow::Vibration => t("menu.pad.vibration.label"),
        PadRow::TestVibration => t("menu.pad.test.label"),
        PadRow::DeadZone => t("menu.pad.dead_zone.label"),
        PadRow::Bind(i) => vint_core::i18n::format("menu.pad.bind.label", &[&padcfg::name(i)]),
        PadRow::Reset => t("menu.pad.reset.label"),
    }
}

fn act_on_pad(s: &mut State, act: u32) {
    let rows = &*PAD_ROWS;
    let at = s.menu.cursor[TAB_PAD].min(rows.len() - 1);
    let cur = rows[at];
    match navigate(s, act, rows.len(), pad_choices(cur)) {
        Some(Confirm::Choice(i)) => {
            match cur {
                PadRow::Layout => padcfg::set_layout(i),
                PadRow::Vibration => padcfg::set_vibration(padcfg::VIBRATIONS[i]),
                PadRow::DeadZone => padcfg::set_dead_zone(padcfg::DEAD_ZONES[i]),
                _ => {}
            }
            s.menu.note = Some(pad_note(&pad_label(cur), &pad_choice_text(cur, i)));
            println!(
                "settings       menu: pad {cur:?} -> {}",
                pad_choice_text(cur, i)
            );
        }
        Some(Confirm::Row) => match cur {
            PadRow::Info => {}
            PadRow::Layout | PadRow::Vibration | PadRow::DeadZone => {
                s.menu.edit = Some(pad_choice_now(cur))
            }
            PadRow::TestVibration => {
                crate::modules::gameinput::test_rumble();
                s.menu.note = Some(vint_core::i18n::format(
                    "menu.pad.test.note",
                    &[&padcfg::vibration()],
                ));
            }
            PadRow::Bind(i) => {
                s.menu.pad_bind = Some(PadBind {
                    target: i,
                    wait_release: true,
                    since: Instant::now(),
                });
            }
            PadRow::Reset => {
                padcfg::reset();
                s.menu.note = Some(pad_note(
                    &pad_label(cur),
                    vint_core::i18n::text("menu.pad.reset.done"),
                ));
                println!("settings       menu: pad back to its defaults");
            }
        },
        None => {}
    }
}

fn show_pad(s: &State) {
    let list = &*PAD_ROWS;
    let at = s.menu.cursor[TAB_PAD].min(list.len() - 1);
    let top = s.menu.top[TAB_PAD];
    let mut rows = vec![title_row(TAB_PAD)];
    rows.push(row(
        Band::Plain,
        vec![
            span(1, vint_core::i18n::text("menu.pad.about_page"), Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    let info = padcfg::info();
    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, pad_label(item), label_tone)];
        match item {
            PadRow::Info => {
                let low =
                    info.percent.is_some_and(|p| p <= 20) && info.power == padcfg::Power::Battery;
                spans.push(span(
                    VALUE_AT,
                    padcfg::describe(&info),
                    if low { Tone::Later } else { Tone::Value },
                ));
            }
            PadRow::Layout | PadRow::Vibration | PadRow::DeadZone => {
                let value = match s.menu.edit.filter(|_| selected) {
                    Some(e) => format!("< {} >", pad_choice_text(item, e)),
                    None => pad_choice_text(item, pad_choice_now(item)),
                };
                spans.push(span(VALUE_AT, value, Tone::Value));
                spans.push(span(
                    WHEN_AT,
                    vint_core::i18n::text("menu.when.now"),
                    Tone::Now,
                ));
            }
            PadRow::TestVibration | PadRow::Reset => {
                spans.push(span(
                    VALUE_AT,
                    vint_core::i18n::text("menu.hud.show_all.value"),
                    Tone::Value,
                ));
            }
            PadRow::Bind(i) => {
                let (value, tone) = match s.menu.pad_bind {
                    Some(pb) if pb.target == i => (
                        vint_core::i18n::text("menu.pad.bind.waiting").to_owned(),
                        Tone::Later,
                    ),
                    _ => {
                        let source = padcfg::bound(i);
                        (
                            padcfg::name(source).to_owned(),
                            if source == i { Tone::Dim } else { Tone::Value },
                        )
                    }
                };
                spans.push(span(VALUE_AT, value, tone));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let about_text = match list[at] {
        PadRow::Info => vint_core::i18n::text("menu.pad.info.about"),
        PadRow::Layout => vint_core::i18n::text("menu.pad.layout.about"),
        PadRow::Vibration => vint_core::i18n::text("menu.pad.vibration.about"),
        PadRow::TestVibration => vint_core::i18n::text("menu.pad.test.about"),
        PadRow::DeadZone => vint_core::i18n::text("menu.pad.dead_zone.about"),
        PadRow::Bind(_) => vint_core::i18n::text("menu.pad.bind.about"),
        PadRow::Reset => vint_core::i18n::text("menu.pad.reset.about"),
    };
    let about_text = pad_hints(about_text, padcfg::playstation_names());
    let mut about = wrap(&about_text, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let mut effect = wrap(
        vint_core::i18n::text("menu.pad.effect"),
        (COLUMNS - 2) as usize,
    );
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Now)]));
    }
    let status = s.menu.note.clone().unwrap_or_default();
    rows.push(status_row(status));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        vint_core::i18n::text("menu.hints.edit")
    } else if s.menu.pad_bind.is_some() {
        if padcfg::playstation_names() {
            "Press a button   Create + Options / Esc cancel"
        } else {
            "Press a button   View + Menu / Esc cancel"
        }
    } else {
        vint_core::i18n::text("menu.pad.hints")
    };
    rows.push(hint_row(hints));
    overlay::show_settings(
        s.menu.page,
        padcfg::playstation_names(),
        Panel {
            columns: COLUMNS,
            rows,
        },
    );
}

#[cfg(test)]
mod picture_tests {
    use super::*;
    use crate::settings::{Opt, SETTINGS, parse};

    #[test]
    fn playstation_hints_preserve_localized_keyboard_shortcuts() {
        let text = "A/Entrée modifier   B/Échap fermer";
        assert_eq!(pad_hints(text, true), "X/Entrée modifier   O/Échap fermer");
        assert_eq!(pad_hints(text, false), text);
    }

    #[test]
    fn status_paths_fit_the_overlay_in_display_columns() {
        let exact = "文".repeat(usize::from(COLUMNS - 2) / 2);
        assert_eq!(status_row(exact.clone()).spans[0].text, exact);
        let row = status_row(format!("{exact}{exact}/hud.ini"));
        let text = &row.spans[0].text;
        assert!(text.starts_with("...") && text.ends_with("/hud.ini"));
        assert!(vint_core::i18n::display_width(text) <= usize::from(COLUMNS - 2));
    }

    fn menu() -> State {
        let path = std::env::temp_dir().join(format!(
            "vint-picture-{}-{}.ini",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        State {
            path,
            file: file::File::parse("[picture]\n; keep existing choices\nfsr_version = 4.1\n"),
            opts: SETTINGS
                .iter()
                .map(|def| Opt {
                    def,
                    wanted: None,
                    running: None,
                    queued: None,
                    title: None,
                    env: None,
                })
                .collect(),
            menu: Menu::default(),
            manager: None,
            live: false,
            applied: false,
        }
    }

    #[test]
    fn picture_handoff_routes_gameplay_until_the_next_stick_click() {
        let mut s = menu();
        let list = on_page(&s, TAB_PICTURE);
        let at = list
            .iter()
            .position(|&i| s.opts[i].def.target == Target::Exposure)
            .unwrap();
        s.menu.cursor[0] = at;
        keep_cursor_in_view(&mut s);
        *state() = Some(s);
        assert!(input(TOGGLE, true));
        assert!(input(CONFIRM, true));
        assert!(input(HANDOFF, true));
        assert!(!is_open());
        assert!(!input(CONFIRM | BACK | RIGHT, true));
        assert!(input(HANDOFF | RIGHT, true));
        assert!(is_open());
        assert!(input(RIGHT, true));
        assert_eq!(state().as_ref().unwrap().menu.edit, Some(0));
        assert!(input(BACK, true));
        assert_eq!(state().as_ref().unwrap().menu.cursor[0], at);
        assert!(input(TOGGLE, true));
        *state() = None;
    }

    #[test]
    fn picture_preview_is_reversible_and_failed_apply_is_retryable() {
        let mut s = menu();
        let list = on_page(&s, TAB_PICTURE);
        let at = list
            .iter()
            .position(|&i| s.opts[i].def.target == Target::Exposure)
            .unwrap();
        s.menu.cursor[0] = at;
        let o = list[at];
        act_on(&mut s, CONFIRM);
        assert!(picture_action(&mut s, RIGHT));
        assert_eq!(vint_gpu::planes::exposure_ev(), 0.25);
        assert!(!s.path.exists());
        picture_action(&mut s, BACK);
        assert_eq!(vint_gpu::planes::exposure_ev(), 0.);
        assert_eq!(s.menu.edit, Some(0));
        picture_action(&mut s, RIGHT);
        let path = s.path.clone();
        s.path = path.join("missing").join("file.ini");
        std::fs::write(&path, "sentinel").unwrap();
        picture_action(&mut s, CONFIRM);
        assert_eq!(s.opts[o].wanted, None);
        assert!(s.menu.note.as_deref().unwrap().contains("failed"));
        s.path = path;
        picture_action(&mut s, CONFIRM);
        assert_eq!(s.opts[o].wanted, Some(7));
        assert_eq!(s.menu.edit, Some(8));
        assert!(std::fs::read_to_string(&s.path).unwrap().contains("+0.25"));
        picture_action(&mut s, RIGHT);
        discard_preview(&s);
        assert_eq!(vint_gpu::planes::exposure_ev(), 0.25);
        vint_gpu::planes::ask_exposure(0.);
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn hdr_rows_preview_cancel_and_save_on_picture() {
        let mut s = menu();
        let list = on_page(&s, TAB_PICTURE);
        for (key, value) in [
            ("hdr_mode", "off"), ("hdr_tonemap", "psychov"),
            ("hdr_peak", "600"), ("hdr_game_white", "203"), ("hdr_ui_white", "120"),
        ] {
            let at = list.iter().position(|&i| s.opts[i].def.key == key).unwrap();
            s.menu.cursor[TAB_PICTURE] = at;
            let o = list[at];
            let opt = &s.opts[o];
            assert!(previewable(opt));
            assert_eq!(opt.when(false), When::Now);
            let i = opt.def.choices.iter().position(|c| c.text == value).unwrap();
            let original = vint_gpu::hdr::paper_white();
            s.menu.edit = Some(i);
            assert!(picture_action(&mut s, RIGHT));
            if key == "hdr_ui_white" {
                assert_eq!(vint_gpu::hdr::paper_white(), 120.);
            }
            assert!(picture_action(&mut s, BACK));
            assert_eq!(vint_gpu::hdr::paper_white(), original);
            assert_eq!(s.opts[o].wanted, None);
            s.menu.edit = Some(i + 1);
            assert!(picture_action(&mut s, CONFIRM));
            assert_eq!(s.opts[o].running, Some(i));
            assert!(std::fs::read_to_string(&s.path).unwrap().contains(&format!("{key} = {value}")));
            super::super::ours(s.opts[o].def, None);
        }
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn combined_fsr_only_defers_upscaler_changes() {
        let state = menu();
        for (key, guarded) in [
            ("upscaler_mode", true),
            ("fsr_version", true),
            ("frame_gen", false),
            ("frame_pacing", false),
            ("ray_regeneration", false),
            ("dof", false),
        ] {
            let opt = state.opts.iter().find(|o| o.def.key == key).unwrap();
            let when = opt.when_with_grid(true, true, true);
            if guarded {
                assert!(matches!(when, When::Start(_)), "{key}");
                assert_eq!(opt.when_with_grid(true, true, false), When::Reset);
            } else {
                assert_eq!(when, When::Now, "{key}");
            }
        }
    }

    #[test]
    fn only_one_picture_preset_controls_render_size() {
        let state = menu();
        let rows = on_page(&state, TAB_PICTURE);
        let labels: Vec<_> = rows.iter().map(|&i| state.opts[i].def.key).collect();
        assert!(!labels.contains(&"scaling_mode"));
        assert!(labels.contains(&"resolution"));
        let mut presets = rows
            .iter()
            .map(|&i| state.opts[i].def)
            .filter(|s| s.key == "upscaler_mode");
        let preset = presets.next().unwrap();
        assert!(presets.next().is_none());
        assert_eq!(preset.env, None);
        assert_eq!(preset.choices.len(), 5);
        let expected = [
            ("native", 1.0),
            ("quality", 1.5),
            ("balanced", 1.7),
            ("performance", 2.0),
            ("ultra performance", 3.0),
        ];
        for (i, (name, factor)) in expected.into_iter().enumerate() {
            assert_eq!(parse(preset, name), Some(Some(i)));
            assert_eq!(preset.choices[i].value, 1.0 / factor);
        }
        assert_eq!(parse(preset, "default"), Some(None));
        for unsupported in ["0.75", "0.5", "3/4", "ultra quality"] {
            assert_eq!(parse(preset, unsupported), None);
        }
    }

    #[test]
    fn selected_picture_status_tracks_late_context_changes() {
        let mut state = menu();
        let rows = on_page(&state, TAB_PICTURE);
        for key in [
            "upscaler_mode",
            "fsr_version",
            "frame_gen",
            "frame_pacing",
            "ray_regeneration",
            "dof",
            "temporal_aa",
        ] {
            let index = rows
                .iter()
                .position(|&i| state.opts[i].def.key == key)
                .unwrap();
            state.menu.cursor[TAB_PICTURE] = index;
            keep_cursor_in_view(&mut state);
            show(&mut state);
            let (target, _, _) = state.menu.watch.as_ref().expect("live status refresh");
            assert_eq!(*target, state.opts[rows[index]].def.target);
        }
        state.menu.cursor[TAB_PICTURE] = 0;
        keep_cursor_in_view(&mut state);
        show(&mut state);
        assert!(state.menu.watch.is_none());
        overlay::hide();
    }

    #[test]
    fn frame_rate_accepts_custom_display_rates_and_keeps_shortcuts() {
        let mut state = menu();
        let rows = on_page(&state, TAB_PICTURE);
        let row = rows
            .iter()
            .position(|&i| state.opts[i].def.key == "frame_rate")
            .unwrap();
        let line = &state.opts[rows[row]];
        for rate in [0, 1, 39, 60, 117, 144, 999, 1000] {
            assert_eq!(parse(line.def, &rate.to_string()), Some(Some(rate)));
            assert_eq!(line.text(Some(rate)), rate.to_string());
        }
        for bad in ["-1", "60.5", "1001"] {
            assert_eq!(parse(line.def, bad), None);
        }
        state.menu.page = TAB_PICTURE;
        state.menu.cursor[TAB_PICTURE] = row;
        state.menu.edit = Some(index(Some(117)));
        for (button, rate) in [(RIGHT, 120), (DOWN, 121), (LEFT, 120), (UP, 119)] {
            act_on(&mut state, button);
            assert_eq!(state.menu.edit, Some(index(Some(rate))));
        }
    }

    #[test]
    fn frame_generation_choices_share_the_launcher_tokens() {
        let state = menu();
        let line = state
            .opts
            .iter()
            .find(|o| o.def.key == "frame_gen")
            .unwrap();
        for (token, code, shown) in [
            ("fsr 2x", 4, "FSR 2x (Auto)"),
            ("fsr 4 2x", 3, "FSR 4 2x"),
            ("fsr 3.1 2x", 2, "FSR 3.1 2x"),
            ("xess 2x", 1, "XeSS 2x"),
        ] {
            let pick = parse(line.def, token).unwrap().unwrap();
            assert_eq!(line.def.choices[pick].value, f64::from(code));
            assert_eq!(line.display_text(Some(pick)), shown);
            assert_eq!(parse(line.def, &code.to_string()), Some(Some(pick)));
        }
        assert_eq!(parse(line.def, "default"), Some(None));
        assert_eq!(parse(line.def, "fsr 4.1 2x"), None);
    }

    #[test]
    fn play_profile_actions_are_first_and_do_not_edit_hud_settings() {
        assert_eq!(
            &HUD_ROWS[..3],
            &[HudRow::Record, HudRow::Mark, HudRow::Mode]
        );
        let mut s = menu();
        s.menu.page = TAB_HUD;
        let mode = (perf::state(), perf::items());
        act_on_hud(&mut s, DOWN);
        act_on_hud(&mut s, CONFIRM);
        assert!(s.menu.note.is_some());
        assert!(s.menu.edit.is_none());
        assert_eq!((perf::state(), perf::items()), mode);
        assert!(!s.path.exists());
        act_on_hud(&mut s, DOWN);
        act_on_hud(&mut s, CONFIRM);
        assert!(s.menu.edit.is_some());
        act_on_hud(&mut s, BACK);
        assert!(s.menu.edit.is_none());
    }

    #[test]
    #[ignore = "sets process language, run alone with one test thread"]
    fn play_profile_languages_fit_the_overlay() {
        use vint_core::i18n::{display_width, languages, set_language, text};
        for (tag, _) in languages() {
            set_language(Some(tag));
            for phase in [
                Phase::Ready,
                Phase::Starting,
                Phase::Recording,
                Phase::Saving,
                Phase::Saved,
                Phase::Limit,
                Phase::Failed,
            ] {
                let p = profile::Status {
                    phase,
                    seconds: 360000,
                    marks: 123,
                    ..Default::default()
                };
                for item in [HudRow::Record, HudRow::Mark] {
                    let row = profile_row(item, &p, Tone::Heading);
                    for (span, end) in row.iter().zip([VALUE_AT, WHEN_AT, COLUMNS]) {
                        assert!(
                            display_width(&span.text) < usize::from(end - span.column),
                            "{tag} {span:?}"
                        );
                    }
                }
            }
            for key in ["profile.about", "profile.mark_about", "profile.effect"] {
                assert!(
                    wrap(text(key), usize::from(COLUMNS - 2)).len() <= 2,
                    "{tag} {key}"
                );
            }
            assert!(
                display_width(text("profile.failed")) <= usize::from(COLUMNS - 2),
                "{tag}"
            );
        }
        set_language(None);
    }

    #[test]
    #[ignore = "sets process language, run alone with one test thread"]
    fn picture_menu_languages_fit_the_overlay() {
        use vint_core::i18n::{display_width, languages, set_language};
        let s = menu();
        for (tag, _) in languages() {
            set_language(Some(tag));
            for page in 0..PAGE_COUNT {
                let row = title_row(page);
                for col in &row.spans {
                    assert!(
                        col.column as usize + display_width(&col.text) <= COLUMNS as usize,
                        "{tag} {page} {col:?}"
                    );
                }
            }
            for opt in &s.opts {
                if !matches!(
                    opt.def.key,
                    "ray_regeneration"
                        | "rain_fix"
                        | "frame_gen"
                        | "frame_pacing"
                        | "fg_reserve"
                        | "hdr_mode" | "hdr_tonemap" | "hdr_peak" | "hdr_game_white" | "hdr_ui_white"
                        | "frame_rate"
                        | "fsr_version"
                        | "upscaler_mode"
                        | "dof"
                        | "vignette"
                        | "motion_blur"
                        | "temporal_aa"
                        | "heat_haze"
                ) {
                    continue;
                }
                let key = opt.def.key;
                let label = setting_label(opt.def);
                let about = wrap(setting_about(opt.def), usize::from(COLUMNS - 2));
                assert!(
                    display_width(label) < usize::from(VALUE_AT - LABEL_AT),
                    "{tag} {label}"
                );
                assert!(about.len() <= ABOUT_ROWS, "{tag} {key} {about:?}");
                for i in 0..=opt.def.choices.len() {
                    let edit = edit_value(opt, i);
                    let normal = opt.display_text(pick(i));
                    assert!(
                        display_width(&edit) < usize::from(WHEN_AT - VALUE_AT),
                        "{tag} {key} {edit}"
                    );
                    assert!(
                        display_width(&normal) < usize::from(WHEN_AT - VALUE_AT),
                        "{tag} {key} {normal}"
                    );
                }
                let status = crate::settings::ours_status(opt.def.target);
                assert!(
                    display_width(&status) <= usize::from(COLUMNS - 2),
                    "{tag} {status}"
                );
            }
        }
        set_language(None);
    }

    #[test]
    fn fsr_reserve_is_live_only_on_the_experiments_tab() {
        let mut s = menu();
        s.menu.page = TAB_EXPERIMENTS;
        let rows = on_page(&s, TAB_EXPERIMENTS);
        assert_eq!(rows.len(), 1);
        let i = rows[0];
        let def = s.opts[i].def;
        assert_eq!(def.key, "fg_reserve");
        assert!(!on_page(&s, TAB_PICTURE).contains(&i));
        assert_eq!(def.env, None);
        assert_eq!(s.opts[i].when(false), When::Now);
        for action in [CONFIRM, RIGHT, BACK] {
            act_on(&mut s, action);
        }
        assert_eq!(s.opts[i].wanted, None);
        for (value, choice) in [("off", Some(0)), ("on", Some(1)), ("default", None)] {
            for action in [CONFIRM, RIGHT, CONFIRM] {
                act_on(&mut s, action);
            }
            assert_eq!(s.opts[i].running, choice);
            assert_eq!(s.opts[i].queued, None);
            let text = std::fs::read_to_string(&s.path).unwrap();
            assert!(text.contains("[experiments]"));
            assert!(text.contains("fsr_version = 4.1"));
            assert!(text.contains(&format!("fg_reserve = {value}")));
            assert_eq!(parse(def, value), Some(choice));
        }
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn live_picture_choices_can_be_cancelled_applied_and_reset_without_a_title_hook() {
        let mut s = menu();
        let rows = on_page(&s, TAB_PICTURE);
        for key in [
            "frame_pacing",
            "ray_regeneration",
            "rain_fix",
            "dof",
            "vignette",
            "temporal_aa",
            "heat_haze",
        ] {
            let pos = rows
                .iter()
                .position(|&i| s.opts[i].def.key == key)
                .unwrap_or_else(|| panic!("{key} missing in Picture"));
            s.menu.cursor[TAB_PICTURE] = pos;
            let i = rows[pos];
            let def = s.opts[i].def;
            assert!(!def.target.in_block());
            assert_eq!(def.env, None, "launcher must not lock {key}");
            assert_eq!(s.opts[i].when(false), When::Now);
            assert_eq!(parse(def, "bogus"), None);
            for action in [CONFIRM, RIGHT, BACK] {
                act_on(&mut s, action);
            }
            assert_eq!(s.opts[i].wanted, None);
            assert!(!s.file.entries().any(|e| e.key == key));
            let [first, second] = if key == "frame_pacing" {
                ["immediate", "smooth"]
            } else {
                ["off", "on"]
            };
            for (value, expected) in [(first, Some(0)), (second, Some(1)), ("default", None)] {
                for action in [CONFIRM, RIGHT, CONFIRM] {
                    act_on(&mut s, action);
                }
                assert_eq!(s.opts[i].wanted, expected);
                assert_eq!(s.opts[i].running, expected);
                assert_eq!(s.opts[i].queued, None);
                let text = std::fs::read_to_string(&s.path).unwrap();
                assert!(text.contains("; keep existing choices"));
                assert!(text.contains("fsr_version = 4.1"));
                let saved = file::File::parse(&text);
                let entries: Vec<_> = saved.entries().filter(|e| e.key == key).collect();
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].value, value);
                assert_eq!(parse(def, entries[0].value), Some(expected));
            }
        }
        std::fs::remove_file(s.path).unwrap();
    }

    #[test]
    fn transient_taa_reset_never_changes_the_saved_choice() {
        let mut s = menu();
        s.live = true;
        let i = s.opts.iter().position(|o| o.def.key == "taa").unwrap();
        assert!(!on_page(&s, TAB_PICTURE).contains(&i));
        for (wanted, temporary) in [(None, 0), (Some(0), 1), (Some(1), 2), (Some(2), 0)] {
            s.opts[i].wanted = wanted;
            s.opts[i].running = wanted;
            let text = s.file.text();
            assert!(queue_reset(&mut s, true));
            assert_eq!(s.opts[i].wanted, wanted);
            assert_eq!(s.opts[i].queued.take(), Some(Some(temporary)));
            s.opts[i].running = Some(temporary);
            assert!(queue_reset(&mut s, false));
            assert_eq!(s.opts[i].queued.take(), Some(wanted));
            assert_eq!(s.file.text(), text);
            assert!(!s.path.exists());
        }
        QUEUED.store(false, std::sync::atomic::Ordering::Release);
    }

    #[test]
    fn motion_blur_and_its_controls_preserve_adjacent_fields() {
        use crate::settings::{BLOCK_SIZE, get, put};
        let s = menu();
        let rows = on_page(&s, TAB_PICTURE);
        let mut block = [0xabu8; BLOCK_SIZE];
        let mut expected = block;
        for (key, when, offset, value) in [
            ("motion_blur", When::Reset, 0x56c, 1.0),
            ("motion_blur_limit", When::Now, 0x570, 16.0),
            ("motion_blur_scale", When::Now, 0x574, 0.75),
        ] {
            let &i = rows.iter().find(|&&i| s.opts[i].def.key == key).unwrap();
            let o = &s.opts[i];
            assert_eq!(o.when(true), when);
            assert!(matches!(o.when(false), When::Start(_)));
            if key == "motion_blur" {
                expected[offset] = 1;
            } else {
                expected[offset..offset + 4].copy_from_slice(&(value as f32).to_le_bytes());
            }
            // SAFETY: a private settings block with the title's full size.
            unsafe {
                put(block.as_mut_ptr(), o.def.target, value);
                assert_eq!(get(block.as_ptr(), o.def.target), Some(value));
            }
            assert_eq!(block, expected);
        }
    }
}
