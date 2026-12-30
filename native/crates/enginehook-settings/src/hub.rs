// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The one shared settings state, reached from four threads:
//!
//! - the title client's message thread: [`key`] for every key down;
//!   [`pointer`] and its neighbours for the mouse, [`pad`] from the input poll,
//!   while the menu is open;
//! - the present thread: [`visible`] (one atomic load per present) and, only
//!   while something shows, [`counter`], [`opening`] and [`revision`];
//! - the menu's worker: [`scene`], when the revision changed;
//! - the title's settings-update thread (seam `policy/title-settings`):
//!   [`title_request_waiting`] (one atomic load per update) and, only then
//!   or while the Graphics tab shows, [`take_title_request`],
//!   [`note_title_own`], [`title_request_held`] and [`publish_title_levels`];
//! - the title's render thread (seam `upscale/choice`): [`upscaler_waiting`]
//!   (one atomic load per frame) and, only then, [`take_upscaler_choice`],
//!   [`upscaler_held`], [`upscaler_refused`] and [`upscaler_taken`].
//!
//! The lock is taken only on a key, while something shows, or while a title
//! request waits; a closed menu with the overlay off costs two relaxed loads
//! per frame.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::time::Instant;

use enginehook_text::m;

use crate::file::{self, FileError, Unknown};
use crate::first_start::Found;
use crate::input::{self, Key};
use crate::knobs::{self, KNOB_COUNT, KNOBS, Store, TitleRequest};
use crate::menu::{Effect, Menu};
use crate::model::{Field, FpsCap, FramePacing, Language, PerfOverlay, PresentMode, Settings};
use crate::upscaling::Live;

pub mod title_menu;
mod pointer;
pub use pointer::{opening, pad, pointer, press, release, revision, scene, wheel};

/// Menu open or performance overlay on.
static VISIBLE: AtomicBool = AtomicBool::new(false);
/// The detailed performance panel is on: the backend draws it.
static PANEL: AtomicBool = AtomicBool::new(false);
/// What the counter is, for the worker that draws it: the level in the low
/// byte ([`PerfOverlay::ALL`]), then the corner, size and backing opacity.
static COUNTER: AtomicU32 = AtomicU32::new(80 << 24);
/// The menu shows the title's settings: the update reads the live levels.
static WANTS_LEVELS: AtomicBool = AtomicBool::new(false);
/// The menu is open: every polled key belongs to the menu.
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
/// The present mode is v-sync (one relaxed load per present).
static PRESENT_VSYNC: AtomicBool = AtomicBool::new(false);
/// Index into FramePacing::ALL, independent of the cap.
static FRAME_PACING: AtomicU8 = AtomicU8::new(FramePacing::EngineHook as u8);
/// The frame cap, as [`FpsCap::word`] (one relaxed load per frame).
static FPS_CAP: AtomicU32 = AtomicU32::new(FpsCap::Uncapped.word());
/// The first person view may be used (one relaxed load per view update).
static FIRST_PERSON: AtomicBool = AtomicBool::new(false);
/// The degrees the first person view sees across, 0 the title's own (one
/// relaxed load per frame).
static FIRST_PERSON_FOV: AtomicU8 = AtomicU8::new(0);
/// The texture detail in percent of the title's own (one relaxed load per
/// frame).
static TEXTURE_DETAIL: AtomicU8 = AtomicU8::new(100);
/// A title request waits for the title's settings update.
static REQUEST_WAITING: AtomicBool = AtomicBool::new(false);
/// Another picture choice (output, upscaler) waits for the title's render thread.
static UPSCALER_WAITING: AtomicBool = AtomicBool::new(false);
/// The virtual-key code of the frame log's key; 0 without a key, and until
/// somebody takes it ([`on_frame_log_key`]).
static FRAME_LOG_KEY: AtomicU32 = AtomicU32::new(0);
static FRAME_LOG: OnceLock<fn()> = OnceLock::new();

static HUB: Mutex<Option<Hub>> = Mutex::new(None);

