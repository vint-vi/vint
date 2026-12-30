use super::*;

#[test]
fn the_structure_matches_the_sdk() {
    assert_eq!(std::mem::size_of::<ApiDataV1>(), 32);
    assert_eq!(std::mem::offset_of!(ApiDataV1, control), 16);
    assert_eq!(std::mem::offset_of!(ApiDataV1, control_len), 24);
    assert_eq!(std::mem::offset_of!(ApiDataV1, max_fps), 28);
}

#[test]
fn the_modes_are_the_sdk_values() {
    let off = v1(false, 0);
    let on = v1(true, 120);
    assert_eq!((off.size, off.version, off.mode, off.max_fps), (32, 1, 2, 0));
    assert_eq!((on.size, on.version, on.mode, on.max_fps), (32, 1, 1, 120));
    assert!(on.control.is_null() && on.control_len == 0);
}

#[test]
fn off_makes_no_driver_call() {
    assert!(!ACTIVE.load(Ordering::Acquire));
    tick();
    assert!(!limit(Some(60)), "the driver holds nothing");
    assert!(!ACTIVE.load(Ordering::Acquire));
}
