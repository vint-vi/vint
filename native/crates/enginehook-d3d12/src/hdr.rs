// VINT, 2026-12-30. Adapted from the VINT renderer for EngineHook.
//! The title's scene LUT and the final planes have different jobs. The
//! scene mappers work in AP1, before PQ output. Only Neutral and the game's
//! scene brightness transform are applied at composition.
use std::sync::OnceLock;
use windows::Win32::Graphics::Dxgi::DXGI_OUTPUT_DESC1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub mapper: u32,
    pub peak: u32,
    pub game_white: u32,
    pub ui_white: u32,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();
pub(crate) const WORDS: usize = 6;

impl Options {
    fn normalized(self, display: u32) -> Self {
        let peak = if self.peak == 0 {
            display
        } else {
            self.peak.clamp(200, 10000)
        }
        .clamp(80, 10000);
        let white = |n: u32| if n == 0 { 203 } else { n.clamp(80, 500) }.min(peak);
        Self {
            mapper: match self.mapper {
                0..=3 | 5 => self.mapper,
                _ => 0,
            },
            peak,
            game_white: white(self.game_white),
            ui_white: white(self.ui_white),
        }
    }

    fn in_lut(self) -> bool {
        (1..=3).contains(&self.mapper)
    }

    fn words(self, input_pq: bool, output_pq: bool) -> [u32; WORDS] {
        let apply = !self.in_lut() && (self.mapper == 5 || self.game_white != 203);
        let peak = if apply { self.peak as f32 } else { 0.0 };
        [
            (self.ui_white as f32).to_bits(),
            if apply { self.mapper } else { 0 },
            peak.to_bits(),
            (if apply { self.game_white as f32 } else { 203.0 }).to_bits(),
            u32::from(input_pq),
            u32::from(output_pq),
        ]
    }
}

fn display_peak() -> u32 {
    enginehook_contract::hdr::output().map_or(1000, |d| d.max_nits.round() as u32)
}

pub fn configure(options: Options) {
    let _ = OPTIONS.set(options.normalized(display_peak()));
}

pub fn get() -> Options {
    OPTIONS.get().copied().unwrap_or_else(|| Options {
        mapper: 0,
        peak: display_peak(),
        game_white: 203,
        ui_white: 203,
    })
}

pub(crate) fn requires_compose() -> bool {
    get().words(true, true)[2] != 0
}

pub(crate) fn constants(white_nits: f32, input_pq: bool, output_pq: bool) -> [u32; WORDS] {
    let mut words = get().words(input_pq, output_pq);
    if OPTIONS.get().is_none() && white_nits.is_finite() && white_nits > 0.0 {
        words[0] = white_nits.to_bits();
    }
    words
}

pub(super) type Gamut = [f32; 9];

/// Rec.2020 RGB to XYZ, D65.
pub(super) const BT2020: Gamut = [
    0.636_958,
    0.144_616_9,
    0.168_880_98,
    0.262_700_2,
    0.677_998_1,
    0.059_301_716,
    0.0,
    0.028_072_693,
    1.060_985,
];

