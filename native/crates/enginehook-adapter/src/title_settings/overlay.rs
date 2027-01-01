// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The settings hub's overlay into the present: the source the backend's
//! overlay draws ([`enginehook_d3d12::overlay`]), and the settings file's
//! load at boot.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use enginehook_contract::menu_hold;
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::overlay::{self, Source, hud, menu, panel};
use enginehook_d3d12::pipeline::prepare::compile_progress;
use enginehook_d3d12::present::frame_log;
use enginehook_d3d12::upscale::model::Offer;
use enginehook_settings::first_start::Found;
use enginehook_settings::hud::{Notice, hints as hud_hints};
use enginehook_settings::menu_view::Hints;
use enginehook_settings::{file, hub};

/// VINT, 2026-12-30. Installed once before the benchmark's first frame.
/// The ordinary Play path never reads the benchmark environment.
static FLIGHT: OnceLock<String> = OnceLock::new();

pub fn flight_label(label: &str) {
    if let Some(text) = checked_label(label) {
        let _ = FLIGHT.set(text.to_owned());
        // Nobody is there to wait.
        menu_hold::turn_off();
        tracing::info!(label = text, "benchmark: persistent flight notice");
    }
}

fn checked_label(label: &str) -> Option<&str> {
    let text = label.trim();
    (!text.is_empty() && text.len() <= 48 && text.bytes().all(|b| b.is_ascii_graphic() || b == b' ')).then_some(text)
}

/// A second registration of the overlay source.
pub const SOURCE_TWICE: Refusal = Refusal::new("title-settings-overlay-source-twice");

/// Loads the settings file from the host's data folder and registers the
/// overlay's source. Until this runs F9/F10 are the title's keys and the
/// overlay draws nothing. Returns the settings the boot's other seams read.
pub fn start(data_dir: &std::path::Path) -> Result<enginehook_settings::model::Settings, Refusal> {
    let settings = load(data_dir);
    // VINT, 2026-12-30. Configure before any boot seam can request the pool.
    if settings.storage_mode == enginehook_settings::model::StorageMode::Direct {
        let (logical, physical) = enginehook_host::cpus::decode_capacity();
        enginehook_d3d12::workers::configure_direct(logical, physical)?;
    }
    if let Some(untested) = settings.untested() {
        tracing::info!("settings: graphics that were not tested: {}", untested.told());
    }
    overlay::set_source(Source {
        visible,
        hud: hud::Source { shown: notice_shown, stamp: || hub::counter().3, draw: super::hud_picture::draw },
        panel: panel::Source { shown: hub::panel, stamp: || hub::counter().3, about, folder: crate::dstorage::title_root },
        menu: menu::Source { opening: hub::opening, revision: hub::revision, draw: super::menu_picture::draw },
    })
    .map_err(|_| SOURCE_TWICE)?;
    Ok(settings)
}

/// Loads the settings file from the host's data folder into the hub (the
/// boot's load, without the overlay): what `enginehook prewarm` reads before
/// it opens the device as the boot does. The number of conversion threads is
/// handed on here, for every command that converts.
pub fn load(data_dir: &std::path::Path) -> enginehook_settings::model::Settings {
    let (settings, refused) = hub::init(data_dir.join(file::FILE_NAME));
    if let Some(why) = refused {
        tracing::warn!(%why, "settings: {} not used, defaults in use until saved from F10", file::FILE_NAME);
    }
    for line in enginehook_text::take_refused() {
        tracing::warn!(refusal = "language-file-text-refused", "settings: language file beside the program: {line}: the built-in text is shown");
    }
    for unknown in hub::take_unknown() {
        tracing::warn!(refusal = "settings-key-unknown", key = %unknown.key, line = unknown.line, "settings: {} has a key this version does not know: kept in the file, not used", file::FILE_NAME);
    }
    tracing::info!(values = %file::summary(&settings), "settings: in use");
    enginehook_d3d12::workers::choose_conversion_threads(settings.conversion_threads.map(usize::from));
    settings
}

