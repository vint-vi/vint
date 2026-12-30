//! HDR10 output: the run's one decision and the colour numbers every side
//! uses.
//!
//! The decision is a boot fact, like the client size: the adapter takes it
//! once from the user's setting and the main screen's state, the runtime
//! answers the title's "try to enable HDR" call from it, and the present lane
//! makes its chain from it. The title asks once at start-up and never again,
//! so nothing here changes while it runs.
//!
//! The numbers: SMPTE ST 2084 (PQ) and the BT.709 to BT.2020 matrix of ITU-R
//! BT.2087. Platform-free.

use std::sync::OnceLock;

/// The HDR screen the title draws for, in nits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// The darkest level the screen shows.
    pub min_nits: f32,
    /// Its peak on a small area: what the title tone-maps to.
    pub max_nits: f32,
    /// Its peak with the whole screen lit.
    pub max_full_nits: f32,
    /// Where Windows shows SDR white on it: our overlays and an SDR interface
    /// plane are drawn at this level.
    pub white_nits: f32,
}

/// The lowest and highest SDR white Windows can be set to, and beyond.
pub const WHITE_RANGE: (f32, f32) = (80.0, 480.0);
/// ITU-R BT.2408 reference white: the level when Windows gives none.
pub const REFERENCE_WHITE: f32 = 203.0;

impl Screen {
    /// The screen of these figures, or `None` when they are not those of an
    /// HDR screen: a peak that is not above SDR white, a floor that is not
    /// below it, or a value that is no number. The full-frame peak is held to
    /// the peak, the white to [`WHITE_RANGE`].
    pub fn of(min_nits: f32, max_nits: f32, max_full_nits: f32, white_nits: f32) -> Option<Screen> {
        let fine = |v: f32| v.is_finite() && v >= 0.0;
        if ![min_nits, max_nits, max_full_nits, white_nits].into_iter().all(fine) {
            return None;
        }
        if max_nits <= WHITE_RANGE.0 || max_nits > 10_000.0 || min_nits >= WHITE_RANGE.0 {
            return None;
        }
        let max_full_nits = if max_full_nits > 0.0 { max_full_nits.min(max_nits) } else { max_nits };
        let white_nits = white_nits.clamp(WHITE_RANGE.0, WHITE_RANGE.1).min(max_nits);
        Some(Screen { min_nits, max_nits, max_full_nits, white_nits })
    }
}

/// A second, different decision in one process.
pub const CHOSEN_TWICE: crate::refusal::Refusal = crate::refusal::Refusal::new("hdr-chosen-twice");

static CHOSEN: OnceLock<Option<Screen>> = OnceLock::new();

/// Takes the run's decision: `Some` is HDR10 output for that screen, `None`
/// SDR. The same decision again is accepted, another one refused.
pub fn choose(screen: Option<Screen>) -> Result<(), crate::refusal::Refusal> {
    if *CHOSEN.get_or_init(|| screen) == screen { Ok(()) } else { Err(CHOSEN_TWICE) }
}

/// The screen of this run's HDR10 output; `None` in an SDR run and before
/// the decision (a process that never decides presents SDR).
pub fn output() -> Option<Screen> {
    CHOSEN.get().copied().flatten()
}

const PQ_M1: f64 = 2610.0 / 16384.0;
const PQ_M2: f64 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f64 = 3424.0 / 4096.0;
const PQ_C2: f64 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f64 = 2392.0 / 4096.0 * 32.0;

/// Linear BT.709 to linear BT.2020, rows applied to a column (r, g, b).
pub const P709_TO_P2020: [[f64; 3]; 3] =
    [[0.627_403_9, 0.329_283_0, 0.043_313_1], [0.069_097_3, 0.919_540_4, 0.011_362_3], [0.016_391_4, 0.088_013_3, 0.895_595_3]];

/// The ST 2084 signal (0 to 1) of a luminance in nits; held to 0..=10000, and
/// no number is black.
pub fn pq_encode(nits: f64) -> f64 {
    let y = if nits.is_finite() { nits.clamp(0.0, 10_000.0) / 10_000.0 } else { 0.0 };
    let p = y.powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * p) / (1.0 + PQ_C3 * p)).powf(PQ_M2)
}

