//! VINT, 2026-12-31. USB DualSense haptics from the community fork
//! (GPL-3.0), adapted from the standard renderer. The input driver, COM,
//! logging and device discovery are all kept off the title's mixer thread.

mod player;
mod ring;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::thread::JoinHandle;

const RATE: u32 = 48_000;
const BACKLOG: usize = 2048;
const DEFAULT_GAIN_DB: f32 = 8.0;
const VINT_DS_HAPTICS: &str = "VINT_DS_HAPTICS";
const VINT_HAPTICS_GAIN_DB: &str = "VINT_HAPTICS_GAIN_DB";

static AUDIO: ring::Ring<4096> = ring::Ring::new();
static CAPTURING: AtomicBool = AtomicBool::new(false);
static ARMED: AtomicBool = AtomicBool::new(false);
static WIRELESS: AtomicBool = AtomicBool::new(false);
static SELECTED: AtomicU64 = AtomicU64::new(u64::MAX);
static STOPPING: AtomicBool = AtomicBool::new(false);
static PLAYER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static SETTING: LazyLock<HapticsSetting> =
    LazyLock::new(|| parse_haptics_setting(std::env::var(VINT_DS_HAPTICS).ok().as_deref()));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HapticsSetting {
    Off,
    Auto,
    ForceOn,
}

fn parse_haptics_setting(raw: Option<&str>) -> HapticsSetting {
    let Some(val) = raw.map(str::trim) else {
        return HapticsSetting::Auto;
    };
    if val.is_empty() {
        return HapticsSetting::Auto;
    }
    if val == "0"
        || val.eq_ignore_ascii_case("off")
        || val.eq_ignore_ascii_case("false")
        || val.eq_ignore_ascii_case("no")
    {
        return HapticsSetting::Off;
    }
    if val == "1"
        || val.eq_ignore_ascii_case("on")
        || val.eq_ignore_ascii_case("true")
        || val.eq_ignore_ascii_case("yes")
    {
        return HapticsSetting::ForceOn;
    }
    HapticsSetting::Auto
}

// Keep Auto on ordinary rumble until real-pad checks have ruled out
// missing effects. Never arm on an unrecognised value.
fn requested(setting: HapticsSetting) -> bool {
    setting == HapticsSetting::ForceOn
}

pub fn enabled() -> bool {
    requested(*SETTING)
}

/// Called only after the mixer site was successfully verified and installed.
pub fn start() {
    if !enabled() || STOPPING.load(Ordering::Acquire) {
        return;
    }
    ARMED.store(true, Ordering::Release);
    start_or_wake();
    crate::scan::want(scan);
}

fn scan() -> bool {
    if ARMED.load(Ordering::Acquire) {
        start_or_wake();
    }
    false
}

fn start_or_wake() {
    let mut player = PLAYER.lock().unwrap_or_else(crate::kept);
    if STOPPING.load(Ordering::Acquire) {
        return;
    }
    if let Some(running) = player.as_ref().filter(|thread| !thread.is_finished()) {
        running.thread().unpark();
        return;
    }
    match std::thread::Builder::new()
        .name("eh-usb-haptics".into())
        .spawn(player::run)
    {
        Ok(thread) => *player = Some(thread),
        Err(error) => tracing::warn!(%error, "USB haptics: player thread unavailable"),
    }
}