/// Tells the settings what the card of the device the boot opened cannot do.
/// After [`first_start`] and before `boot::install`, which reads what the
/// title is given at its init.
pub fn card_limits(open: &enginehook_d3d12::device::DeviceOpen) {
    use enginehook_settings::knobs;
    if enginehook_d3d12::device::shades_at_rates(open.device()) {
        return;
    }
    let Some(index) = knobs::by_key(knobs::VARIABLE_RATE_SHADING) else { return };
    // In the language of the settings file, read before this; the log in English.
    let why = enginehook_text::t::F10_NO_SHADING_RATE;
    if hub::title_unavailable(index, why.get(), enginehook_d3d12::device::NO_SHADING_RATE) {
        tracing::warn!(refusal = enginehook_d3d12::device::NO_SHADING_RATE, "settings: {} not applied: {}", knobs::VARIABLE_RATE_SHADING, why.english());
    }
}

/// Decides a first start (no settings file, or one of the launcher's with rows
/// left open) on the device the boot opened, and writes the file; nothing when
/// every row was chosen. After [`start`] and before
/// `boot::install`, which reads the display settings. Whether the card runs
/// FSR 4 INT8 Lite is the FidelityFX DLL's own answer; a DLL that cannot be
/// asked is a named refusal, not a card without FSR 4. The user's own upscaler
/// is chosen where it makes a context. Nothing is asked for a player who chose
/// an upscaler that every card runs.
pub fn first_start(open: &enginehook_d3d12::device::DeviceOpen) -> Result<(), Refusal> {
    if !hub::first_start_due() {
        return Ok(());
    }
    let monitor = enginehook_settings::monitor::pixels();
    let found = if hub::settings().asks_the_card() { Some(ask(open, monitor)?) } else { None };
    let Some((settings, unsaved)) = hub::first_start(monitor, found) else { return Ok(()) };
    let card = match found {
        None => "the player's upscaler asks nothing of the card",
        Some(Found::Own) => "the user's own upscaler starts on this card",
        Some(found) => found.note().map_or("FSR 4 INT8 Lite runs on this card", enginehook_text::Text::english),
    };
    tracing::info!(?monitor, chosen = %settings.scaling_summary(), values = %file::summary(&settings), "settings: first start: {card}");
    if let Some(why) = unsaved {
        tracing::warn!(%why, "settings: first start not saved, the next start decides again");
    }
    Ok(())
}

/// What is behind the FSR 4 calls on this card.
fn ask(open: &enginehook_d3d12::device::DeviceOpen, monitor: Option<(u32, u32)>) -> Result<Found, Refusal> {
    let dll_dir = crate::fsr4::dll_dir(&hub::settings().fsr4_dll_dir, std::env::current_exe().ok().as_deref())?;
    Ok(match enginehook_d3d12::upscale::model::offer(&dll_dir, open.device())? {
        Offer::Shipped { lite: true } => Found::Lite,
        Offer::Shipped { lite: false } => Found::Nothing,
        Offer::Own => try_own(open, monitor)?,
    })
}

/// Stops before the preparation when the card does not run the saved FSR 4
/// model ([`crate::fsr4::stop_unless_the_model_runs`]). After [`first_start`].
pub fn saved_model(open: &enginehook_d3d12::device::DeviceOpen) -> Result<(), Refusal> {
    if let Some(choice) = crate::fsr4::of_settings(&hub::settings())? {
        crate::fsr4::stop_unless_the_model_runs(&choice, open.device());
    }
    Ok(())
}