/// The display's primaries as an RGB to XYZ matrix with a D65 white, held
/// inside Rec.2020. Rec.2020 for primaries that cannot be a display's.
/// After `gamut.hpp` of RenoDX's GTA VI mod, Copyright (C) 2026 Musa Haji, MIT.
pub(super) fn gamut(desc: &DXGI_OUTPUT_DESC1) -> Gamut {
    let primaries =
        [desc.RedPrimary, desc.GreenPrimary, desc.BluePrimary].map(|p| p.map(f64::from));
    let [r, g, b] = primaries;
    // P3 and Rec.2020 red lie on x + y = 1, which f32 rounds either way.
    let real = |[x, y]: [f64; 2]| x > 0.0 && y > 0.0 && x + y < 1.0 + 1e-3;
    let area = 0.5 * ((g[0] - r[0]) * (b[1] - r[1]) - (b[0] - r[0]) * (g[1] - r[1])).abs();
    if !primaries.into_iter().all(real)
        || r[0] <= 0.5
        || r[1] <= 0.2
        || g[1] <= 0.5
        || b[0] >= 0.25
        || !(0.01..0.2).contains(&b[1])
        || area <= 0.05
    {
        return BT2020;
    }
    // Columns: each primary's XYZ at Y = 1, clipped to Rec.2020.
    let columns = primaries.map(|[x, y]| {
        let (x, z) = (x / y, (1.0 - x - y).max(0.0) / y);
        let rgb = [
            1.716_651_188 * x - 0.355_670_783_8 - 0.253_366_281_4 * z,
            -0.666_684_351_8 * x + 1.616_481_236_6 + 0.015_768_545_8 * z,
            0.017_639_857_4 * x - 0.042_770_613_3 + 0.942_103_121_2 * z,
        ]
        .map(|v: f64| v.max(0.0));
        let row = |at: usize| {
            (0..3)
                .map(|i| f64::from(BT2020[at + i]) * rgb[i])
                .sum::<f64>()
        };
        let y = row(3);
        [row(0) / y, 1.0, row(6) / y]
    });
    // Scale the columns so that they sum to the white (Cramer's rule).
    const WHITE: [f64; 3] = [0.950_455_927_1, 1.0, 1.089_057_750_7];
    let det = |[a, b, c]: [[f64; 3]; 3]| {
        a[0] * (b[1] * c[2] - b[2] * c[1]) - b[0] * (a[1] * c[2] - a[2] * c[1])
            + c[0] * (a[1] * b[2] - a[2] * b[1])
    };
    let whole = det(columns);
    let scale: [f64; 3] = std::array::from_fn(|i| {
        let mut with = columns;
        with[i] = WHITE;
        det(with) / whole
    });
    std::array::from_fn(|at| (columns[at % 3][at / 3] * scale[at % 3]) as f32)
}

pub(crate) const SCENE_WORDS: usize = 12;

fn scene_words(options: Options, primaries: Gamut) -> [u32; SCENE_WORDS] {
    let mut data = [0.0f32; SCENE_WORDS];
    data[0] = if options.in_lut() {
        options.mapper as f32
    } else {
        0.0
    };
    data[1] = options.peak as f32;
    data[2] = options.game_white as f32;
    data[3..].copy_from_slice(&primaries);
    data.map(f32::to_bits)
}

fn scene_enabled() -> bool {
    OPTIONS.get().is_some_and(|o| o.in_lut()) && enginehook_contract::hdr::output().is_some()
}

pub(crate) fn calibration() -> [u32; SCENE_WORDS] {
    if !scene_enabled() {
        return [0; SCENE_WORDS];
    }
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    // SAFETY: same monitor query as EngineHook's boot decision.
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let primaries =
        crate::present::screen::output(monitor).map_or(BT2020, |(_, desc)| gamut(&desc));
    scene_words(get(), primaries)
}

use crate::pipeline::{ShaderBytecode, ShaderContainer, ShaderStage};

fn program(stage: ShaderStage, content: &str) -> Option<&'static [u8]> {
    Some(match (stage, content) {
        (ShaderStage::Compute, "9cf35ba02ea589f6") => {
            include_bytes!(concat!(env!("OUT_DIR"), "/hdr_lut.dxil"))
        }
        (ShaderStage::Compute, "56a4ccd7485ca6c1") => {
            include_bytes!(concat!(env!("OUT_DIR"), "/hdr_lut_plain.dxil"))
        }
        (ShaderStage::Pixel, "76cf21306691cd0c") => {
            include_bytes!(concat!(env!("OUT_DIR"), "/hdr_output.dxil"))
        }
        (ShaderStage::Pixel, "ef40c3effec760ba") => {
            include_bytes!(concat!(env!("OUT_DIR"), "/hdr_calibration.dxil"))
        }
        _ => return None,
    })
}

