//! Every colour of the launcher, `0xRRGGBB`. The window is always dark: it
//! follows no Windows setting and has no other theme. The tests hold every
//! text colour to a contrast of 4.5:1 on each ground it is drawn on.

pub(super) type Colour = u32;

/// The window.
pub(super) const GROUND: Colour = 0x15_18_1D;
/// The rail on the left and the bar of hints at the bottom: a tone deeper.
pub(super) const RAIL: Colour = 0x0F_11_15;
/// What lies under the Play button: its shadow.
pub(super) const SHADOW: Colour = 0x06_07_0A;
/// A card, a list, the edit field's surroundings.
pub(super) const PANEL: Colour = 0x1E_23_2B;
/// A button, a value, the edit field.
pub(super) const RAISED: Colour = 0x2A_31_3C;
pub(super) const RAISED_HOVER: Colour = 0x34_3D_4A;
pub(super) const RAISED_PRESSED: Colour = 0x22_28_31;
/// Frames of controls, and the scroll bar's thumb.
pub(super) const LINE: Colour = 0x46_51_60;
pub(super) const THUMB_HOVER: Colour = 0x63_70_83;

pub(super) const TEXT: Colour = 0xEC_EF_F4;
/// Help and other secondary text.
pub(super) const DIM: Colour = 0xB0_B9_C6;
/// Text of a control that cannot be used now.
pub(super) const OFF: Colour = 0x97_A1_B0;

/// The selected tab, a switch that is on, the Play button, the focus ring.
pub(super) const ACCENT: Colour = 0xA3_AF_FF;
pub(super) const ACCENT_HOVER: Colour = 0xBB_C4_FF;
pub(super) const ACCENT_PRESSED: Colour = 0x8A_97_F2;
/// Text on the accent.
pub(super) const ON_ACCENT: Colour = 0x12_15_26;

/// Always beside a word or a mark that says the same.
pub(super) const GOOD: Colour = 0x86_D9_A0;
pub(super) const WARNING: Colour = 0xF4_D0_6A;
pub(super) const ERROR: Colour = 0xFF_9C_94;

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(colour: Colour) -> f64 {
        let part = |shift: u32| {
            let v = f64::from(colour >> shift & 0xFF) / 255.0;
            if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    }

    fn contrast(a: Colour, b: Colour) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_text_is_readable_on_every_ground() {
        for ground in [GROUND, RAIL, PANEL, RAISED, RAISED_PRESSED] {
            for text in [TEXT, DIM, OFF, ACCENT, GOOD, WARNING, ERROR] {
                let ratio = contrast(text, ground);
                assert!(ratio >= 4.5, "{text:06X} on {ground:06X}: {ratio:.2}");
            }
        }
        assert!(contrast(TEXT, RAISED_HOVER) >= 4.5);
        for ground in [ACCENT, ACCENT_HOVER, ACCENT_PRESSED] {
            assert!(contrast(ON_ACCENT, ground) >= 4.5, "{ground:06X}");
        }
    }

    #[test]
    fn every_ground_is_dark() {
        for ground in [GROUND, RAIL, SHADOW, PANEL, RAISED, RAISED_HOVER, RAISED_PRESSED, LINE] {
            assert!(luminance(ground) < 0.1, "{ground:06X}");
        }
    }
}