/// Whether the user's own upscaler makes a context at the sizes a first start
/// would give it: the menu's own question ([`crate::fsr4::check`]).
fn try_own(open: &enginehook_d3d12::device::DeviceOpen, monitor: Option<(u32, u32)>) -> Result<Found, Refusal> {
    let mut settings = hub::settings();
    settings.decide(monitor, Some(Found::Own));
    let Some(choice) = crate::fsr4::of_settings(&settings)? else { return Ok(Found::OwnRefused) };
    Ok(match crate::fsr4::check(&choice, None, open.device(), settings.render_size(), settings.output_size()) {
        Ok(()) => Found::Own,
        Err(refusal) => {
            tracing::warn!(refusal = refusal.name(), "settings: first start: the user's own upscaler did not start");
            Found::OwnRefused
        }
    })
}

/// The settings' side of the performance panel (its worker, once a second),
/// for an output of this size on a monitor at this Windows scaling.
fn about(output: (u32, u32), windows: f32) -> panel::figures::About {
    use enginehook_settings::model::{PresentMode, Upscaler};
    let settings = hub::running();
    let percent = settings.render_percent();
    panel::figures::About {
        compact: settings.perf_overlay == enginehook_settings::model::PerfOverlay::Compact,
        opacity: f32::from(settings.overlay_opacity) / 100.0,
        render: settings.render_size(),
        output: settings.output_size(),
        upscaler: match settings.upscaler {
            Upscaler::Native => "Native".to_owned(),
            Upscaler::Rockstar => format!("Rockstar TAA {percent}%"),
            Upscaler::Temporal if enginehook_settings::model::own_upscaler() => format!("Your upscaler {percent}%"),
            Upscaler::Temporal => format!("FSR 4 {percent}%"),
        },
        vsync: settings.present == PresentMode::Vsync,
        wanted: enginehook_settings::hud::panel_scale(output, windows, settings.counter_size),
        margin: enginehook_settings::hud::margin(output, windows),
        far: (settings.overlay_corner.right(), settings.overlay_corner.bottom()),
    }
}

/// The menu or a panel shows, pipelines are compiling, the lane
/// draws a loading frame, or the frame log has a sign up. With none of them: a
/// few relaxed loads and no clock.
fn visible() -> bool {
    hub::visible() || FLIGHT.get().is_some() || menu_hold::held() || compiling_or_lingering() || overlay::stalled_ms().is_some() || frame_log::shows()
}

/// Whether a notice is up (the loading frame's
/// apart: the backend knows it). Asked only while [`visible`].
fn notice_shown() -> bool {
    FLIGHT.get().is_some() || menu_hold::held() || compiling_or_lingering() || frame_log::shows()
}

/// How long the compile notice stays up after the last compile ended: in
/// play the title compiles an area's pipelines in short bursts, and a line
/// that shows only while one is in flight flickers too briefly to read.
pub const LINGER: Duration = Duration::from_secs(5);

/// Milliseconds since [`EPOCH`] at the last present that saw compiling work
/// (0: never).
static LAST_ACTIVE_MS: AtomicU64 = AtomicU64::new(0);
static EPOCH: OnceLock<Instant> = OnceLock::new();