/// Only the reviewed HDR programs have the required table layout. Replace
/// their console stage before naming the pipeline. The native DXIL's digest
/// is then part of the recipe, including when the regular PSO is prewarmed.
pub(crate) fn replacement(shader: &ShaderBytecode<'_>) -> Option<ShaderBytecode<'static>> {
    if !scene_enabled()
        || !shader.needs_translation()
        || !matches!(shader.stage, ShaderStage::Compute | ShaderStage::Pixel)
    {
        return None;
    }
    let hash = blake3::hash(shader.bytes).to_hex();
    let key = &hash[..16];
    let bytes = program(shader.stage, key)?;
    tracing::info!(
        stage = key,
        mapper = get().mapper,
        "HDR scene shader selected"
    );
    Some(ShaderBytecode {
        stage: shader.stage,
        bytes,
        container: ShaderContainer::HostDxil,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(mapper: u32) -> Options {
        Options {
            mapper,
            peak: 900,
            game_white: 203,
            ui_white: 160,
        }
    }

    #[test]
    fn scene_luts_are_never_tone_mapped_twice() {
        for mapper in [1, 2, 3] {
            let options = Options {
                game_white: 140,
                ..setup(mapper)
            };
            let lut = scene_words(options, BT2020).map(f32::from_bits);
            assert_eq!(&lut[..3], &[mapper as f32, 900.0, 140.0]);
            assert_eq!(&lut[3..], &BT2020);
            let output = options.words(true, true);
            assert_eq!(output, [160f32.to_bits(), 0, 0, 203f32.to_bits(), 1, 1]);
        }
    }

    #[test]
    fn game_neutral_and_axis_conversions_have_independent_controls() {
        assert_eq!(setup(0).words(true, true)[2], 0);
        let game = Options {
            game_white: 220,
            ..setup(0)
        }
        .words(true, true);
        assert_eq!(
            game,
            [
                160f32.to_bits(),
                0,
                900f32.to_bits(),
                220f32.to_bits(),
                1,
                1
            ]
        );
        assert_eq!(
            setup(5).words(false, true),
            [
                160f32.to_bits(),
                5,
                900f32.to_bits(),
                203f32.to_bits(),
                0,
                1
            ]
        );
        assert_eq!(&setup(5).words(true, false)[4..], &[1, 0]);
        assert_eq!(scene_words(setup(5), BT2020)[0], 0);
        let clamped = Options {
            mapper: 42,
            peak: 0,
            game_white: 20,
            ui_white: 700,
        }
        .normalized(400);
        assert_eq!(
            clamped,
            Options {
                mapper: 0,
                peak: 400,
                game_white: 80,
                ui_white: 400
            }
        );
    }

    #[test]
    fn only_known_stages_use_embedded_scene_dxil() {
        for (stage, key) in [
            (ShaderStage::Compute, "9cf35ba02ea589f6"),
            (ShaderStage::Compute, "56a4ccd7485ca6c1"),
            (ShaderStage::Pixel, "76cf21306691cd0c"),
            (ShaderStage::Pixel, "ef40c3effec760ba"),
        ] {
            assert!(program(stage, key).unwrap().starts_with(b"DXBC"));
            assert!(program(ShaderStage::Vertex, key).is_none());
        }
        assert!(program(ShaderStage::Pixel, "0000000000000000").is_none());
    }

    fn display(red: [f32; 2], green: [f32; 2], blue: [f32; 2]) -> DXGI_OUTPUT_DESC1 {
        DXGI_OUTPUT_DESC1 {
            RedPrimary: red,
            GreenPrimary: green,
            BluePrimary: blue,
            ..Default::default()
        }
    }

    fn close(a: Gamut, b: Gamut) {
        assert!(
            a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-3),
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn display_primaries_give_the_target_gamut() {
        let p3 = gamut(&display([0.68, 0.32], [0.265, 0.69], [0.15, 0.06]));
        close(
            p3,
            [
                0.486_570_95,
                0.265_667_7,
                0.198_217_29,
                0.228_974_56,
                0.691_738_5,
                0.079_286_91,
                0.0,
                0.045_113_38,
                1.043_944_4,
            ],
        );
        close(
            gamut(&display([0.708, 0.292], [0.17, 0.797], [0.131, 0.046])),
            BT2020,
        );
        // Primaries outside Rec.2020 are held to it.
        for v in gamut(&display([0.73, 0.265], [0.1, 0.85], [0.12, 0.03])) {
            assert!((-1e-4..1.1).contains(&v));
        }
        for bad in [
            display([0.0; 2], [0.0; 2], [0.0; 2]),
            display([f32::NAN, 0.32], [0.265, 0.69], [0.15, 0.06]),
            display([0.33, 0.33], [0.265, 0.69], [0.15, 0.06]),
        ] {
            assert_eq!(gamut(&bad), BT2020);
        }
    }
}
