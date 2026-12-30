//! The overlay's own parts: what a present costs is the adapter's test
//! (`title_settings::overlay_cost_tests`), the pictures are the panel's.

use super::MAX_IMAGES;

#[test]
fn every_back_buffer_has_its_place() {
    // A flip chain holds at most this many images.
    assert!(MAX_IMAGES >= 3 && MAX_IMAGES <= 16);
}