/// Join before the host tears down game audio. The tap never owns an endpoint
/// or a pointer into the player, so an in-flight mixer copy may finish safely.
pub fn stop() {
    ARMED.store(false, Ordering::Release);
    STOPPING.store(true, Ordering::Release);
    CAPTURING.store(false, Ordering::Release);
    if let Some(player) = PLAYER.lock().unwrap_or_else(crate::kept).take() {
        player.thread().unpark();
        let _ = player.join();
    }
    // The HID writer owns the final hand-back report. Allow a packet
    // period plus its bounded writes before the title process exits.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
    while WIRELESS.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

pub(crate) fn usb_active() -> bool {
    CAPTURING.load(Ordering::Acquire)
}

/// The producer never calls the HID driver or wakes a worker.
pub fn capturing() -> bool {
    ARMED.load(Ordering::Acquire) && (usb_active() || WIRELESS.load(Ordering::Acquire))
}

/// The title has one stereo mix. Give USB priority, then a single wireless
/// writer. Each new owner begins at the current tail to avoid stale effects.
pub(crate) struct Wireless {
    cursor: usize,
}

fn first_sony(slots: &[Option<u64>]) -> Option<u64> {
    slots.iter().flatten().copied().find(|id| id & crate::generic::ID == 0)
}

pub(crate) fn select(slots: &[Option<u64>]) {
    if ARMED.load(Ordering::Relaxed) {
        SELECTED.store(first_sony(slots).unwrap_or(u64::MAX), Ordering::Release);
    }
}

impl Wireless {
    pub(crate) fn available(id: u64) -> bool {
        ARMED.load(Ordering::Acquire) && !usb_active() && SELECTED.load(Ordering::Acquire) == id
    }

    pub(crate) fn claim(id: u64) -> Option<Self> {
        if !Self::available(id) {
            return None;
        }
        WIRELESS.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).ok()?;
        Some(Self { cursor: AUDIO.tail() })
    }

    pub(crate) fn read(&mut self, out: &mut [[f32; 2]; 1024]) -> usize {
        AUDIO.pop(&mut self.cursor, BACKLOG, out)
    }
}

impl Drop for Wireless {
    fn drop(&mut self) {
        WIRELESS.store(false, Ordering::Release);
    }
}

/// Called by the mixer only, once for the live PadHaptics group.
pub fn submit(left: &[f32], right: &[f32]) {
    AUDIO.push(left, right);
}

/// Writes `frames` (stereo, before gain) into `out`, an interleaved buffer of
/// `channels` channels, on channels 3 and 4; every other channel is zero.
fn interleave(frames: &[[f32; 2]], gain: f32, channels: usize, out: &mut [f32]) {
    out.fill(0.0);
    if channels < 4 {
        return;
    }
    for (frame, o) in frames.iter().zip(out.chunks_exact_mut(channels)) {
        o[2] = (frame[0] * gain).clamp(-1.0, 1.0);
        o[3] = (frame[1] * gain).clamp(-1.0, 1.0);
    }
}

/// The actuator gain's range in dB, for the gain override.
const GAIN_DB_RANGE: std::ops::RangeInclusive<f32> = -24.0..=24.0;

/// The linear actuator gain for `db`, clamped to [`GAIN_DB_RANGE`]; `None`
/// for NaN or an infinity.
fn linear_gain(db: f32) -> Option<f32> {
    db.is_finite()
        .then(|| 10f32.powf(db.clamp(*GAIN_DB_RANGE.start(), *GAIN_DB_RANGE.end()) / 20.0))
}

/// The start gain from `VINT_HAPTICS_GAIN_DB`'s text: [`DEFAULT_GAIN_DB`]
/// when it is unset or not a number, and clamped, so a
/// value such as `40` cannot turn every effect into a clipped full-strength
/// buzz.
fn gain_from_text(text: Option<&str>) -> f32 {
    let db = text
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|db| db.is_finite());
    if let Some(db) = db.filter(|db| !GAIN_DB_RANGE.contains(db)) {
        tracing::warn!(db, "VINT_HAPTICS_GAIN_DB is outside -24..+24 dB; clamped");
    }
    db.and_then(linear_gain)
        .unwrap_or_else(|| 10f32.powf(DEFAULT_GAIN_DB / 20.0))
}

