use super::*;

#[test]
fn layouts_have_the_expected_offsets() {
    assert_layout!(ContainerInfo, 48, {
        name: 0, display_name: 8, blob_count: 16, total_size: 24, last_modified: 32, needs_sync: 40,
    });
    assert_layout!(BlobInfo, 16, { name: 0, size: 8 });
}
