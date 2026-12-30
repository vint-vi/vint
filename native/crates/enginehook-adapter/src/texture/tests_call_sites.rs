//! The CPU-address rows' stop: row lookup by return address and the fields
//! that name the texture.

use super::call_sites::{site_name, stop_at_call};

#[test]
fn site_name_matches_the_call_before_the_return() {
    let names = vec![(0x1fe2ec5, "cpu_texel_reader_141fe2e30".to_owned()), (0x43c4e87, "page_out".to_owned())];
    assert_eq!(site_name(&names, 0x1fe2eca), Some("cpu_texel_reader_141fe2e30"));
    assert_eq!(site_name(&names, 0x43c4e8c), Some("page_out"));
    assert_eq!(site_name(&names, 0x1fe2ec5), None);
    assert_eq!(site_name(&names, 3), None);
}

#[test]
fn stop_names_the_texture_it_was_asked_about() {
    let caught = std::panic::catch_unwind(|| stop_at_call(super::CPU_TEXEL_READER_UNPORTED, 0x1234_5678, 0x2_0000_1000));
    let text = caught
        .err()
        .and_then(|e| e.downcast_ref::<String>().cloned())
        .expect("a stop panics with its line");
    assert!(text.contains("refusal=texture-cpu-texel-reader-unported"), "{text}");
    assert!(text.contains("resource=0x200001000"), "{text}");
    assert!(text.contains("source=0x12345678"), "{text}");
    assert!(text.contains("row=") && text.contains("returns_to=") && text.contains("caller="), "{text}");
}

#[test]
fn a_create_stop_names_the_title_frames_above_the_funnel() {
    use enginehook_contract::refusal::Value;
    let caught = std::panic::catch_unwind(|| {
        super::call_sites::stop_located(super::CPU_WRITE_ENGINE_MEMORY, &[("format", Value::U(61))])
    });
    let text = caught
        .err()
        .and_then(|e| e.downcast_ref::<String>().cloned())
        .expect("a stop panics with its line");
    assert!(text.contains("seam=create/texture"), "{text}");
    assert!(text.contains("refusal=texture-cpu-write-engine-memory-unported"), "{text}");
    assert!(text.contains("format=61"), "{text}");
    // No title image is registered in a unit test: both frames are `-`.
    assert!(text.contains("returns_to=") && text.contains("caller="), "{text}");
}
