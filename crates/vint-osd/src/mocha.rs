//! Catppuccin Mocha accents on VINT's neutral panels.
//! Keep body text, field widths and all panel backgrounds independent of the accents.
pub const INK: [u8; 3] = [0x15; 3];
pub const DEEP: [u8; 3] = [0x10; 3];
pub const PAPER: [u8; 3] = [0xf8; 3];
pub const SELECTED: [u8; 3] = [0x39; 3];
pub const RULE: [u8; 3] = [0x44; 3];
pub const DIM: [u8; 3] = [0xb4; 3];
pub const MAUVE: [u8; 3] = [0xcb, 0xa6, 0xf7];
pub const PINK: [u8; 3] = [0xf5, 0xc2, 0xe7];
pub const PEACH: [u8; 3] = [0xfa, 0xb3, 0x87];
pub const BLUE: [u8; 3] = [0x89, 0xb4, 0xfa];
pub const SAPPHIRE: [u8; 3] = [0x74, 0xc7, 0xec];
pub const SKY: [u8; 3] = [0x89, 0xdc, 0xeb];
pub const GREEN: [u8; 3] = [0xa6, 0xe3, 0xa1];
pub const YELLOW: [u8; 3] = [0xf9, 0xe2, 0xaf];
pub const RED: [u8; 3] = [0xf3, 0x8b, 0xa8];
pub const ACCENT: [u8; 3] = MAUVE;
pub const VALUE: [u8; 3] = SKY;
pub const FIXED: [u8; 3] = PEACH;
pub const NOW: [u8; 3] = GREEN;
pub const LATER: [u8; 3] = YELLOW;

/// Resolve the host's graph and status colours consistently in values and keys.
pub fn label(colour: [u8; 3]) -> [u8; 3] {
    match colour {
        [120, 220, 230] => SKY,
        [245, 140, 50] => PEACH,
        [240, 90, 160] => PINK,
        [235, 96, 96] => RED,
        [132, 204, 148] => GREEN,
        [86, 156, 255] | [120, 170, 255] => BLUE,
        [255, 146, 72] => PEACH,
        [96, 206, 124] => GREEN,
        [236, 206, 76] => YELLOW,
        [184, 124, 255] => MAUVE,
        [255, 98, 124] => RED,
        [80, 214, 214] => SAPPHIRE,
        [244, 124, 206] => PINK,
        [140, 232, 176] => [0x94, 0xe2, 0xd5],
        [168, 196, 92] => SKY,
        [204, 164, 126] => [0xf2, 0xcd, 0xcd],
        [164, 164, 196] => [0xb4, 0xbe, 0xfe],
        [226, 232, 120] => [0xf5, 0xe0, 0xdc],
        [112, 132, 162] | [136, 140, 150] | [84, 92, 110] => DIM,
        _ => colour,
    }
}

pub fn meter(colour: [u8; 3], simple: bool) -> [u8; 3] {
    if simple && colour == ACCENT {
        BLUE
    } else {
        label(colour)
    }
}

/// Apply the brand after glyph layout, preserving the spacing of every language.
pub(crate) fn wordmark(letter: usize, x: usize, width: usize) -> [u8; 3] {
    let (from, to) = match letter {
        0 => (PINK, MAUVE),
        1 => return PEACH,
        2 => (BLUE, SAPPHIRE),
        _ => (SAPPHIRE, SKY),
    };
    let last = width.saturating_sub(1).max(1);
    std::array::from_fn(|i| {
        ((usize::from(from[i]) * (last - x) + usize::from(to[i]) * x) / last) as u8
    })
}

#[test]
fn text_contrast_on_the_selected_row() {
    let luminance = |rgb: [u8; 3]| {
        let [r, g, b] = rgb.map(|c| {
            let x = f64::from(c) / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    for c in [PAPER, DIM, ACCENT, VALUE, FIXED, NOW, LATER, RED, BLUE] {
        assert!(
            (luminance(c) + 0.05) / (luminance(SELECTED) + 0.05) >= 4.5,
            "{c:?}"
        );
    }
}
