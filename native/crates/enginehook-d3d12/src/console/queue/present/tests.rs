//! `PresentX` plane decode: the one- and two-plane shapes the title builds and
//! every named refusal.

use super::*;

/// One plane entry as the engine builds it, with its rectangle, placement and
/// resource list kept alive beside it.
struct Plane {
    bytes: [u8; PLANE_STRIDE],
    _rect: Box<[i32; 4]>,
    _place: Box<[f32; 4]>,
    _list: Box<usize>,
}

fn plane(resources: u32, resource: usize, rect: [i32; 4], color: u32) -> Plane {
    let rect = Box::new(rect);
    let place = Box::new(WHOLE);
    let list = Box::new(resource);
    let mut bytes = [0u8; PLANE_STRIDE];
    bytes[0..8].copy_from_slice(&7u64.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&resources.to_le_bytes());
    bytes[0x10..0x18].copy_from_slice(&(&*list as *const usize as usize).to_le_bytes());
    bytes[0x18..0x20].copy_from_slice(&(rect.as_ptr() as usize).to_le_bytes());
    bytes[0x20..0x28].copy_from_slice(&(place.as_ptr() as usize).to_le_bytes());
    bytes[0x28..0x2C].copy_from_slice(&color.to_le_bytes());
    Plane { bytes, _rect: rect, _place: place, _list: list }
}

fn sdr(resource: usize, width: i32, height: i32) -> Plane {
    plane(1, resource, [0, 0, width, height], 0)
}

fn decode(planes: &[&Plane]) -> Result<PresentPlanes> {
    let mut array = Vec::with_capacity(planes.len() * PLANE_STRIDE);
    for plane in planes {
        array.extend_from_slice(&plane.bytes);
    }
    // SAFETY: live entries with live pointers.
    unsafe { decode_planes(planes.len() as u32, array.as_ptr()) }
}

fn shape(error: Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => panic!("not a named refusal: {other:?}"),
    }
}

#[test]
fn one_sdr_plane_decodes_to_its_token_resource_and_extent() {
    let p = sdr(0x1234_5000, 3840, 2160);
    assert_eq!(
        decode(&[&p]).unwrap(),
        PresentPlanes {
            token: 7,
            colour: HostColour::Sdr709,
            base: PlaneSource { resource: 0x1234_5000, extent: (3840, 2160) },
            overlay: None,
        }
    );
}

#[test]
fn the_game_plane_and_the_ui_plane_decode_in_order() {
    // The shape the old runs recorded on every present: a 2560x1440 game
    // plane under a 3840x2160 UI plane, both on the whole output.
    let game = sdr(0x1000, 2560, 1440);
    let ui = sdr(0x2000, 3840, 2160);
    assert_eq!(
        decode(&[&game, &ui]).unwrap(),
        PresentPlanes {
            token: 7,
            colour: HostColour::Sdr709,
            base: PlaneSource { resource: 0x1000, extent: (2560, 1440) },
            overlay: Some(PlaneSource { resource: 0x2000, extent: (3840, 2160) }),
        }
    );
}

#[test]
fn every_unported_plane_shape_is_named() {
    let p = sdr(0x1000, 64, 64);
    assert_eq!(shape(decode(&[]).unwrap_err()), "present-planes");
    assert_eq!(shape(decode(&[&p, &p, &p]).unwrap_err()), "present-planes");
    // SAFETY: a null array is refused before any read.
    assert_eq!(
        shape(unsafe { decode_planes(1, std::ptr::null()) }.unwrap_err()),
        "present-planes"
    );
    assert_eq!(shape(decode(&[&plane(2, 0x1000, [0, 0, 64, 64], 0)]).unwrap_err()), "present-planes");
    assert_eq!(
        shape(decode(&[&plane(1, 0x1000, [0, 0, 64, 64], 0x02)]).unwrap_err()),
        "present-color-space"
    );
    assert_eq!(shape(decode(&[&sdr(0, 64, 64)]).unwrap_err()), "present-plane-unknown");
    assert_eq!(
        shape(decode(&[&plane(1, 0x1000, [8, 0, 64, 64], 0)]).unwrap_err()),
        "present-extent-mismatch"
    );
    assert_eq!(shape(decode(&[&sdr(0x1000, 0, 64)]).unwrap_err()), "present-extent-mismatch");
}