struct Hub {
    settings: Settings,
    /// The settings the log was last told ([`tell_changes`]).
    told: Settings,
    menu: Menu,
    path: Option<PathBuf>,
    /// The file was refused (it is not written over until the user changes
    /// something) or has a key this build does not know: the menu says so.
    status: Option<String>,
    live: Option<[u32; KNOB_COUNT]>,
    request: Option<TitleRequest>,
    /// The title's own values, read once before this run's first request
    /// reached the title (`None` until then).
    own: Option<[u32; KNOB_COUNT]>,
    /// Members this run asked the title for: given back to the title, they
    /// are asked at their [`Hub::own`] value.
    asked: [bool; KNOB_COUNT],
    /// Members this PC's graphics card cannot do, and why
    /// ([`title_unavailable`]).
    unavailable: [Option<&'static str>; KNOB_COUNT],
    /// Why a waiting request is held (the seam's gate), shown in the menu.
    held: Option<&'static str>,
    /// The file's lines this build does not know, until [`take_unknown`].
    unknown: Vec<Unknown>,
    /// What the first start had to say, on the status line for this run.
    note: Option<enginehook_text::Text>,
    /// The upscaler choice of the running title (`None` before
    /// [`upscaler_runs`]).
    upscaler: Option<Live>,
    /// The mouse and the pad in the menu.
    hands: pointer::Hands,
}

impl Hub {
    fn new(settings: Settings, path: Option<PathBuf>, status: Option<String>) -> Hub {
        Hub {
            told: settings.clone(),
            settings,
            menu: Menu::default(),
            path,
            status,
            live: None,
            request: None,
            own: None,
            asked: [false; KNOB_COUNT],
            unavailable: [None; KNOB_COUNT],
            held: None,
            unknown: Vec::new(),
            note: None,
            upscaler: None,
            hands: pointer::Hands::default(),
        }
    }

    fn publish_flags(&self) {
        let visible = self.menu.open || self.settings.perf_overlay != PerfOverlay::Off;
        VISIBLE.store(visible, Ordering::Release);
        // One atomic store once the language was read; a change redraws the menu.
        enginehook_text::set_language(self.settings.interface_language);
        // F10 owns the screen. Restore the selected HUD when the menu closes.
        let shown = if self.menu.open { PerfOverlay::Off } else { self.settings.perf_overlay };
        let level = PerfOverlay::ALL.iter().position(|level| *level == shown).unwrap_or(0) as u32;
        let (corner, size) = (self.settings.overlay_corner.index(), self.settings.counter_size.index());
        let opacity = u32::from(self.settings.overlay_opacity) << 24;
        COUNTER.store(level | u32::from(corner) << 8 | u32::from(size) << 16 | opacity, Ordering::Release);
        PANEL.store(shown.backed(), Ordering::Release);
        pointer::publish(self.menu.open);
        PRESENT_VSYNC.store(self.settings.present == PresentMode::Vsync, Ordering::Release);
        FRAME_PACING.store(self.settings.frame_pacing as u8, Ordering::Release);
        FPS_CAP.store(self.settings.fps_cap.word(), Ordering::Release);
        FIRST_PERSON.store(self.settings.first_person, Ordering::Release);
        let fov = if self.settings.first_person { self.settings.first_person_fov.degrees() } else { 0 };
        FIRST_PERSON_FOV.store(fov, Ordering::Release);
        TEXTURE_DETAIL.store(self.settings.texture_detail.percent(), Ordering::Release);
        WANTS_LEVELS.store(self.menu.open && self.menu.tab.has_groups(), Ordering::Release);
        let key = self.settings.frame_log_key.filter(|_| FRAME_LOG.get().is_some());
        FRAME_LOG_KEY.store(key.map_or(0, |number| input::vk::F1 - 1 + u32::from(number)), Ordering::Release);
    }

    fn publish_upscaler(&self) {
        UPSCALER_WAITING.store(self.upscaler.as_ref().is_some_and(Live::waits), Ordering::Release);
    }

    /// Puts title member `index` back to the title's own when the card cannot do
    /// what was chosen; answers why. Choosing the value the title ships asks
    /// nothing of the card.
    fn refuse_unavailable(&mut self, index: usize) -> Option<&'static str> {
        let why = self.unavailable[index]?;
        let knob = &KNOBS[index];
        self.settings.title[index].take_if(|choice| knob.kind.bits(*choice) != knob.own).map(|_| why)
    }

