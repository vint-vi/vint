//! The output on a screen wider than 16:9 (`wide_output`): one of the usual
//! 21:9, 12:5 and 32:9 sizes in place of the 16:9 size of
//! `internal_resolution`.
//!
//! Read at the start of the game only: the title makes its interface for the
//! shape it starts with. While a wide size is chosen the output resolution
//! row of the F10 menu shows it and does not step; the upscaler and its
//! render scale change in game as before.

/// The widest scene the title lights: its light list holds the column of a
/// 16-pixel tile in eight bits. A wider scene is dark from this column on, so
/// a wider output is drawn through an upscaler that renders within it.
pub const LIT_WIDTH: u32 = 4096;

/// The wide output, or none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WideOutput {
    /// The 16:9 size of `internal_resolution`.
    #[default]
    Off,
    W2560x1080,
    W3440x1440,
    W3840x1600,
    W3840x1080,
    W5120x1440,
    W5120x2160,
}

impl WideOutput {
    /// Off first, then by shape (21:9, 12:5, 32:9) and size.
    pub const ALL: [WideOutput; 7] = [
        WideOutput::Off,
        WideOutput::W2560x1080,
        WideOutput::W3440x1440,
        WideOutput::W5120x2160,
        WideOutput::W3840x1600,
        WideOutput::W3840x1080,
        WideOutput::W5120x1440,
    ];

    /// The output (and client) extent in pixels; `None` when off.
    pub const fn size(self) -> Option<(u32, u32)> {
        match self {
            WideOutput::Off => None,
            WideOutput::W2560x1080 => Some((2560, 1080)),
            WideOutput::W3440x1440 => Some((3440, 1440)),
            WideOutput::W3840x1600 => Some((3840, 1600)),
            WideOutput::W3840x1080 => Some((3840, 1080)),
            WideOutput::W5120x1440 => Some((5120, 1440)),
            WideOutput::W5120x2160 => Some((5120, 2160)),
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            WideOutput::Off => "off",
            WideOutput::W2560x1080 => "2560x1080",
            WideOutput::W3440x1440 => "3440x1440",
            WideOutput::W3840x1600 => "3840x1600",
            WideOutput::W3840x1080 => "3840x1080",
            WideOutput::W5120x1440 => "5120x1440",
            WideOutput::W5120x2160 => "5120x2160",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            WideOutput::Off => "Off (16:9)",
            WideOutput::W2560x1080 => "2560 x 1080",
            WideOutput::W3440x1440 => "3440 x 1440",
            WideOutput::W3840x1600 => "3840 x 1600",
            WideOutput::W3840x1080 => "3840 x 1080",
            WideOutput::W5120x1440 => "5120 x 1440",
            WideOutput::W5120x2160 => "5120 x 2160",
        }
    }

    /// The choices for a main monitor of `monitor` pixels: off, and the wide
    /// sizes that fit a monitor wider than 16:9. Off alone on a 16:9 or
    /// narrower monitor and when the monitor is not known.
    pub fn offered(monitor: Option<(u32, u32)>) -> Vec<WideOutput> {
        let fits = |v: &WideOutput| match (v.size(), monitor) {
            (None, _) => true,
            (Some((w, h)), Some((mw, mh))) => u64::from(mw) * 9 > u64::from(mh) * 16 && w <= mw && h <= mh,
            (Some(_), None) => false,
        };
        Self::ALL.into_iter().filter(fits).collect()
    }

