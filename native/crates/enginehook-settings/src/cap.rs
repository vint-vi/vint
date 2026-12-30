//! The frame cap: what the player chooses and the time between two frames it
//! means now.
//!
//! The choice is a number of frames per second from 20 to 1000 with up to
//! three decimals, no cap, or automatic. The file takes any such number; the
//! menus step through [`STEPS`] and keep a number written by hand in its place
//! among them. With V-sync on a monitor of known rate they also offer its
//! half, third and quarter: only those show every frame for the same time.
//!
//! **Automatic**, from the monitor's exact rate
//! ([`enginehook_contract::monitor`]), so it follows the window to another
//! monitor:
//!
//! - *without V-sync*: the monitor's rate, rounded, less [`UNDER_VRR`]. A
//!   variable-refresh monitor follows the game only below its highest rate.
//!   "A minimum of 3 FPS" under it (Blur Busters, "G-SYNC 101", Optimal G-SYNC
//!   Settings: 57 at 60 Hz, 141 at 144 Hz,
//!   <https://blurbusters.com/gsync/gsync101-input-lag-tests-and-settings/14/>).
//! - *with V-sync*: [`UNDER_VSYNC_PPM`] millionths slower than the monitor.
//!   At exactly its rate the queue of finished pictures stays full, which is
//!   V-sync's delay; a hair under it the queue stays empty, for one repeated
//!   picture about every half minute at 60 Hz (Blur Busters, "HOWTO: Low-Lag
//!   VSYNC ON", <https://blurbusters.com/howto-low-lag-vsync-on/>).
//!
//! While Windows names no rate the automatic cap has no number: it holds
//! nothing, and the menus show it without one.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use enginehook_contract::monitor::{self, Rate};
use enginehook_text::t;

use crate::model::PresentMode;

/// The lowest and highest cap, in thousandths of a frame per second. The
/// title's own time step is never longer than 1/15 s: a cap near that would
/// slow the game's clock on any late frame. 1000 is the title's own ceiling.
pub const RANGE: (u32, u32) = (20_000, 1_000_000);
/// The caps the menus step through, before the automatic one and no cap.
pub const STEPS: [u32; 10] = [30, 60, 75, 90, 100, 120, 144, 165, 180, 240];
/// Frames per second the automatic cap stays under the monitor's rate without
/// V-sync.
pub const UNDER_VRR: u32 = 3;
/// Millionths the automatic cap is slower than the monitor with V-sync.
pub const UNDER_VSYNC_PPM: i64 = 500;

/// The frame cap of the settings (seam `policy/frame-cap`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpsCap {
    /// This many thousandths of a frame per second, within [`RANGE`].
    Fps(u32),
    /// From the monitor's rate and the present choice (module doc).
    Auto,
    Uncapped,
}

impl FpsCap {
    /// The cap of a whole number of frames per second.
    pub const fn whole(fps: u32) -> FpsCap {
        assert!(fps >= RANGE.0 / 1000 && fps <= RANGE.1 / 1000);
        FpsCap::Fps(fps * 1000)
    }

    /// The cap in one word, for an atomic: the thousandths, or a word outside
    /// [`RANGE`].
    pub(crate) const fn word(self) -> u32 {
        match self {
            FpsCap::Fps(thousandths) => thousandths,
            FpsCap::Uncapped => 0,
            FpsCap::Auto => u32::MAX,
        }
    }

    pub(crate) const fn of_word(word: u32) -> FpsCap {
        match word {
            0 => FpsCap::Uncapped,
            u32::MAX => FpsCap::Auto,
            thousandths => FpsCap::Fps(thousandths),
        }
    }

    /// The value in the settings file.
    pub fn key(self) -> String {
        match self {
            FpsCap::Fps(thousandths) => number(thousandths),
            FpsCap::Auto => "auto".to_owned(),
            FpsCap::Uncapped => "uncapped".to_owned(),
        }
    }

    /// The cap a file's value names; `None` for a number outside [`RANGE`] or
    /// of more than three decimals, and for any other word.
    pub fn parse(value: &str) -> Option<FpsCap> {
        match value {
            "auto" => Some(FpsCap::Auto),
            "uncapped" => Some(FpsCap::Uncapped),
            _ => {
                let (whole, part) = value.split_once('.').unwrap_or((value, "0"));
                let digits = |text: &str, most: usize| {
                    (1..=most).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
                };
                if !digits(whole, 4) || !digits(part, 3) {
                    return None;
                }
                let thousandths = whole.parse::<u32>().ok()? * 1000 + format!("{part:0<3}").parse::<u32>().ok()?;
                (RANGE.0..=RANGE.1).contains(&thousandths).then_some(FpsCap::Fps(thousandths))
            }
        }
    }