pub(crate) fn gain_from_env() -> f32 {
    gain_from_text(std::env::var(VINT_HAPTICS_GAIN_DB).ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaves_on_channels_3_and_4() {
        let mut out = [9.0f32; 8];
        interleave(&[[0.1, -0.2], [0.5, 0.9]], 2.0, 4, &mut out);
        assert_eq!(out, [0.0, 0.0, 0.2, -0.4, 0.0, 0.0, 1.0, 1.0]);
        // Fewer than 4 channels: nothing is played.
        let mut out = [9.0f32; 4];
        interleave(&[[0.1, 0.2], [0.3, 0.4]], 1.0, 2, &mut out);
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn endpoint_names() {
        assert!(player::is_dualsense(
            "Speakers (DualSense Wireless Controller)"
        ));
        assert!(player::is_dualsense("Speakers (Wireless Controller)"));
        assert!(!player::is_dualsense("Speakers (Realtek(R) Audio)"));
    }

    #[test]
    fn endpoint_selection_skips_failing_and_stereo_endpoints_to_reach_usb_4ch() {
        let candidates = vec![
            (0u32, "Speakers (Realtek(R) Audio)".to_owned()),
            (1u32, "Speakers (Wireless Controller)".to_owned()),
            (2u32, "Headset (Wireless Controller)".to_owned()),
            (3u32, "Speakers (DualSense Wireless Controller)".to_owned()),
        ];
        let picked = player::select_endpoint(candidates, |&id, _| match id {
            1 => Err("AUDCLNT_E_DEVICE_INVALIDATED"),
            2 => Ok(2),
            3 => Ok(4),
            other => panic!("non-DualSense endpoint {other} should not be probed"),
        });
        assert_eq!(
            picked,
            Some((3u32, "Speakers (DualSense Wireless Controller)".to_owned()))
        );

        // When every matching candidate fails or is non-4-channel, returns None cleanly.
        let none = player::select_endpoint(
            vec![
                (10u32, "Speakers (Wireless Controller)".to_owned()),
                (11u32, "Headset (DualSense Wireless Controller)".to_owned()),
            ],
            |&id, _| if id == 10 { Err("unavailable") } else { Ok(2) },
        );
        assert_eq!(none, None);
    }

    #[test]
    fn wireless_follows_sony_slot_order_instead_of_the_first_thread_to_wake() {
        assert_eq!(first_sony(&[None, Some(crate::generic::ID | 1), None]), None);
        assert_eq!(first_sony(&[Some(crate::generic::ID), Some(2), Some(0)]), Some(2));
        assert_eq!(first_sony(&[None, None, Some(0)]), Some(0));
    }

    #[test]
    fn only_explicit_on_enables_either_audio_transport() {
        for value in [None, Some("Auto"), Some("0"), Some("off"), Some("invalid")] {
            assert!(!requested(parse_haptics_setting(value)));
        }
        for value in ["1", "on", "true", "yes"] {
            assert!(requested(parse_haptics_setting(Some(value))));
        }
    }

    #[test]
    fn haptics_env_parser_trims_whitespace() {
        assert_eq!(parse_haptics_setting(None), HapticsSetting::Auto);
        assert_eq!(parse_haptics_setting(Some("")), HapticsSetting::Auto);
        assert_eq!(parse_haptics_setting(Some("   ")), HapticsSetting::Auto);
        assert_eq!(parse_haptics_setting(Some("0")), HapticsSetting::Off);
        // Windows cmd `set VINT_DS_HAPTICS=0 && ...` leaves a trailing space.
        assert_eq!(parse_haptics_setting(Some("0 ")), HapticsSetting::Off);
        assert_eq!(parse_haptics_setting(Some(" off ")), HapticsSetting::Off);
        assert_eq!(parse_haptics_setting(Some("FALSE")), HapticsSetting::Off);
        assert_eq!(parse_haptics_setting(Some("1")), HapticsSetting::ForceOn);
        assert_eq!(parse_haptics_setting(Some("1 ")), HapticsSetting::ForceOn);
        assert_eq!(
            parse_haptics_setting(Some(" true ")),
            HapticsSetting::ForceOn
        );
    }

    #[test]
    fn the_start_gain_is_clamped_and_invalid_values_use_the_default() {
        let db = |db: f32| 10f32.powf(db / 20.0);
        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(close(gain_from_text(Some("40")), db(24.0)));
        assert!(close(gain_from_text(Some("-100")), db(-24.0)));
        assert!(close(gain_from_text(Some(" 8 ")), db(8.0)));
        assert!(close(gain_from_text(Some("0")), 1.0));
        for junk in [None, Some(""), Some("x"), Some("NaN"), Some("inf")] {
            assert!(close(gain_from_text(junk), db(DEFAULT_GAIN_DB)), "{junk:?}");
        }
    }
}