    /// The wide size that is exactly the monitor's, else off.
    pub fn of_monitor(monitor: Option<(u32, u32)>) -> WideOutput {
        Self::ALL.into_iter().find(|v| v.size().is_some() && v.size() == monitor).unwrap_or(WideOutput::Off)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file;
    use crate::model::{Field, InternalResolution, Settings, Upscaler};

    #[test]
    fn a_wide_monitor_is_offered_the_wide_sizes_that_fit_it() {
        use WideOutput::*;
        assert_eq!(WideOutput::offered(Some((3440, 1440))), [Off, W2560x1080, W3440x1440]);
        assert_eq!(WideOutput::offered(Some((5120, 1440))), [Off, W2560x1080, W3440x1440, W3840x1080, W5120x1440]);
        assert_eq!(WideOutput::offered(Some((3840, 1600))), [Off, W2560x1080, W3440x1440, W3840x1600, W3840x1080]);
        assert_eq!(WideOutput::offered(Some((5120, 2160))).len(), 7);
        for sixteen_nine in [Some((2560, 1440)), Some((3840, 2160)), Some((1920, 1200)), None] {
            assert_eq!(WideOutput::offered(sixteen_nine), [Off], "{sixteen_nine:?}");
        }
        assert_eq!(WideOutput::of_monitor(Some((3440, 1440))), W3440x1440);
        assert_eq!(WideOutput::of_monitor(Some((3840, 2160))), Off);
        assert_eq!(WideOutput::of_monitor(Some((3441, 1440))), Off, "only a size of the list");
        assert_eq!(WideOutput::of_monitor(None), Off);
    }

    #[test]
    fn off_is_the_default_and_leaves_every_size_as_it_was() {
        let settings = Settings::default();
        assert_eq!(settings.wide, WideOutput::Off);
        for internal in InternalResolution::ALL {
            let settings = Settings { internal, upscaler: Upscaler::Temporal, ..Settings::default() };
            assert_eq!(settings.output_size(), internal.size());
        }
        // A file without the key, and one that says off, are the same settings.
        assert_eq!(file::parse("wide_output = off"), file::parse(""));
        assert!(file::render(&settings).contains("\nwide_output = off\n"));
    }

    #[test]
    fn a_wide_size_is_the_output_and_the_render_size_follows_it() {
        let wide = file::parse("wide_output = 3440x1440\nupscaler = fsr\nrender_scale = 67").expect("parsed");
        assert_eq!((wide.wide, wide.output_size()), (WideOutput::W3440x1440, (3440, 1440)));
        assert_eq!(wide.render_size(), crate::model::fsr4_render((3440, 1440), 67));
        assert_eq!(file::parse(&file::render(&wide)).as_ref(), Ok(&wide), "written and read back");
        assert!(file::parse("wide_output = 3000x1000").is_err());
        // The menu's row shows the size and does not step.
        let mut stepped = wide.clone();
        stepped.step(Field::Internal, true);
        assert_eq!(stepped, wide);
        assert_eq!(crate::layout::value_text(&wide, Field::Internal), "3440 x 1440");
    }

    #[test]
    fn a_scene_wider_than_the_title_lights_goes_through_an_upscaler() {
        let at = |wide, upscaler, render_scale| Settings { wide, upscaler, render_scale, ..Settings::default() };
        // 3840 wide is drawn without one, as 3840x2160 is.
        assert!(at(WideOutput::W3840x1600, Upscaler::Native, 100).drawable());
        assert!(at(WideOutput::W3840x1080, Upscaler::Native, 100).drawable());
        // 5120 wide: 77 % renders 3942 wide, 100 % does not fit.
        for wide in [WideOutput::W5120x1440, WideOutput::W5120x2160] {
            assert!(!at(wide, Upscaler::Native, 100).drawable());
            assert!(!at(wide, Upscaler::Temporal, 100).drawable());
            assert!(at(wide, Upscaler::Temporal, 77).drawable());
            assert!(at(wide, Upscaler::Rockstar, 67).drawable());
            // Stepping the upscaler passes over what cannot be drawn, and a
            // file that asks for it gets the title's own upscaler: the size,
            // which only a new start can change, stays.
            let mut stepped = at(wide, Upscaler::Temporal, 77);
            stepped.step(Field::RenderScale, false);
            assert!(stepped.drawable() && stepped.wide == wide);
            let read = file::parse(&format!("wide_output = {}\nupscaler = native", wide.key())).expect("parsed");
            assert_eq!((read.wide, read.upscaler), (wide, Upscaler::Rockstar));
        }
        // The 16:9 rule is as it was: 5120x2880 at 77 % renders 3942 wide.
        let five = Settings { internal: InternalResolution::P2880, upscaler: Upscaler::Temporal, render_scale: 77, ..Settings::default() };
        assert!(five.drawable());
    }
}