#[test]
fn the_hdr_arm_decodes_to_the_scene_under_the_ui_plane() {
    // One plane: the display target alone, at 0x0C.
    let game = plane(1, 0x1000, [0, 0, 2560, 1440], 0x0C);
    assert_eq!(
        decode(&[&game]).unwrap(),
        PresentPlanes {
            token: 7,
            colour: HostColour::Hdr10,
            base: PlaneSource { resource: 0x1000, extent: (2560, 1440) },
            overlay: None,
        }
    );
    // Two planes: UI plane first, the display target second at 0x0C.
    let ui = sdr(0x2000, 3840, 2160);
    assert_eq!(
        decode(&[&ui, &game]).unwrap(),
        PresentPlanes {
            token: 7,
            colour: HostColour::Hdr10,
            base: PlaneSource { resource: 0x1000, extent: (2560, 1440) },
            overlay: Some(PlaneSource { resource: 0x2000, extent: (3840, 2160) }),
        }
    );
    // The order the title never builds, and two HDR planes.
    assert_eq!(shape(decode(&[&game, &ui]).unwrap_err()), "present-hdr-plane-order");
    assert_eq!(shape(decode(&[&game, &game]).unwrap_err()), "present-hdr-plane-order");
}

#[test]
fn a_second_plane_of_another_frame_is_named() {
    // Tokens that differ between the planes.
    let mut other = sdr(0x2000, 64, 64);
    other.bytes[0..8].copy_from_slice(&8u64.to_le_bytes());
    assert_eq!(shape(decode(&[&sdr(0x1000, 64, 64), &other]).unwrap_err()), "present-planes");
}

#[test]
fn placement_and_plane_options_are_named() {
    let mut half = sdr(0x1000, 64, 64);
    let place = Box::new([0.0f32, 0.0, 0.5, 1.0]);
    half.bytes[0x20..0x28].copy_from_slice(&(place.as_ptr() as usize).to_le_bytes());
    assert_eq!(shape(decode(&[&half]).unwrap_err()), "present-placement-unported");
    let mut null = sdr(0x1000, 64, 64);
    null.bytes[0x20..0x28].copy_from_slice(&0usize.to_le_bytes());
    assert_eq!(shape(decode(&[&null]).unwrap_err()), "present-placement-unported");
    for at in [0x2C, 0x30, 0x40] {
        let mut option = sdr(0x1000, 64, 64);
        option.bytes[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(shape(decode(&[&option]).unwrap_err()), "present-plane-option-unported");
    }
}

#[test]
fn zero_planes_with_no_array_is_the_release_request() {
    // `PresentX(0, null, null)` at the display-plane change and teardown.
    // SAFETY: a null array is never read.
    assert_eq!(unsafe { decode_present(0, std::ptr::null()) }.unwrap(), PresentRequest::Release);
}

#[test]
fn zero_planes_with_an_array_is_refused() {
    let p = sdr(0x1000, 64, 64);
    // SAFETY: a live entry (never read for count 0).
    let err = unsafe { decode_present(0, p.bytes.as_ptr()) }.unwrap_err();
    assert_eq!(shape(err), "present-planes");
}

#[test]
fn one_or_two_planes_decode_to_the_show_request() {
    let p = sdr(0x1000, 64, 64);
    // SAFETY: a live entry with live pointers.
    let request = unsafe { decode_present(1, p.bytes.as_ptr()) }.unwrap();
    assert_eq!(request, PresentRequest::Show(decode(&[&p]).unwrap()));
    // SAFETY: a null array is refused before it is read.
    assert_eq!(shape(unsafe { decode_present(3, std::ptr::null()) }.unwrap_err()), "present-planes");
}