    /// Queues every title level the settings set (the title's `settings.xml`
    /// cannot hold these enum members, so they are asked again each run),
    /// and the title's own value of every member this run asked and the
    /// user gave back. Replaces a request still waiting, also by nothing: a
    /// level the user gave back to the title is never asked by an older
    /// request. Answers whether a request waits.
    fn queue_title_levels(&mut self) -> bool {
        let mut restore = [None; KNOB_COUNT];
        for (i, slot) in restore.iter_mut().enumerate() {
            if self.settings.title[i].is_some() {
                self.asked[i] = true;
            } else if self.asked[i] {
                // The shipped value first: the one read can be an earlier
                // choice of ours that the title kept in its own file.
                *slot = self.own.map(|own| crate::profiles::shipped(i).unwrap_or(own[i]));
            }
        }
        let request = TitleRequest::with_restore(&self.settings.title, &restore);
        let waiting = !request.is_empty();
        self.request = waiting.then_some(request);
        if !waiting {
            self.held = None;
        }
        REQUEST_WAITING.store(waiting, Ordering::Release);
        waiting
    }
}

fn with<R>(f: impl FnOnce(&mut Hub) -> R) -> Option<R> {
    let mut hub = HUB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    hub.as_mut().map(f)
}

/// Loads the file at `path` (a missing file is the defaults; a refused one
/// is the defaults with the reason shown in the menu) and makes the hub.
/// Returns the settings and the refusal, for the boot's own log. A second
/// call keeps the first hub.
pub fn init(path: PathBuf) -> (Settings, Option<FileError>) {
    // Only a file known to be absent: one that cannot be looked at is refused below.
    let absent = matches!(path.try_exists(), Ok(false));
    let ((mut settings, unknown), error) = match file::load_all(&path) {
        Ok(read) => (read, None),
        Err(error) => (Default::default(), Some(error)),
    };
    if absent {
        settings = Settings::before_first_start();
    }
    // The file's language is known only now: the line is in it from the start.
    enginehook_text::set_language(settings.interface_language);
    let status = (error.as_ref().map(|e| m::f10_status_file_unused(file::FILE_NAME, &e.to_string())))
        .or_else(|| unknown.first().map(|u| m::f10_status_unknown_key(file::FILE_NAME, u.line, &u.key)));
    let mut hub = HUB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if hub.is_none() {
        let mut fresh = Hub::new(settings.clone(), Some(path), status);
        fresh.unknown = unknown;
        fresh.queue_title_levels();
        fresh.publish_flags();
        *hub = Some(fresh);
    }
    (settings, error)
}

/// The lines of the file read at [`init`] that this build does not know, once,
/// for the boot's own log.
pub fn take_unknown() -> Vec<Unknown> {
    with(|hub| std::mem::take(&mut hub.unknown)).unwrap_or_default()
}

/// Whether [`first_start`] has something to decide: no settings file was there
/// at [`init`], or the launcher wrote one before the game had asked the card.
pub fn first_start_due() -> bool {
    with(|hub| hub.settings.undecided.any()).unwrap_or(false)
}

/// Decides what the first start has to ([`Settings::decide`]), once, and writes
/// it to the file. `None` when it is not due: a file with every row chosen is
/// never touched.
/// With a failed write the choice holds for this run and the next start
/// decides again.
pub fn first_start(monitor: Option<(u32, u32)>, found: Option<Found>) -> Option<(Settings, Option<FileError>)> {
    with(|hub| {
        let due = hub.settings.undecided;
        if !due.any() {
            return None;
        }
        hub.settings.decide(monitor, found);
        hub.told = hub.settings.clone();
        // Of no use to a player who chose the upscaler.
        hub.note = found.and_then(Found::note).filter(|_| due.has(Field::Upscaler));
        let error = hub.path.as_ref().and_then(|path| file::save(path, &hub.settings).err());
        hub.status = error.as_ref().map(|e| m::f10_status_not_saved(&e.to_string()));
        hub.publish_flags();
        Some((hub.settings.clone(), error))
    })
    .flatten()
}