fn now_ms() -> u64 {
    // +1: a stamp is never 0, the "never" value.
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Whether pipelines are compiling now, or stopped less than [`LINGER`] ago.
fn compiling_or_lingering() -> bool {
    if compile_progress::active() {
        LAST_ACTIVE_MS.store(now_ms(), Relaxed);
        return true;
    }
    // The clock is read only while a notice of it may still be up.
    let last = LAST_ACTIVE_MS.load(Relaxed);
    if last == 0 {
        return false;
    }
    if lingers(last, now_ms()) {
        return true;
    }
    // A compile that started meanwhile wrote its own time: that one stays.
    let _ = LAST_ACTIVE_MS.compare_exchange(last, 0, Relaxed, Relaxed);
    false
}

/// What the port has to say now, in the order it is shown from the counter
/// on: the loading frame's silence (`stalled_ms`, 0 on the title's own
/// frames), the pipelines, the frame log. On the counter's worker.
pub(super) fn notices(stalled_ms: u32, out: &mut Vec<Notice>) {
    out.clear();
    if let Some(label) = FLIGHT.get() {
        out.push(Notice::Flight(label));
    }
    if stalled_ms != 0 {
        out.push(Notice::Loading { seconds: stalled_ms / 1000 });
    }
    let p = compile_progress::progress();
    if menu_hold::held() {
        out.push(waiting_notice(menu_hold::progress(), p, hud_hints(menu_hold::by_pad())));
    } else {
        out.extend(compile_notice(p, compiling_or_lingering()));
    }
    if frame_log::shows() {
        out.extend(frame_log::sign().map(|sign| match sign {
            frame_log::Sign::Recording(seconds) => Notice::Recording { seconds },
            frame_log::Sign::Saved(name) => Notice::Saved(name),
            frame_log::Sign::Refused => Notice::NotSaved,
        }));
    }
}

/// VINT, 2027-01-01. While the main menu waits: the work it waits for, whose
/// total is known from the start. With none left the title itself compiles.
const fn waiting_notice((done, total): (u64, u64), p: compile_progress::Progress, hints: Hints) -> Notice {
    let (done, total) = if done < total { (done, total) } else { (p.done, p.total) };
    Notice::Pipelines { done, total, known: p.known, waits: Some(hints) }
}

/// Keep the actual final tally visible briefly after a burst, including
/// work that finished between the present and the worker's next refresh.
fn compile_notice(p: compile_progress::Progress, visible: bool) -> Option<Notice> {
    (visible && p.total > 0).then_some(Notice::Pipelines { done: p.done, total: p.total, known: p.known, waits: None })
}

/// Whether a last activity at `last` (0: never) still shows at `now`.
pub fn lingers(last: u64, now: u64) -> bool {
    last != 0 && now.saturating_sub(last) < LINGER.as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::{Hints, LINGER, Notice, compile_notice, lingers};
    use enginehook_d3d12::pipeline::prepare::compile_progress::Progress;

    #[test]
    fn flight_labels_fit_one_notice_and_have_no_count() {
        let text = "DIRECT  /  2 OF 4  /  CITY FLIGHT";
        assert_eq!(super::checked_label(text), Some(text));
        let (words, value) = Notice::Flight(text).words();
        assert_eq!(words, text);
        assert!(value.is_empty());
        for refused in ["  ", "a\nb", &"x".repeat(49)] {
            assert!(super::checked_label(refused).is_none());
        }
    }

    #[test]
    fn the_panel_preserves_the_tally_until_the_notice_expires() {
        let jobs = Progress { done: 44, total: 100, known: 11 };
        assert_eq!(compile_notice(Progress::default(), true), None);
        assert_eq!(compile_notice(jobs, true), Some(Notice::Pipelines { done: 44, total: 100, known: 11, waits: None }));
        let done = Progress { done: 100, ..jobs };
        assert_eq!(compile_notice(done, true), Some(Notice::Pipelines { done: 100, total: 100, known: 11, waits: None }));
        assert_eq!(compile_notice(done, false), None);
    }

    #[test]
    fn a_waiting_menu_counts_what_it_waits_for_and_then_what_the_title_compiles() {
        let title = Progress { done: 7, total: 9, known: 11 };
        assert_eq!(super::waiting_notice((3, 40), title, Hints::Xbox), Notice::Pipelines { done: 3, total: 40, known: 11, waits: Some(Hints::Xbox) });
        assert_eq!(super::waiting_notice((40, 40), title, Hints::Xbox), Notice::Pipelines { done: 7, total: 9, known: 11, waits: Some(Hints::Xbox) });
    }

    #[test]
    fn the_compile_notice_lingers_after_the_last_compile() {
        let linger = LINGER.as_millis() as u64;
        assert!(!lingers(0, 10), "never compiled: nothing shows");
        assert!(lingers(100, 100));
        assert!(lingers(100, 100 + linger - 1));
        assert!(!lingers(100, 100 + linger));
    }
}
