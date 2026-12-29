//! Settings of the scene tone mappers in the replacements of the title's HDR
//! LUT builder and output pass (`shaders/renodx`, adapted from RenoDX, MIT).
//!
//! A replacement binds only what the translation binds, so the settings go in
//! the unused end of the table of raw view shifts (`t253`), past the slots of
//! any host heap. A table starts as zeros: the title's own tone map.

use std::sync::{Arc, LazyLock, Mutex, Weak};

use windows::Win32::Graphics::Dxgi::DXGI_OUTPUT_DESC1;

use crate::descriptor::host::Shifts;

/// First dword of the settings: `TONE_WORDS` of `shaders/renodx/gta6/shared.hlsli`.
/// The table's last dword stays zero, since translations clamp to it.
pub(crate) const AT: usize = vint_shader::emit::SLOT_STRIDES_COUNT as usize - 32;

/// Tone mapper, peak and scene white in nits, then the display's RGB to XYZ
/// matrix by row. The order `shared.hlsli` reads.
pub(crate) type Words = [f32; 12];

/// Choices whose numbers are `TONE_MAP_TYPE_*` of `shared.hlsli`. They map the
/// scene in the title's LUT, so presentation must not map it again.
pub(super) fn in_lut(mapper: u32) -> bool {
    (1..=3).contains(&mapper)
}

/// The choice, or the title's own tone map where the shaders that map the
/// scene are missing. A runner update replaces only the executable, so an
/// older package does not have them.
pub(super) fn usable(mapper: u32) -> u32 {
    static SHADERS: LazyLock<bool> = LazyLock::new(|| {
        let all = crate::shader_replace::has_all(&[
            ("9cf35ba02ea589f6", "compute"),
            ("56a4ccd7485ca6c1", "compute"),
            ("76cf21306691cd0c", "pixel"),
        ]);
        if !all {
            tracing::warn!("HDR: this package has no scene tone map shaders, install the full VINT release");
        }
        all
    });
    choose(mapper, || *SHADERS)
}

fn choose(mapper: u32, shaders: impl FnOnce() -> bool) -> u32 {
    if in_lut(mapper) && !shaders() { 0 } else { mapper }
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

struct State {
    words: Words,
    tables: Vec<Weak<Shifts>>,
}

static STATE: Mutex<State> = Mutex::new(State {
    words: [0.0; 12],
    tables: Vec::new(),
});

/// A view heap's table was made: it takes the settings now and at each change.
pub(crate) fn register(table: &Arc<Shifts>) {
    let words = super::tone_words();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.words = words;
    state.tables.push(Arc::downgrade(table));
    write(&mut state);
}

/// Sends changed settings to every table. Once per present.
pub(crate) fn publish() {
    let words = super::tone_words();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.words != words {
        state.words = words;
        write(&mut state);
        tracing::info!(
            mapper = words[0],
            peak = words[1],
            white = words[2],
            "HDR: scene tone map"
        );
    }
}

fn write(state: &mut State) {
    let words = state.words.map(f32::to_bits);
    state.tables.retain(|table| {
        table.upgrade().is_some_and(|table| {
            table.write_tail(AT, &words);
            true
        })
    });
}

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

#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_package_without_the_shaders_keeps_the_titles_tone_map() {
        for mapper in 1..=3 {
            assert_eq!(choose(mapper, || false), 0);
            assert_eq!(choose(mapper, || true), mapper);
        }
        for mapper in [0, 5] {
            assert_eq!(choose(mapper, || panic!("needs no shaders")), mapper);
        }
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

    #[test]
    fn the_shader_reads_the_words_where_they_are_written() {
        let shared = include_str!("../../../../shaders/renodx/gta6/shared.hlsli");
        assert!(shared.contains("TONE_WORDS = (1u << 21) - 32u;"));
        assert_eq!(AT, (1 << 21) - 32);
        assert!(AT + size_of::<Words>() / 4 < vint_shader::emit::SLOT_STRIDES_COUNT as usize);
        for line in [
            "RENODX_TONE_MAP_TYPE       LoadToneWord(0u)",
            "RENODX_PEAK_WHITE_NITS     LoadToneWord(1u)",
            "RENODX_DIFFUSE_WHITE_NITS  LoadToneWord(2u)",
            "LoadToneWords3(3u), LoadToneWords3(6u), LoadToneWords3(9u)",
            "TONE_MAP_TYPE_VANILLA_PLUS 1",
            "TONE_MAP_TYPE_PHOTOPIC_DRT 2",
            "TONE_MAP_TYPE_PSYCHOV      3",
        ] {
            assert!(shared.contains(line), "{line}");
        }
    }
}