/// No frame cap and no v-sync for this run: the benchmark's, before the seams
/// read the settings. Not written to the file, and no change by the user.
pub fn lift_frame_limits() {
    with(|hub| {
        for settings in [&mut hub.settings, &mut hub.told] {
            (settings.fps_cap, settings.present) = (FpsCap::Uncapped, PresentMode::TearingVrr);
        }
        hub.publish_flags();
    });
}

/// The settings as they are now (defaults before [`init`]).
pub fn settings() -> Settings {
    with(|hub| hub.settings.clone()).unwrap_or_default()
}

/// The language chosen ([`Language::Auto`] before [`init`]).
pub fn language() -> Language {
    with(|hub| hub.settings.language).unwrap_or(Language::Auto)
}

/// The language the title runs in: the choice, or for [`Language::Auto`]
/// the Windows display language mapped to one the title ships. The one
/// resolution both the HLE locale answer and the profile override use.
pub fn resolved_language() -> Language {
    language().resolve(crate::locale::windows_display_locale())
}

/// Whether the title's subtitles are on (the default before [`init`]).
pub fn subtitles() -> bool {
    with(|hub| hub.settings.subtitles).unwrap_or_else(|| Settings::default().subtitles)
}

/// The card cannot do title member `index` (`why` in words, `name` the
/// refusal): the row takes only the title's shipped value, and a file that
/// asked for more goes back to the title's own, saying so. Answers whether the
/// file asked. Call it before [`start_stores`] is read.
pub fn title_unavailable(index: usize, why: &'static str, name: &'static str) -> bool {
    with(|hub| {
        hub.unavailable[index] = Some(why);
        let asked = hub.refuse_unavailable(index).is_some();
        if asked {
            save(hub);
            let unsaved = hub.status.take().map_or_else(String::new, |status| format!("; {status}"));
            hub.status = Some(format!("{}{unsaved}", m::f10_status_not_applied(why, name)));
        }
        asked
    })
    .unwrap_or(false)
}

/// Why this PC's graphics card cannot do title member `index`; `None`: it can.
pub fn unavailable(index: usize) -> Option<&'static str> {
    with(|hub| hub.unavailable.get(index).copied().flatten()).flatten()
}

/// What the seam `policy/profile-override` writes for the members the title
/// reads once at its init ([`knobs::start_stores`]).
pub fn start_stores() -> Vec<Store> {
    knobs::start_stores(&settings().title, crate::profiles::shipped)
}

/// Whether the user chose v-sync: the present lane's per-present read.
#[inline]
pub fn present_vsync() -> bool {
    PRESENT_VSYNC.load(Ordering::Relaxed)
}

/// The scheduler is independent of the cap and vertical sync.
#[inline]
pub fn frame_pacing() -> FramePacing {
    FramePacing::ALL[usize::from(FRAME_PACING.load(Ordering::Relaxed))]
}

/// Nanoseconds from one frame to the next under the cap chosen now, on the
/// monitor the window is on now; `None`: no cap. The limiter's per-frame read.
#[inline]
pub fn frame_period_ns() -> Option<i64> {
    let present = if present_vsync() { PresentMode::Vsync } else { PresentMode::TearingVrr };
    FpsCap::of_word(FPS_CAP.load(Ordering::Relaxed)).period_ns(present, enginehook_contract::monitor::rate())
}

/// Whether the key of the first person view does something.
#[inline]
pub fn first_person() -> bool {
    FIRST_PERSON.load(Ordering::Relaxed)
}

/// The degrees the first person view is to see across a 16:9 picture; 0: the
/// title's own, or the view is off.
#[inline]
pub fn first_person_fov() -> u8 {
    FIRST_PERSON_FOV.load(Ordering::Relaxed)
}

/// The detail the title is to ask of every streamed texture, in percent of its
/// own; 100: nothing changes.
#[inline]
pub fn texture_detail() -> u8 {
    TEXTURE_DETAIL.load(Ordering::Relaxed)
}

