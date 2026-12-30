// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The counter's keys in the file and its rows on the overlay page.

use crate::file::{self, FileError};
use crate::layout;
use crate::menu::Tab;
use crate::model::{Applies, Field, PerfOverlay, Settings};

#[test]
fn an_older_file_keeps_its_counter() {
    use crate::hud::{Corner, Size};
    // An older compact setting now selects the VINT compact panel.
    let old = file::parse("perf_overlay = compact\noverlay_scale = 3").expect("an older file");
    assert_eq!((old.perf_overlay, old.perf_overlay.backed()), (PerfOverlay::Compact, true));
    assert_eq!((old.overlay_corner, old.counter_size, old.overlay_scale), (Corner::TopLeft, Size::Large, 3), "one size was for both");
    let full = file::parse("perf_overlay = full\noverlay_scale = 1").expect("an older file");
    assert_eq!((full.perf_overlay, full.counter_size), (PerfOverlay::Full, Size::Small));
    assert_eq!(file::parse("perf_overlay = off").map(|s| s.perf_overlay), Ok(PerfOverlay::Off));
    // Its own key wins, wherever it stands in the file.
    let new = file::parse("counter_size = small\noverlay_scale = 3\noverlay_corner = bottom_right\nperf_overlay = fps").expect("a file");
    assert_eq!((new.perf_overlay, new.overlay_corner, new.counter_size, new.overlay_scale), (PerfOverlay::Compact, Corner::BottomRight, Size::Small, 3));
    assert!(file::render(&new).contains("perf_overlay = compact\n"));
    // No file: compact, top left, medium.
    let default = Settings::default();
    assert_eq!((default.perf_overlay, default.overlay_corner, default.counter_size), (PerfOverlay::Compact, Corner::TopLeft, Size::Medium));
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
    assert_eq!(levels, ["Off", "Compact", "Expanded"]);
    settings.step(Field::CounterSize, true);
    assert_eq!((layout::value_text(&settings, Field::CounterSize), settings.overlay_scale), ("Large", 2), "the menu's text keeps its size");
    settings.reset(Field::CounterSize);
    assert_eq!(settings.counter_size, crate::hud::Size::Medium);
}

#[test]
fn vint_opacity_defaults_and_persists_as_whole_percent() {
    assert_eq!(file::parse("").unwrap().overlay_opacity, 80);
    for value in [0, 37, 80, 100] {
        let settings = file::parse(&format!("overlay_opacity = {value}")).unwrap();
        assert_eq!(settings.overlay_opacity, value);
        assert_eq!(file::parse(&file::render(&settings)), Ok(settings));
    }
    for bad in ["101", "-1", "80.5", ""] {
        assert!(file::parse(&format!("overlay_opacity = {bad}")).is_err());
    }
}
