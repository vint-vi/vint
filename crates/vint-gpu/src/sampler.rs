//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self, floor: Option<u32>) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                // A comparison, minimum or maximum over a wider footprint is
                // another answer, not a sharper one: only plain filtering is
                // raised.
                raised(self.anisotropy.clamp(1, 16), reduction == 0, floor)
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

/// How much of the upscaler's level bias the title's samplers keep
/// (`VINT_UPSCALER_BIAS`).
#[derive(Debug, Clone, Copy, PartialEq)]
enum UpscalerBias {
    /// None of it (the default): textures as the render size samples them.
    Off,
    /// `match` or `2`: the title's without its extra level, so textures have the
    /// detail the output size would sample (none at native).
    Match,
    /// `1`: all of it, as the console samples.
    Full,
}

fn parse_bias(text: Option<&str>) -> UpscalerBias {
    match text.map(str::trim) {
        Some("1") => UpscalerBias::Full,
        Some(v) if v == "2" || v.eq_ignore_ascii_case("match") => UpscalerBias::Match,
        _ => UpscalerBias::Off,
    }
}

fn upscaler_bias() -> UpscalerBias {
    static BIAS: std::sync::OnceLock<UpscalerBias> = std::sync::OnceLock::new();
    *BIAS.get_or_init(|| {
        let bias = parse_bias(std::env::var("VINT_UPSCALER_BIAS").ok().as_deref());
        tracing::info!(
            ?bias,
            "samplers: the upscaler's texture level bias (VINT_UPSCALER_BIAS)"
        );
        bias
    })
}

/// The host's level bias for the console description's two, its LOD bias
/// (word 11) and its secondary LOD bias (word 12): their sum, within what
/// the host takes.
///
/// The console's sampler has both: `LOD_BIAS` (bits 0-13 of word 2, signed
/// 5.8) and `LOD_BIAS_SEC` (bits 14-19, signed 1.4), each added to the
/// computed level. The second holds no more than -2 to 1.9375, so a larger
/// one stops there as the hardware's field does. A word that is no number
/// is no bias.
///
/// The second is where the title puts the bias of its upscaler. When that
/// bias changes (`log2` of the render size over the output's, less one:
/// -1.58 at the console's own two thirds, -2 at half), the title makes its
/// samplers again, those it marks for the bias with the value in this word
/// and nothing in the first (read in its code: +0x12B96B0 stores its one
/// bias at +0x30 of the description). Left out, every texture is sampled
/// as the render size would sample it, not the output's, and the upscaler
/// has a level or two less to work with.
fn level_bias(first: f32, second: f32, upscaler: UpscalerBias) -> f32 {
    /// `LOD_BIAS_SEC`'s range: six bits, four of them fraction.
    const SECOND: (f32, f32) = (-2.0, 31.0 / 16.0);
    let number = |v: f32| if v.is_finite() { v } else { 0.0 };
    let second = match upscaler {
        UpscalerBias::Off => 0.0,
        UpscalerBias::Match if second < 0.0 => (number(second) + 1.0).min(0.0),
        UpscalerBias::Match | UpscalerBias::Full => number(second),
    };
    let sum = number(first) + second.clamp(SECOND.0, SECOND.1);
    sum.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let desc = described(words, upscaler_bias(), anisotropy_floor());
    if tracing::enabled!(tracing::Level::DEBUG) {
        census(words, &desc);
    }
    desc
}

/// Each different sampler the title asks for, once, with what the host was
/// given for it.
fn census(words: &[u32; 27], desc: &D3D12_SAMPLER_DESC) {
    static SEEN: std::sync::Mutex<std::collections::BTreeSet<[u32; 27]>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if !SEEN.lock().is_ok_and(|mut seen| seen.insert(*words)) {
        return;
    }
    let f = |i: usize| f32::from_bits(words[i]);
    tracing::debug!(
        "sampler: magnification {}, minification {}, mips {}, mode {}, comparison {}, addresses {:?}, \
         levels {}..{}, bias {} and {}, {}x; on the host filter {:#x}, bias {}, {}x",
        words[1],
        words[2],
        words[3],
        words[5],
        words[16],
        &words[6..9],
        f(9),
        f(10),
        f(11),
        f(12),
        words[13],
        desc.Filter.0,
        desc.MipLODBias,
        desc.MaxAnisotropy,
    );
}