/// Whether the overlay draws anything: the present's per-frame check.
#[inline]
pub fn visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// Whether the detailed performance panel shows.
#[inline]
pub fn panel() -> bool {
    PANEL.load(Ordering::Relaxed)
}

/// The counter's level, corner and size, and a number that changes with any
/// of them (one relaxed load): the present thread and the counter's worker
/// never take the hub's lock.
#[inline]
pub fn counter() -> (PerfOverlay, crate::hud::Corner, crate::hud::Size, u32) {
    let word = COUNTER.load(Ordering::Relaxed);
    let level = PerfOverlay::ALL[(word & 0xFF) as usize % PerfOverlay::ALL.len()];
    (level, crate::hud::Corner::from_index((word >> 8) as u8), crate::hud::Size::from_index((word >> 16) as u8), word)
}

/// Backing only. Accessed by the F10 and notice workers.
pub fn overlay_opacity() -> f32 {
    ((COUNTER.load(Ordering::Relaxed) >> 24) as f32 / 100.0).min(1.0)
}

/// The settings with the picture choice the title runs now, which the rows
/// may be ahead of.
pub fn running() -> Settings {
    with(|hub| {
        let mut settings = hub.settings.clone();
        if let Some(live) = &hub.upscaler {
            live.running().put(&mut settings);
        }
        settings
    })
    .unwrap_or_default()
}

fn cycle_counter(hub: &mut Hub) {
    hub.settings.perf_overlay = hub.settings.perf_overlay.next();
    hub.menu.dirty |= hub.menu.open;
    if !hub.menu.open {
        save(hub);
    }
    hub.publish_flags();
}

/// Handle physical pad edges directly. The user's frame-log virtual key
/// and the keyboard's repeat policy do not apply to controller shortcuts.
pub fn pad_shortcuts(pressed: input::PadShortcuts) {
    if pressed.counter || pressed.menu {
        with(|hub| {
            if pressed.counter {
                cycle_counter(hub);
            }
            if pressed.menu {
                hub.menu.by_pad = true;
                press_key(hub, Key::F10);
            }
        });
    }
}

/// A key down from the title client (virtual-key `code`, Shift held or
/// not, auto-repeat or not). `true`: the key is ours and the title must not
/// see it. F9 repeats are ignored (one cycle per press).
pub fn key(code: u32, shift: bool, repeat: bool) -> bool {
    if code != 0 && code == FRAME_LOG_KEY.load(Ordering::Relaxed) {
        // Outside the hub's lock: the taker asks for the settings.
        if let Some(pressed) = FRAME_LOG.get().filter(|_| !repeat) {
            pressed();
        }
        return true;
    }
    let Some(key) = input::from_vk(code, shift) else { return false };
    let answer = with(|hub| {
        if key == Key::F9 {
            if !repeat {
                cycle_counter(hub);
            }
            return true;
        }
        if key != Key::F10 && !hub.menu.open {
            return false;
        }
        if key == Key::F10 && repeat {
            return true;
        }
        hub.menu.by_pad = false;
        press_key(hub, key);
        true
    });
    answer.unwrap_or(false)
}

/// `key` in the menu, and what follows from it.
fn press_key(hub: &mut Hub, key: Key) {
    let effect = hub.menu.key(key, &mut hub.settings);
    follow(hub, effect);
}

/// What follows from a key or a click in the menu.
fn follow(hub: &mut Hub, effect: Effect) {
    match effect {
        Effect::Changed(field) if field.of_the_title() => {
            // A choice the card cannot do goes back at once, and says why.
            for index in 0..KNOB_COUNT {
                if let Some(why) = hub.refuse_unavailable(index) {
                    hub.status = Some(why.to_owned());
                }
            }
            hub.queue_title_levels();
        }
        Effect::Changed(Field::Internal | Field::Upscaler | Field::RenderScale | Field::Fsr4Model) => {
            if let Some(live) = hub.upscaler.as_mut() {
                live.change(&hub.settings, Instant::now());
            }
            hub.publish_upscaler();
        }
        Effect::Closed { dirty: true } => save(hub),
        Effect::Changed(_) | Effect::Opened | Effect::Closed { dirty: false } | Effect::None => {}
    }
    if !hub.menu.open {
        hub.live = None;
    }
    hub.publish_flags();
}