/// An SDR colour (eight bits a channel, gamma 2.2, BT.709) as the three
/// ten-bit HDR10 codes (BT.2020, PQ) that show its white at `white_nits`. The
/// same conversion for our stages that draw onto an HDR10 target is
/// `shaders/hdr10.hlsli` of the backend.
pub fn hdr10_codes([r, g, b]: [u8; 3], white_nits: f32) -> [u16; 3] {
    let linear = [r, g, b].map(|c| (f64::from(c) / 255.0).powf(2.2));
    P709_TO_P2020.map(|row| {
        let light = row[0] * linear[0] + row[1] * linear[1] + row[2] * linear[2];
        (pq_encode(light * f64::from(white_nits)) * 1023.0).round() as u16
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pq_code_values_are_those_of_st_2084() {
        for (nits, code) in [(80.0, 497), (100.0, 520), (203.0, 594), (400.0, 668), (1000.0, 769), (10_000.0, 1023)] {
            assert_eq!((pq_encode(nits) * 1023.0).round() as u32, code, "{nits} nits");
        }
    }

    #[test]
    fn pq_rises_and_is_held_at_its_ends() {
        assert!(pq_encode(0.0) < 1e-5);
        assert!((pq_encode(10_000.0) - 1.0).abs() < 1e-9);
        let mut last = -1.0;
        for nits in [0.0, 0.005, 0.1, 1.0, 80.0, 203.0, 1000.0, 4000.0, 10_000.0] {
            let now = pq_encode(nits);
            assert!(now > last, "{nits}");
            last = now;
        }
        assert_eq!(pq_encode(f64::NAN), pq_encode(0.0));
        assert_eq!(pq_encode(-3.0), pq_encode(0.0));
        assert_eq!(pq_encode(20_000.0), pq_encode(10_000.0));
    }

    #[test]
    fn sdr_white_lands_on_the_white_level_and_black_on_black() {
        assert_eq!(hdr10_codes([255; 3], 203.0), [594; 3]);
        assert_eq!(hdr10_codes([255; 3], 80.0), [497; 3]);
        assert_eq!(hdr10_codes([0; 3], 203.0), [0; 3]);
        // Pure BT.709 red is inside BT.2020: every channel gets some of it.
        let [r, g, b] = hdr10_codes([255, 0, 0], 203.0);
        assert!(r > g && g > b && b > 0, "{r} {g} {b}");
    }

    #[test]
    fn the_matrix_keeps_white() {
        for row in P709_TO_P2020 {
            assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn a_screen_is_taken_only_with_the_figures_of_an_hdr_one() {
        let screen = Screen::of(0.01, 1000.0, 600.0, 240.0).expect("an HDR screen");
        assert_eq!(screen, Screen { min_nits: 0.01, max_nits: 1000.0, max_full_nits: 600.0, white_nits: 240.0 });
        assert_eq!(Screen::of(0.01, 1000.0, 0.0, 240.0).unwrap().max_full_nits, 1000.0, "none given: the peak");
        assert_eq!(Screen::of(0.01, 1000.0, 5000.0, 240.0).unwrap().max_full_nits, 1000.0);
        assert_eq!(Screen::of(0.01, 1000.0, 600.0, 20.0).unwrap().white_nits, 80.0);
        assert_eq!(Screen::of(0.01, 1000.0, 600.0, 9000.0).unwrap().white_nits, 480.0);
        assert_eq!(Screen::of(0.01, 300.0, 300.0, 480.0).unwrap().white_nits, 300.0, "never above the peak");
        for (min, max, full, white) in [
            (0.0, 80.0, 80.0, 200.0),
            (0.0, 0.0, 0.0, 200.0),
            (100.0, 1000.0, 600.0, 200.0),
            (0.0, 20_000.0, 600.0, 200.0),
            (f32::NAN, 1000.0, 600.0, 200.0),
            (0.0, f32::INFINITY, 600.0, 200.0),
            (0.0, 1000.0, -1.0, 200.0),
        ] {
            assert_eq!(Screen::of(min, max, full, white), None, "{min} {max} {full} {white}");
        }
    }

    #[test]
    fn the_decision_is_taken_once() {
        // The one test that decides in this process.
        assert_eq!(output(), None, "nothing decided: SDR");
        let screen = Screen::of(0.0, 800.0, 500.0, 200.0);
        assert_eq!(choose(screen), Ok(()));
        assert_eq!(choose(screen), Ok(()), "the same again");
        assert_eq!(choose(None).unwrap_err().name(), "hdr-chosen-twice");
        assert_eq!(output(), screen);
    }
}