fn described(words: &[u32; 27], upscaler: UpscalerBias, floor: Option<u32>) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        // The second word (the upscaler's bias) only with `VINT_UPSCALER_BIAS`: whole, at -1.6,
        // it left skin and wet materials glossy; the reference build samples without it too.
        bias: level_bias(f(11), f(12), upscaler),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host(floor)
}

/// `VINT_ANISOTROPY=<2..16>` (16 unless set): samplers the title made
/// anisotropic filter at this level at least (the console build asks for 2x
/// to 8x): sharper ground and road textures at flat angles; other samplers
/// stay as they are. `game`, `off`, `0` or `1` keeps the title's levels.
/// Samplers fixed in shader code keep theirs too: they are part of the
/// pipelines' cache names.
fn anisotropy_floor() -> Option<u32> {
    static FLOOR: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *FLOOR.get_or_init(|| {
        let floor = parse_floor(std::env::var("VINT_ANISOTROPY").ok().as_deref());
        match floor {
            Some(n) => tracing::info!(
                n,
                "samplers: anisotropic ones filter at {n}x at least (VINT_ANISOTROPY)"
            ),
            None => tracing::info!("samplers: the title's anisotropy (VINT_ANISOTROPY)"),
        }
        floor
    })
}

fn parse_floor(text: Option<&str>) -> Option<u32> {
    const DEFAULT: u32 = 16;
    let text = text.unwrap_or_default().trim();
    if text.eq_ignore_ascii_case("game") || text.eq_ignore_ascii_case("off") {
        return None;
    }
    match text.trim_end_matches(['x', 'X']).parse() {
        Ok(0 | 1) => None,
        Ok(n @ 2..=16) => Some(n),
        _ => Some(DEFAULT),
    }
}

/// The level a sampler filters at on the host: the title's `level`, raised
/// to `floor` when the sampler is anisotropic (its filter says so and its
/// level is over 1).
pub(crate) fn raised(level: u32, anisotropic: bool, floor: Option<u32>) -> u32 {
    match floor {
        Some(n) if anisotropic && level > 1 => level.max(n).min(16),
        _ => level,
    }
}

#[cfg(test)]
mod tests {
    use super::{UpscalerBias, described, level_bias, parse_bias, parse_floor, raised};
    use windows::Win32::Graphics::Direct3D12::D3D12_SAMPLER_DESC;

    /// A console description with these two bias words and nothing else.
    fn biased(first: f32, second: f32) -> [u32; 27] {
        let mut words = [0u32; 27];
        words[11] = first.to_bits();
        words[12] = second.to_bits();
        words
    }

    #[test]
    fn the_secondary_bias_stays_off_by_default() {
        for text in [None, Some(""), Some("0"), Some("off"), Some("3")] {
            assert_eq!(parse_bias(text), UpscalerBias::Off);
        }
        assert_eq!(parse_bias(Some(" 1 ")), UpscalerBias::Full);
        assert_eq!(parse_bias(Some("Match")), UpscalerBias::Match);
        assert_eq!(parse_bias(Some("2")), UpscalerBias::Match);
        let bias = |first, second, mode| described(&biased(first, second), mode, None).MipLODBias;
        // The upscaler's word is left out; the first stays.
        assert_eq!(bias(0.0, -2.0, UpscalerBias::Off), 0.0);
        assert_eq!(bias(0.5, -1.5, UpscalerBias::Off), 0.5);
        assert_eq!(bias(0.0, -1.585, UpscalerBias::Full), -1.585);
        assert_eq!(bias(0.5, -1.5, UpscalerBias::Full), -1.0);
    }