/// Whether the menu is open: keyboard and mouse are then its own.
#[inline]
pub fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

/// Whether a key the title polls (virtual-key `code`, held now) must be
/// hidden from it: F9, F10 and the frame log's key always, every key while
/// the menu is open.
#[inline]
pub fn hides_polled_key(code: u32) -> bool {
    code == input::vk::F9 || code == input::vk::F10 || (code != 0 && code == FRAME_LOG_KEY.load(Ordering::Relaxed)) || MENU_OPEN.load(Ordering::Relaxed)
}

/// Gives the frame log's key ([`Settings::frame_log_key`]) to `pressed`,
/// which is called on the message thread at each press. Until then, and
/// without a key in the settings, no key is taken for it. `false`: somebody
/// has it already.
pub fn on_frame_log_key(pressed: fn()) -> bool {
    let taken = FRAME_LOG.set(pressed).is_ok();
    with(|hub| hub.publish_flags());
    taken
}

/// Tells the log what the user changed since it was last told.
fn tell_changes(hub: &mut Hub) {
    if hub.told != hub.settings {
        tracing::info!(changed = %file::changes(&hub.told, &hub.settings), "settings: changed by the user");
        hub.told = hub.settings.clone();
    }
}

fn save(hub: &mut Hub) {
    tell_changes(hub);
    let Some(path) = hub.path.as_ref() else { return };
    hub.status = match file::save(path, &hub.settings) {
        Ok(()) => None,
        Err(error) => Some(m::f10_status_not_saved(&error.to_string())),
    };
}

/// Whether a title request waits: the update's per-call check.
#[inline]
pub fn title_request_waiting() -> bool {
    REQUEST_WAITING.load(Ordering::Relaxed)
}

/// Whether the menu wants the title's live levels.
#[inline]
pub fn wants_title_levels() -> bool {
    WANTS_LEVELS.load(Ordering::Relaxed)
}

/// Takes the waiting title request (the update thread, when the title can
/// take it). The members the title applies at its next update go first, on
/// their own; the deferred ones stay waiting for a later update (asked
/// together, the title's diff would park the live ones with them).
pub fn take_title_request() -> Option<TitleRequest> {
    with(|hub| {
        let mut request = hub.request.take()?;
        hub.held = None;
        pointer::touch();
        let live = request.take_live();
        if live.is_empty() {
            REQUEST_WAITING.store(false, Ordering::Release);
            return Some(request);
        }
        if request.is_empty() {
            REQUEST_WAITING.store(false, Ordering::Release);
        } else {
            hub.request = Some(request);
        }
        Some(live)
    })
    .flatten()
}

/// What the title answered to a request: `Ok(true)` it took a change,
/// `Ok(false)` nothing differed, `Err(name)` the seam's refusal name.
pub fn title_request_answer(answer: Result<bool, &'static str>) {
    with(|hub| {
        hub.status = match answer {
            Ok(_) => None,
            Err(name) => Some(m::f10_status_graphics_refused(name)),
        };
        pointer::touch();
    });
}

/// Whether the hub still needs the title's own values (read once, before
/// the first request is taken; the update's check, only while a request
/// waits).
pub fn wants_title_own() -> bool {
    with(|hub| hub.own.is_none()).unwrap_or(false)
}

/// The title's own values (raw, by knob index), read by the update from the
/// collection before this run's first request; later calls are ignored.
pub fn note_title_own(levels: [u32; KNOB_COUNT]) {
    with(|hub| {
        if hub.own.is_none() {
            hub.own = Some(levels);
            pointer::touch();
        }
    });
}

/// A waiting request the update could not hand over now, and why (one of
/// the seam's fixed lines; shown in the menu until a request is taken).
pub fn title_request_held(why: &'static str) {
    with(|hub| {
        if hub.held != Some(why) {
            hub.held = Some(why);
            pointer::touch();
        }
    });
}

