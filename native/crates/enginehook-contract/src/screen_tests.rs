use super::*;

fn filled(rgb: [u8; 3]) -> Box<[u8; BYTES]> {
    let mut px = Box::new([255u8; BYTES]);
    for p in px.chunks_exact_mut(4) {
        p[..3].copy_from_slice(&rgb);
    }
    px
}

#[test]
fn a_black_screen_is_black_and_a_fixed_colour_is_flat() {
    let black = filled([0, 0, 0]);
    assert_eq!(stats(&black, None).class, Class::Black);
    let grey = filled([128, 128, 128]);
    let s = stats(&grey, None);
    assert_eq!(s.class, Class::Flat);
    assert_eq!((s.lit, s.colours), (1000, 1));
}

#[test]
fn an_image_is_content_and_a_changed_one_is_animating() {
    let mut image = filled([0, 0, 0]);
    for (i, p) in image.chunks_exact_mut(4).enumerate() {
        p[0] = (i * 7) as u8;
        p[1] = (i * 13) as u8;
        p[2] = (i * 3) as u8;
    }
    let s = stats(&image, Some(&image));
    assert_eq!(s.class, Class::Content);
    assert_eq!(s.change, 0);
    let shifted = filled([200, 30, 30]);
    let moved = stats(&shifted, Some(&image));
    assert_eq!(moved.class, Class::Animating, "a change over 1% wins over a flat colour");
    assert!(moved.change > 10);
}

#[test]
fn the_png_has_its_chunks_and_a_valid_crc() {
    let px = filled([10, 20, 30]);
    let png = png(&px[..], WIDTH as u32, HEIGHT as u32);
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[12..16], b"IHDR");
    // IHDR CRC over type + data.
    let crc = u32::from_be_bytes(png[29..33].try_into().unwrap());
    assert_eq!(crc, crc32(&[&png[12..29]]));
    assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    // The known CRC of an empty IEND chunk.
    assert_eq!(&png[png.len() - 4..], &[0xAE, 0x42, 0x60, 0x82]);
}
