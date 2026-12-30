//! Where the title's picture is in its window: the one answer for the present
//! that draws it and for the host shell that turns a place of the window into
//! a place of the picture.
//!
//! A picture is never stretched. A window of its shape shows it whole; in any
//! other it is as large as fits, in the middle, with black bars beside it or
//! above and below.

/// Pixels, both sides together, up to which a window of almost the picture's
/// shape is filled: 1366x768 is not 16:9, and a bar of a pixel or two is worse
/// than a stretch nobody sees.
const SLACK: u32 = 4;

/// The picture's rectangle in the window's client, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

/// A rectangle as (left, top, right, bottom).
pub type Bar = (u32, u32, u32, u32);

impl Picture {
    /// All of `window`.
    pub const fn whole((width, height): (u32, u32)) -> Self {
        Self { left: 0, top: 0, width, height }
    }

    /// Whether it leaves nothing of `window` free.
    pub fn fills(&self, window: (u32, u32)) -> bool {
        *self == Self::whole(window)
    }

    /// What of `window` it leaves free; two empty rectangles when it fills it.
    pub fn bars(&self, (width, height): (u32, u32)) -> [Bar; 2] {
        if self.width < width {
            [(0, 0, self.left, height), (self.left + self.width, 0, width, height)]
        } else {
            [(0, 0, width, self.top), (0, self.top + self.height, width, height)]
        }
    }

    /// The place `(x, y)` of the window counted from the picture's corner:
    /// negative, or beyond its size, on a bar.
    pub fn place(&self, (x, y): (i32, i32)) -> (i32, i32) {
        (x.saturating_sub_unsigned(self.left), y.saturating_sub_unsigned(self.top))
    }
}

/// The rectangle in `window` of a picture of `shape` (any size of that
/// shape). A window or shape with an empty side has no picture to place: all
/// of the window.
pub fn picture(window: (u32, u32), shape: (u32, u32)) -> Picture {
    let whole = Picture::whole(window);
    if window.0 == 0 || window.1 == 0 || shape.0 == 0 || shape.1 == 0 {
        return whole;
    }
    let scaled = |by: u32, over: u32, times: u32| {
        // Rounded; at most `times` sides of the window, which the caller's
        // comparison keeps within the window.
        ((u64::from(by) * u64::from(times) + u64::from(over) / 2) / u64::from(over)).max(1) as u32
    };
    if u64::from(window.0) * u64::from(shape.1) >= u64::from(window.1) * u64::from(shape.0) {
        let width = scaled(window.1, shape.1, shape.0).min(window.0);
        let free = window.0 - width;
        if free <= SLACK { whole } else { Picture { left: free / 2, width, ..whole } }
    } else {
        let height = scaled(window.0, shape.0, shape.1).min(window.1);
        let free = window.1 - height;
        if free <= SLACK { whole } else { Picture { top: free / 2, height, ..whole } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: (u32, u32) = (2560, 1440);

    #[test]
    fn a_window_of_the_pictures_shape_is_filled() {
        for window in [(2560, 1440), (3840, 2160), (1280, 720), (1366, 768), (1360, 768), (1749, 984), (1749, 983)] {
            let picture = picture(window, WIDE);
            assert!(picture.fills(window), "{window:?}");
            assert_eq!(picture.bars(window).map(|(l, t, r, b)| (r - l) * (b - t)), [0, 0]);
        }
    }

    #[test]
    fn another_shape_gets_bars_and_the_picture_stays_in_the_middle() {
        let at = |left, top, width, height| Picture { left, top, width, height };
        assert_eq!(picture((5120, 2160), WIDE), at(640, 0, 3840, 2160));
        assert_eq!(picture((3440, 1440), WIDE), at(440, 0, 2560, 1440));
        assert_eq!(picture((2560, 1600), WIDE), at(0, 80, 2560, 1440));
        assert_eq!(picture((1080, 1920), WIDE), at(0, 656, 1080, 608));
        assert_eq!(picture((3840, 2160), (3440, 1440)), at(0, 276, 3840, 1607));
        assert_eq!(picture((3440, 1440), WIDE).bars((3440, 1440)), [(0, 0, 440, 1440), (3000, 0, 3440, 1440)]);
        assert_eq!(picture((2560, 1600), WIDE).bars((2560, 1600)), [(0, 0, 2560, 80), (0, 1520, 2560, 1600)]);
    }

    #[test]
    fn the_bars_and_the_picture_are_the_window_at_every_size() {
        for window in (5..400).flat_map(|w| (5..60).map(move |h| (w * 7, h * 31))) {
            for shape in [WIDE, (3440, 1440), (1, 1), (9, 16)] {
                let p = picture(window, shape);
                assert!(p.width > 0 && p.height > 0);
                assert!(p.left + p.width <= window.0 && p.top + p.height <= window.1, "{window:?} {shape:?}");
                let bars: u32 = p.bars(window).map(|(l, t, r, b)| (r - l) * (b - t)).iter().sum();
                assert_eq!(bars + p.width * p.height, window.0 * window.1, "{window:?} {shape:?}");
            }
        }
    }

    #[test]
    fn a_place_counts_from_the_pictures_corner() {
        let p = picture((3440, 1440), WIDE);
        assert_eq!(p.place((440, 0)), (0, 0));
        assert_eq!(p.place((0, 10)), (-440, 10));
        assert_eq!(p.place((3439, 10)), (2999, 10), "beyond the picture's 2560");
    }

    #[test]
    fn nothing_to_place_is_the_window() {
        assert_eq!(picture((0, 720), WIDE), Picture::whole((0, 720)));
        assert_eq!(picture((1280, 720), (0, 0)), Picture::whole((1280, 720)));
        assert!(picture((u32::MAX, 1), (1, u32::MAX)).width >= 1);
    }
}