/// The title's live values (raw, by knob index), read by the update from
/// the collection.
pub fn publish_title_levels(levels: [u32; KNOB_COUNT]) {
    with(|hub| {
        if hub.live != Some(levels) {
            hub.live = Some(levels);
            pointer::touch();
        }
    });
}

/// The boot took this run's output and upscaler choice from `settings`: from here a
/// change in the menu waits for the title's render thread.
pub fn upscaler_runs(settings: &Settings) {
    with(|hub| {
        hub.upscaler = Some(Live::new(settings));
        hub.publish_upscaler();
    });
}

/// Whether another upscaler choice waits: the render thread's check, once a
/// frame.
#[inline]
pub fn upscaler_waiting() -> bool {
    UPSCALER_WAITING.load(Ordering::Relaxed)
}

/// Takes the waiting choice once it is settled ([`crate::upscaling::SETTLE`],
/// or the menu closed). The caller answers with [`upscaler_refused`] or, when
/// the title runs it, [`upscaler_taken`].
pub fn take_upscaler_choice() -> Option<Settings> {
    with(|hub| {
        let took = hub.upscaler.as_mut()?.take(&hub.settings, hub.menu.open, Instant::now());
        hub.publish_upscaler();
        took.then(|| hub.settings.clone())
    })
    .flatten()
}

/// The waiting choice cannot be handed over now, and why (the menu's line).
pub fn upscaler_held(why: &'static str) {
    with(|hub| {
        if let Some(live) = hub.upscaler.as_mut() {
            live.note = Some(why.to_owned());
        }
        pointer::touch();
    });
}

/// The title runs the choice taken.
pub fn upscaler_taken() {
    with(|hub| {
        if let Some(live) = hub.upscaler.as_mut() {
            live.taken();
        }
        pointer::touch();
    });
}

/// The choice taken cannot run here (`why` in words, `name` the refusal): the
/// running one stays, and the rows and the file go back to it.
pub fn upscaler_refused(why: &str, name: &str) {
    with(|hub| {
        let back = (hub.upscaler.as_mut()).is_some_and(|live| live.refused(&mut hub.settings, why, name, Instant::now()));
        hub.publish_upscaler();
        pointer::touch();
        // An open menu writes the file when it closes.
        if back && !hub.menu.open {
            save(hub);
        }
    });
}

/// The menu's status line.
#[cfg(test)]
pub(crate) fn status_for_test() -> Option<String> {
    with(|hub| hub.status.clone()).flatten()
}

/// Forgets the hub, so a test can [`init`] it from a file of its own.
#[cfg(test)]
pub(crate) fn forget_for_test() {
    *HUB.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// A fresh hub for tests (not the file).
#[cfg(test)]
pub(crate) fn reset_for_test(settings: Settings) {
    let mut hub = HUB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let fresh = Hub::new(settings, None, None);
    fresh.publish_flags();
    REQUEST_WAITING.store(false, Ordering::Release);
    *hub = Some(fresh);
}

/// Puts the open menu's focus on `field`.
#[cfg(test)]
pub(crate) fn show_for_test(field: Field) {
    with(|hub| hub.menu.show_field(field));
}

#[test]
fn pad_shortcuts_use_the_live_counter_and_open_the_settings_as_a_controller() {
    let _guard = crate::tests::HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    reset_for_test(Settings { perf_overlay: PerfOverlay::Off, ..Settings::default() });
    let counter_edge = input::PadShortcuts { counter: true, menu: false };
    let menu_edge = input::PadShortcuts { counter: false, menu: true };
    pad_shortcuts(counter_edge);
    assert_eq!(counter().0, PerfOverlay::Compact);
    pad_shortcuts(menu_edge);
    assert!(menu_open());
    assert_eq!(with(|hub| hub.menu.by_pad), Some(true));
    pad_shortcuts(counter_edge);
    assert_eq!(counter().0, PerfOverlay::Off, "F10 owns the screen until closed");
    pad_shortcuts(menu_edge);
    assert!(!menu_open());
    assert_eq!(counter().0, PerfOverlay::Full);
    assert!(key(input::vk::F9, false, false));
    assert_eq!(counter().0, PerfOverlay::Off);
}
