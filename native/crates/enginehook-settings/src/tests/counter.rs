//! The counter's keys in the file and its rows on the overlay page.

use crate::file::{self, FileError};
use crate::layout;
use crate::menu::Tab;
use crate::model::{Applies, Field, PerfOverlay, Settings};

#[test]
fn an_older_file_keeps_its_counter() {
    use crate::hud::{Corner, Level, Size};
    // The small counter of before the levels is the one with the frame's time.
    let old = file::parse("perf_overlay = compact\noverlay_scale = 3").expect("an older file");
    assert_eq!((old.perf_overlay, old.perf_overlay.counter()), (PerfOverlay::Compact, Some(Level::Details)));
    assert_eq!((old.overlay_corner, old.counter_size, old.overlay_scale), (Corner::TopLeft, Size::Large, 3), "one size was for both");
    let full = file::parse("perf_overlay = full\noverlay_scale = 1").expect("an older file");
    assert_eq!((full.perf_overlay, full.counter_size), (PerfOverlay::Full, Size::Small));
    assert_eq!(file::parse("perf_overlay = off").map(|s| s.perf_overlay), Ok(PerfOverlay::Off));
    // Its own key wins, wherever it stands in the file.
    let new = file::parse("counter_size = small\noverlay_scale = 3\noverlay_corner = bottom_right\nperf_overlay = fps").expect("a file");
    assert_eq!((new.perf_overlay, new.overlay_corner, new.counter_size, new.overlay_scale), (PerfOverlay::Fps, Corner::BottomRight, Size::Small, 3));
    // No file: frames a second alone, top left, medium.
    let default = Settings::default();
    assert_eq!((default.perf_overlay, default.overlay_corner, default.counter_size), (PerfOverlay::Fps, Corner::TopLeft, Size::Medium));
    assert_eq!(file::parse(""), Ok(default));
    for bad in ["overlay_corner = middle", "counter_size = 2", "perf_overlay = tiny"] {
        assert!(matches!(file::parse(bad), Err(FileError::BadValue { .. })), "{bad}");
    }
}

#[test]
fn the_overlay_page_has_the_counters_rows() {
    let rows = Tab::Overlay.own_rows();
    for field in [Field::PerfOverlay, Field::OverlayCorner, Field::CounterSize, Field::OverlayScale] {
        assert!(rows.contains(&field), "{field:?}");
        assert_eq!(field.applies(), Applies::Now);
        assert_ne!(layout::label_text(field), "?");
        assert!(!layout::about_text(&Settings::default(), field).is_empty());
    }
    let mut settings = Settings::default();
    let mut seen = Vec::new();
    for _ in 0..4 {
        seen.push(layout::value_text(&settings, Field::OverlayCorner));
        settings.step(Field::OverlayCorner, true);
    }
    assert_eq!(seen, ["Top left", "Top right", "Bottom left", "Bottom right"]);
    assert_eq!(settings.overlay_corner, crate::hud::Corner::TopLeft, "round");
    let levels: Vec<&str> = settings.choices(Field::PerfOverlay).iter().map(|s| layout::value_text(s, Field::PerfOverlay)).collect();
    assert_eq!(levels, ["Off", "FPS only", "Compact", "Full"]);
    settings.step(Field::CounterSize, true);
    assert_eq!((layout::value_text(&settings, Field::CounterSize), settings.overlay_scale), ("Large", 2), "the menu's text keeps its size");
    settings.reset(Field::CounterSize);
    assert_eq!(settings.counter_size, crate::hud::Size::Medium);
}
