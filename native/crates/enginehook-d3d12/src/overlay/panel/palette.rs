//! Only the panel and its accent are selectable. Read both as one pair
//! on first paint, shared by the F9 and F10 workers.
use std::sync::LazyLock;

use super::{Paint, colour, mocha};

type Rgb = [u8; 3];

static PALETTE: LazyLock<(Paint, Paint)> = LazyLock::new(|| {
    let bg = std::env::var("VINT_THEME_BG").ok();
    let fg = std::env::var("VINT_THEME_ACCENT").ok();
    let (bg, fg) = resolve(bg.as_deref(), fg.as_deref());
    (colour(bg), colour(fg))
});

pub fn ground() -> Paint {
    PALETTE.0
}

pub fn accent() -> Paint {
    PALETTE.1
}

fn rgb(value: Option<&str>) -> Option<Rgb> {
    let hex = value?.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn luminance(rgb: Rgb) -> f32 {
    let [r, g, b] = rgb.map(|channel| {
        let v = f32::from(channel) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn readable(bg: Rgb, fg: Rgb) -> bool {
    (luminance(fg) + 0.05) >= 4.5 * (luminance(bg) + 0.05)
}

fn resolve(bg: Option<&str>, fg: Option<&str>) -> (Rgb, Rgb) {
    let bg = rgb(bg)
        .filter(|&bg| {
            [mocha::DIM, mocha::NOW, mocha::LATER, mocha::RED]
                .into_iter()
                .all(|ink| readable(bg, ink))
        })
        .unwrap_or(mocha::INK);
    let fg = rgb(fg).unwrap_or(mocha::ACCENT);
    // Lift just enough for small labels on an opaque panel. User-selected
    // opacity and the underlying scene still affect the final contrast.
    for step in 0..=255_u32 {
        let lifted = fg.map(|c| c + ((u32::from(255 - c) * step + 127) / 255) as u8);
        if readable(bg, lifted) {
            return (bg, lifted);
        }
    }
    (mocha::INK, mocha::ACCENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_invalid_overrides_keep_the_original_panel() {
        for pair in [
            (None, None),
            (Some("#ffffff"), Some("#+12345")),
            (Some("error"), Some("#é1234")),
        ] {
            assert_eq!(resolve(pair.0, pair.1), (mocha::INK, mocha::ACCENT));
        }
    }

    #[test]
    fn launcher_palettes_keep_small_type_and_fixed_status_colours_legible() {
        for (bg, fg) in [
            ("#26263D", "#FFD3FF"),
            ("#161619", "#ED1C24"),
            ("#131A24", "#38BDF8"),
            ("#161B19", "#34D399"),
            ("#121216", "#EAB308"),
            ("#180E26", "#EC4899"),
            ("#1C1D21", "#CBD5E1"),
        ] {
            let (panel, accent) = resolve(Some(bg), Some(fg));
            assert_eq!(Some(panel), rgb(Some(bg)));
            for ink in [
                accent,
                mocha::PAPER,
                mocha::DIM,
                mocha::NOW,
                mocha::LATER,
                mocha::RED,
            ] {
                assert!(readable(panel, ink), "{bg} {ink:?}");
            }
            if readable(panel, rgb(Some(fg)).unwrap()) {
                assert_eq!(Some(accent), rgb(Some(fg)));
            }
        }
    }
}
