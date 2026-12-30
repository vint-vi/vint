use enginehook_seam::sitetable::SiteTable;

use crate::output_size::install::{Row, decode};
use crate::output_size::wide::shape::{self, ANIMATED_LEN};

fn table() -> SiteTable {
    SiteTable::parse(include_str!("../../../../sites/output-size.toml")).expect("the rows parse")
}

fn entry(name: &str) -> enginehook_seam::sitetable::SiteEntry {
    table().sites.iter().find(|s| s.name == name).expect("row").clone()
}

fn refused(mut entry: enginehook_seam::sitetable::SiteEntry, at: usize, byte: u8) -> bool {
    entry.bytes[at] = byte;
    entry.blake3 = blake3::hash(&entry.bytes).to_hex().to_string();
    decode(&entry).is_err_and(|r| r.name() == "output-size-site-row")
}

#[test]
fn the_apply_stores_width_over_height_where_the_camera_load_is_pointed() {
    let store = entry("device_aspect_store");
    let Ok(Row::DeviceAspect { aspect_rva, .. }) = decode(&store) else { panic!("the store row") };
    assert_eq!(aspect_rva, 0xa94_3960);
    let load = entry("camera_aspect_load");
    let Ok(Row::CameraAspect { rva, getter, .. }) = decode(&load) else { panic!("the load row") };
    // The same nine bytes with the operand of the device's aspect.
    assert_eq!(getter.reading(rva, aspect_rva), Some([0xC5, 0xFA, 0x10, 0x05, 0x88, 0x78, 0x20, 0x0A, 0xC3]));
    // Pointed at its own number the function is the title's, byte for byte.
    assert_eq!(getter.reading(rva, 0x6c3_2270).as_ref().map(|b| &b[..]), Some(&load.bytes[..]));
    // An address out of a rel32's reach has no bytes.
    assert_eq!(getter.reading(rva, usize::MAX >> 1), None);
}

#[test]
fn the_animated_camera_keeps_its_angle_by_one_byte() {
    let step = entry("animated_fov_aspect");
    let Ok(Row::AnimatedFov { aspect_rva, new, .. }) = decode(&step) else { panic!("the step row") };
    assert_eq!(aspect_rva, 0x73c0d0, "it asks the aspect the load row changes");
    let changed: Vec<usize> = (0..ANIMATED_LEN).filter(|&i| new[i] != step.bytes[i]).collect();
    assert_eq!((changed, new[16], new[17]), (vec![16], 0xEB, 0x15), "jne +15h becomes jmp +15h");
}

#[test]
fn rows_of_another_shape_are_refused() {
    // The store: another first call, no division, a store from another register.
    for (at, byte) in [(1, 0x24), (15, 0xC2), (21, 0x0D)] {
        assert!(refused(entry("device_aspect_store"), at, byte), "store byte {at}");
    }
    // The load: another register, another operand, no return.
    for (at, byte) in [(3, 0x0D), (4, 0x99), (8, 0x90)] {
        assert!(refused(entry("camera_aspect_load"), at, byte), "load byte {at}");
    }
    // The step: a call elsewhere, je for jne, a branch of another length, a
    // multiply by another register.
    for (at, byte) in [(1, 0xA7), (10, 0xBE), (16, 0x74), (17, 0x16), (23, 0x11), (30, 0x05), (38, 0xF9)] {
        assert!(refused(entry("animated_fov_aspect"), at, byte), "step byte {at}");
    }
    assert_eq!(shape::animated(0x4163225, &[0x90; ANIMATED_LEN - 1], [0, 0, 0]), None);
}

#[test]
fn sixteen_by_nine_outputs_divide_to_the_titles_own_constant() {
    // What the camera code read before (the image's f32 16/9) is what the
    // device's aspect holds at every 16:9 size the settings offer, and at the
    // title's own modes: the picture of a 16:9 screen is the same bits.
    let title = f32::from_le_bytes([0x39, 0x8E, 0xE3, 0x3F]);
    for (w, h) in [(1280u32, 720u32), (1664, 936), (1920, 1080), (2560, 1440), (3840, 2160), (5120, 2880)] {
        assert_eq!((w as f32 / h as f32).to_bits(), title.to_bits(), "{w}x{h}");
    }
    assert!((3440.0f32 / 1440.0).to_bits() != title.to_bits());
}