    #[test]
    fn matching_the_output_leaves_out_the_extra_level() {
        let matched = |v| level_bias(0.0, v, UpscalerBias::Match);
        // Half size is one level, native none, and it never blurs.
        assert_eq!(matched(-2.0), -1.0);
        assert_eq!(matched(-1.0), 0.0);
        assert_eq!(matched(-0.5), 0.0);
        assert_eq!(matched(0.0), 0.0);
        // The extra level goes before the field's end cuts the rest.
        assert_eq!(matched(-2.5), -1.5);
        // A bias that is not the upscaler's sharpening stays.
        assert_eq!(matched(0.5), 0.5);
        assert_eq!(matched(f32::NAN), 0.0);
        assert_eq!(matched(f32::NEG_INFINITY), 0.0);
    }

    #[test]
    fn a_bias_stays_within_what_the_hardware_and_the_host_take() {
        let full = |first, second| level_bias(first, second, UpscalerBias::Full);
        // The second stops at its field's ends.
        assert_eq!(full(0.0, -2.585), -2.0);
        assert_eq!(full(0.0, 3.0), 1.9375);
        // The sum stops at the host's.
        assert_eq!(full(-15.0, -2.0), -16.0);
        assert_eq!(full(15.0, 1.0), 15.99);
        // A word that is no number is none.
        assert_eq!(full(f32::NAN, -2.0), -2.0);
        assert_eq!(full(0.5, f32::INFINITY), 0.5);
    }

    #[test]
    fn anisotropy_is_sixteen_unless_the_title_is_asked_for() {
        for text in [None, Some(""), Some("17"), Some("invalid"), Some("-1")] {
            assert_eq!(parse_floor(text), Some(16));
        }
        for text in ["0", "1", "off", " Game "] {
            assert_eq!(parse_floor(Some(text)), None);
        }
        assert_eq!(parse_floor(Some(" 8X ")), Some(8));
        assert_eq!(parse_floor(Some("16x")), Some(16));
        assert_eq!(raised(1, true, Some(8)), 1);
        assert_eq!(raised(2, false, Some(8)), 2);
        assert_eq!(raised(2, true, Some(8)), 8);
        assert_eq!(raised(16, true, Some(8)), 16);
        assert_eq!(raised(4, true, None), 4);
    }

    #[test]
    fn only_plain_anisotropic_samplers_are_raised() {
        /// Magnification, minification, filter mode, level and comparison.
        fn made(filter: u32, mode: u32, level: u32, compare: u32) -> D3D12_SAMPLER_DESC {
            let mut words = [0u32; 27];
            words[1] = filter;
            words[2] = filter;
            words[3] = 2;
            words[5] = mode;
            words[13] = level;
            words[16] = compare;
            described(&words, UpscalerBias::Off, Some(16))
        }
        const ANISOTROPIC: u32 = 3;
        let material = made(ANISOTROPIC, 0, 4, 0);
        assert_eq!((material.Filter.0, material.MaxAnisotropy), (0x55, 16));
        // Shadow comparisons, minimum and maximum keep the title's level.
        assert_eq!(made(ANISOTROPIC, 0, 4, 4).MaxAnisotropy, 4);
        assert_eq!(made(ANISOTROPIC, 1, 4, 0).MaxAnisotropy, 4);
        assert_eq!(made(ANISOTROPIC, 2, 4, 0).MaxAnisotropy, 4);
        // So do samplers at one sample; point and linear ones are no
        // anisotropic ones, whatever level they name.
        assert_eq!(made(ANISOTROPIC, 0, 1, 0).MaxAnisotropy, 1);
        for filter in [0, 1] {
            let plain = made(filter, 0, 8, 0);
            assert_eq!((plain.Filter.0 & 0x40, plain.MaxAnisotropy), (0, 1));
        }
    }
}