    /// The menus' choices, `self` among them.
    pub fn offered(self, present: PresentMode) -> Vec<FpsCap> {
        self.offered_on(present, monitor::rate())
    }

    fn offered_on(self, present: PresentMode, rate: Option<Rate>) -> Vec<FpsCap> {
        let mut numbers: Vec<u32> = STEPS.iter().map(|fps| fps * 1000).collect();
        if let (PresentMode::Vsync, Some(rate)) = (present, rate) {
            for part in 2..=4 {
                let share = (rate.hz() * 1000.0 / f64::from(part)).round() as u32;
                // The monitor's 59.997 / 2 beside the step 30 is one choice.
                if share >= STEPS[0] * 1000 - 100 && numbers.iter().all(|n| n.abs_diff(share) > 100) {
                    numbers.push(share);
                }
            }
        }
        if let FpsCap::Fps(own) = self {
            numbers.push(own);
        }
        numbers.sort_unstable();
        numbers.dedup();
        numbers.into_iter().map(FpsCap::Fps).chain([FpsCap::Uncapped, FpsCap::Auto]).collect()
    }

    /// Nanoseconds from one frame to the next under `present` on a monitor of
    /// `rate`; `None`: nothing is held. The limiter asks every frame.
    pub fn period_ns(self, present: PresentMode, rate: Option<Rate>) -> Option<i64> {
        match (self, present) {
            (FpsCap::Uncapped, _) => None,
            (FpsCap::Fps(thousandths), _) => Some(1_000_000_000_000 / i64::from(thousandths)),
            (FpsCap::Auto, PresentMode::TearingVrr) => {
                let under = rate?.rounded().saturating_sub(UNDER_VRR).max(RANGE.0 / 1000);
                Some(1_000_000_000 / i64::from(under))
            }
            (FpsCap::Auto, PresentMode::Vsync) => {
                let refresh = rate?.period_ns();
                Some(refresh + refresh * UNDER_VSYNC_PPM / 1_000_000)
            }
        }
    }

    /// The value as the menus show it; the automatic cap with the number it
    /// gives now.
    pub fn label(self, present: PresentMode) -> &'static str {
        match self {
            FpsCap::Fps(thousandths) => kept(number(thousandths)),
            FpsCap::Uncapped => t::F10_FPS_UNCAPPED.get(),
            FpsCap::Auto => match self.period_ns(present, monitor::rate()) {
                Some(period) => kept(format!("{} ({})", t::F10_AUTO.get(), (1e9 / period as f64).round())),
                None => t::F10_AUTO.get(),
            },
        }
    }
}

/// `59940` as `59.94`, `60000` as `60`.
fn number(thousandths: u32) -> String {
    let (whole, part) = (thousandths / 1000, thousandths % 1000);
    if part == 0 { whole.to_string() } else { format!("{whole}.{part:03}").trim_end_matches('0').to_owned() }
}

/// A shown text for the life of the process, one copy of each: the menus'
/// value texts are `&'static str`, and a cap's are few.
fn kept(text: String) -> &'static str {
    static KEPT: Mutex<Option<HashMap<String, &'static str>>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(HashMap::new);
    if let Some(known) = kept.get(&text) {
        return known;
    }
    let leaked: &'static str = Box::leak(text.clone().into_boxed_str());
    kept.insert(text, leaked);
    leaked
}

#[cfg(test)]
mod tests {
    use super::*;
    use PresentMode::{TearingVrr, Vsync};

    #[test]
    fn a_cap_goes_through_its_word() {
        for cap in [FpsCap::Fps(RANGE.0), FpsCap::Fps(59_940), FpsCap::Fps(RANGE.1), FpsCap::Auto, FpsCap::Uncapped] {
            assert_eq!(FpsCap::of_word(cap.word()), cap);
        }
    }

    const NTSC: Rate = Rate { numerator: 60_000, denominator: 1001 };
    const R144: Rate = Rate { numerator: 143_981, denominator: 1000 };

    #[test]
    fn a_file_names_a_number_in_the_range_auto_or_no_cap() {
        for (text, thousandths) in [("60", 60_000), ("141", 141_000), ("59.94", 59_940), ("71.991", 71_991), ("60.5", 60_500), ("20", 20_000), ("1000", 1_000_000)] {
            assert_eq!(FpsCap::parse(text), Some(FpsCap::Fps(thousandths)), "{text}");
            assert_eq!(FpsCap::Fps(thousandths).key(), text);
        }
        for bad in ["19", "19.999", "1000.001", "0", "-60", "+60", "60fps", "", ".", "60.", ".5", "60.1234", "6e1", "Auto", "99999999999"] {
            assert_eq!(FpsCap::parse(bad), None, "{bad:?}");
        }
        for old in ["30", "60", "120", "240", "uncapped"] {
            assert_eq!(FpsCap::parse(old).map(FpsCap::key).as_deref(), Some(old), "an older file");
        }
        assert_eq!(FpsCap::parse(&FpsCap::Auto.key()), Some(FpsCap::Auto));
    }

    #[test]
    fn a_number_written_by_hand_stands_between_the_steps() {
        let plain = FpsCap::whole(60).offered_on(TearingVrr, Some(R144));
        assert_eq!(plain.len(), STEPS.len() + 2);
        assert_eq!(FpsCap::Auto.offered_on(TearingVrr, None), plain);
        let with = FpsCap::whole(141).offered_on(TearingVrr, None);
        let at = with.iter().position(|cap| *cap == FpsCap::whole(141)).unwrap();
        assert_eq!((with[at - 1], with[at + 1]), (FpsCap::whole(120), FpsCap::whole(144)));
        let high = FpsCap::whole(360).offered_on(TearingVrr, None);
        assert_eq!(high[STEPS.len()], FpsCap::whole(360), "after 240, before no cap");
    }

    #[test]
    fn vsync_offers_the_parts_of_the_monitors_rate() {
        let added = |rate| {
            let mut all = FpsCap::whole(60).offered_on(Vsync, rate);
            all.retain(|cap| !FpsCap::whole(60).offered_on(TearingVrr, None).contains(cap));
            all
        };
        assert_eq!(added(Some(R144)), [FpsCap::Fps(35_995), FpsCap::Fps(47_994), FpsCap::Fps(71_991)]);
        assert_eq!(added(Rate::of(240, 1)), [FpsCap::whole(80)], "120 and 60 are steps");
        assert_eq!(added(Some(NTSC)), [], "29.97 is the step 30");
        assert_eq!(added(None), []);
    }

    #[test]
    fn a_number_is_its_own_time_on_every_monitor() {
        assert_eq!(FpsCap::whole(60).period_ns(Vsync, None), Some(16_666_666));
        assert_eq!(FpsCap::Fps(59_940).period_ns(TearingVrr, Some(R144)), Some(16_683_350));
        assert_eq!(FpsCap::Uncapped.period_ns(Vsync, Some(R144)), None);
    }

    #[test]
    fn the_automatic_cap_stays_three_under_a_vrr_monitor() {
        for (rate, fps) in [(NTSC, 57), (R144, 141), (Rate { numerator: 240, denominator: 1 }, 237), (Rate { numerator: 21, denominator: 1 }, 20)] {
            assert_eq!(FpsCap::Auto.period_ns(TearingVrr, Some(rate)), Some(1_000_000_000 / fps), "{rate:?}");
        }
        assert_eq!(FpsCap::Auto.period_ns(TearingVrr, None), None, "no number to stand on");
        assert_eq!(FpsCap::Auto.period_ns(Vsync, None), None);
    }

    #[test]
    fn the_automatic_cap_runs_a_hair_under_the_monitor_with_vsync() {
        for rate in [NTSC, R144] {
            let (period, refresh) = (FpsCap::Auto.period_ns(Vsync, Some(rate)).unwrap(), rate.period_ns());
            // One refresh lost about every 1 / 0.0005 = 2000 pictures.
            let lost_every = refresh / (period - refresh);
            assert!((1990..=2010).contains(&lost_every), "{lost_every}");
        }
    }

    #[test]
    fn a_shown_number_is_kept_once() {
        assert!(std::ptr::eq(kept("141".to_owned()), kept("141".to_owned())));
        assert_eq!(FpsCap::Fps(59_940).label(Vsync), "59.94");
    }
}
