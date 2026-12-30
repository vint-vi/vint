use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::tests_host::TestHost;
use super::window::{Recorded, slot_rva};
use super::*;

const ROWS: &str = include_str!("../../sites/device.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn name<T>(result: Result<T, Refusal>) -> &'static str {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(refusal) => refusal.name(),
    }
}

#[test]
fn the_request_shape_is_checked_once() {
    assert!(validate_request(0, 0x20004, 1, &DEVICE_IID).is_ok());
    assert_eq!(name(validate_request(1, 0x20004, 1, &DEVICE_IID)), "device-adapter-arg");
    assert_eq!(name(validate_request(0, 0x20003, 1, &DEVICE_IID)), "device-params-version");
    assert_eq!(name(validate_request(0, 0x20004, 0, &DEVICE_IID)), "device-params-dxr");
    assert_eq!(name(validate_request(0, 0x20004, 1, &[7; 16])), "device-iid");
}

#[test]
fn null_arguments_are_named() {
    let params = [0u8; 0x50];
    let iid = DEVICE_IID;
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the pointers are live or null; null ones are refused first.
    unsafe {
        assert_eq!(name(create(0, std::ptr::null(), &iid, &mut out)), "device-params-null");
        assert_eq!(name(create(0, params.as_ptr(), std::ptr::null(), &mut out)), "device-iid");
        assert_eq!(
            name(create(0, params.as_ptr(), &iid, std::ptr::null_mut())),
            "device-out"
        );
        // A zeroed descriptor is the wrong version.
        assert_eq!(
            name(create(0, params.as_ptr(), &iid, &mut out)),
            "device-params-version"
        );
    }
    assert!(out.is_null(), "nothing was published");
}

#[test]
fn capabilities_are_required_by_name() {
    let ok = Capabilities { gpu_upload: true, binding_tier: 3, raytracing_tier: 11 };
    assert!(check_capabilities(&ok).is_ok());
    assert_eq!(
        name(check_capabilities(&Capabilities { gpu_upload: false, ..ok })),
        "gpu-upload-required"
    );
    assert_eq!(
        name(check_capabilities(&Capabilities { binding_tier: 2, ..ok })),
        "device-binding-tier"
    );
    assert_eq!(
        name(check_capabilities(&Capabilities { raytracing_tier: 10, ..ok })),
        "xdxr-raytracing-tier"
    );
}

#[test]
fn the_staging_shape_is_one_call() {
    let args = (0usize, 0x10000usize, 0x2040_1000u32, 0x283u32, 0x42404u32);
    assert!(validate_staging(args.0, args.1, args.2, args.3, args.4).is_ok());
    assert_eq!(name(validate_staging(0, 0x20000, args.2, args.3, args.4)), "staging-size");
    assert_eq!(name(validate_staging(8, args.1, args.2, args.3, args.4)), "staging-shape");
    assert_eq!(name(validate_staging(0, args.1, 0, args.3, args.4)), "staging-shape");
    assert_eq!(name(validate_staging(0, args.1, args.2, 0, args.4)), "staging-shape");
    assert_eq!(name(validate_staging(0, args.1, args.2, args.3, 4)), "staging-shape");
}

#[test]
fn the_staging_block_is_64k_of_zeroed_read_write_memory() {
    let block = staging_block(0, 0x10000, 0x2040_1000, 0x283, 0x42404).expect("allocated");
    assert!(!block.is_null());
    // SAFETY: committed read-write memory of 64 KiB, released below.
    unsafe {
        assert_eq!((block as *const u8).read(), 0);
        ((block as usize + 0xFFFF) as *mut u8).write(0xA5);
        assert_ne!(VirtualFree(block, 0, MEM_RELEASE), 0);
    }
}

#[test]
fn the_window_records_one_hwnd() {
    let recorded = Recorded::new();
    assert_eq!(recorded.get(), None);
    assert_eq!(name(recorded.record(0)), "window-null");
    recorded.record(0x1234).expect("first");
    recorded.record(0x1234).expect("the same window again");
    assert_eq!(recorded.get(), Some(0x1234));
    assert_eq!(name(recorded.record(0x5678)), "window-second-hwnd");
    assert_eq!(recorded.get(), Some(0x1234));
}

#[test]
fn the_import_slot_is_decoded_from_the_instruction() {
    // `call [rip+0x431b70f]`, 6 bytes.
    assert_eq!(
        slot_rva(0x2478553, &[0xff, 0x15, 0x0f, 0xb7, 0x31, 0x04]),
        Some(0x2478559 + 0x431b70f)
    );
    assert_eq!(slot_rva(0, &[0xe8, 0, 0, 0, 0, 0]), None);
    assert_eq!(slot_rva(0, &[0xff, 0x15, 0, 0, 0]), None);
}

#[test]
fn the_rows_parse_and_every_digest_matches_its_bytes() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    for (seam, count) in [(SEAM, 1), (SEAM_STAGING, 1), (SEAM_WINDOW, 1), (super::marker::SEAM_MARKER, 1), (super::timestamps::SEAM_TIMESTAMPS, 1), (super::update::SEAM_UPDATE_CELL, 1), (super::update::SEAM_UPDATE_READY, 1), (super::labels::SEAM_LABEL_ARRAY, 1)] {
        let rows: Vec<_> = table.by_seam(seam).collect();
        assert_eq!(rows.len(), count, "{seam}");
        for row in rows {
            assert_eq!(row.blake3, blake3::hash(&row.bytes).to_hex().to_string(), "{}", row.name);
        }
    }
    assert!(table.image.is_known());
}

/// A committed buffer standing in for the loaded image, with the rows' bytes
/// written at their RVAs.
struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x05d0_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe {
            VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
        } as usize;
        assert_ne!(base, 0);
        for seam in [SEAM, SEAM_STAGING, SEAM_WINDOW, super::marker::SEAM_MARKER, super::timestamps::SEAM_TIMESTAMPS, super::update::SEAM_UPDATE_CELL, super::update::SEAM_UPDATE_READY, super::fence_wait::SEAM_FENCE_WAIT, super::update::SEAM_UPDATE_INITIAL, super::display_mode::SEAM_DISPLAY_MODE, super::labels::SEAM_LABEL_ARRAY] {
            for row in table.by_seam(seam) {
                let at = base + row.rva.unwrap() as usize;
                // SAFETY: inside the allocation.
                unsafe {
                    std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len())
                };
            }
        }
        // The display-mode query's two stores, as in the exe (their
        // rip-relative targets are the row's data fields).
        for (rva, bytes) in DISPLAY_STORES {
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (base + rva) as *mut u8, bytes.len()) };
        }
        FakeImage { base, len }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

/// `mov byte [rip+d], 0` and `mov [rip+d], rcx` of the display-mode query.
const DISPLAY_STORES: [(usize, [u8; 7]); 2] = [
    (0x2481cb7, [0xc6, 0x05, 0xa2, 0xc9, 0x18, 0x05, 0x00]),
    (0x2481e2f, [0x48, 0x89, 0x0d, 0x9e, 0x1a, 0x4c, 0x08]),
];

#[test]
fn a_display_store_that_misses_its_field_refuses_and_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation: one byte of the refresh store's disp32.
    unsafe { ((image.base + 0x2481e2f + 3) as *mut u8).write(0x9f) };
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &table.image).unwrap_err().name(), "device-site-bytes");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

#[test]
fn a_byte_mismatch_refuses_and_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let last = table.by_seam(SEAM_WINDOW).next().unwrap();
    // SAFETY: inside the allocation.
    unsafe { ((image.base + last.rva.unwrap() as usize + 3) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "device-site-bytes");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

#[test]
fn another_image_refuses_before_reading_the_code() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &other).unwrap_err().name(),
        "device-image-mismatch"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_patches_every_site_and_leaves_the_rest() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes();
    let mut allowed = 0;
    for seam in [SEAM, SEAM_STAGING, SEAM_WINDOW, super::marker::SEAM_MARKER, super::timestamps::SEAM_TIMESTAMPS, super::update::SEAM_UPDATE_CELL, super::update::SEAM_UPDATE_READY, super::fence_wait::SEAM_FENCE_WAIT, super::update::SEAM_UPDATE_INITIAL, super::display_mode::SEAM_DISPLAY_MODE, super::labels::SEAM_LABEL_ARRAY] {
        let row = table.by_seam(seam).next().unwrap();
        let rva = row.rva.unwrap() as usize;
        let new = &after[rva..rva + row.bytes.len()];
        assert_ne!(new, &row.bytes[..], "{} was patched", row.name);
        assert_eq!(new[0], 0xE8, "{}", row.name);
        if row.bytes.len() == 6 {
            assert_eq!(new[5], 0x90, "the window call keeps its length");
        }
        allowed += row.bytes.len();
    }
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(changed <= allowed, "only the rows' windows changed");
}

#[test]
fn a_missing_window_is_named_before_anything_is_created() {
    assert_eq!(name(build(0)), "device-window-missing");
}

#[test]
fn a_title_create_without_the_boots_device_is_named() {
    assert_eq!(name(super::take_opened(true)), "device-not-opened");
}

#[test]
fn the_software_adapter_builds_the_whole_host_and_publishes_the_console_device() {
    let TestHost { owner, window, .. } = &TestHost::new();
    assert!(owner.capabilities().gpu_upload);
    assert!(owner.capabilities().binding_tier >= 3);
    assert_eq!(owner.hwnd(), window.0.0 as usize);
    // Nothing queued: the lane's latency object is signalled.
    // SAFETY: the lane's waitable is live while the owner is.
    let wait = unsafe {
        windows::Win32::System::Threading::WaitForSingleObject(owner.present().waitable(), 0)
    };
    assert_eq!(wait, windows::Win32::Foundation::WAIT_OBJECT_0);
    assert_ne!(owner.console_device(), 0);
    // The fixture's drop checks that the console had one reference, the engine's.
}

#[test]
fn the_marker_block_takes_only_the_engine_shape() {
    use super::marker::{MARKER_ALIGN, MARKER_BYTES, validate_marker};
    assert!(validate_marker(MARKER_BYTES, MARKER_ALIGN).is_ok());
    for (size, align) in [(8, 8), (MARKER_BYTES, 8), (0, MARKER_ALIGN), (MARKER_BYTES + 4, 4)] {
        assert_eq!(validate_marker(size, align).unwrap_err().name(), "marker-block-shape");
    }
}

#[test]
fn a_timestamp_array_is_a_whole_number_of_u64() {
    use super::timestamps::timestamp_count;
    assert_eq!(timestamp_count(8 * 64).unwrap(), 64);
    for bytes in [0, 4, 12] {
        assert_eq!(timestamp_count(bytes).unwrap_err().name(), "timestamp-array-shape");
    }
}

#[test]
fn the_update_cell_takes_only_the_engine_shape() {
    use super::update::{CELL_ALIGN, CELL_BYTES, validate_cell};
    assert!(validate_cell(CELL_BYTES, CELL_ALIGN).is_ok());
    for (size, align) in [(216, 4), (8, 4), (16, 8)] {
        assert_eq!(validate_cell(size, align).unwrap_err().name(), "update-cell-shape");
    }
}

#[test]
fn the_label_array_takes_only_the_engine_shape() {
    use super::labels::{ARRAY_RCX, ARRAY_RDX, validate_array};
    assert!(validate_array(ARRAY_RCX, ARRAY_RDX).is_ok());
    for (rcx, rdx) in [(0x400, 0x80), (0x80, 0x80), (0x400, 0x400), (8, 8)] {
        assert_eq!(validate_array(rcx, rdx).unwrap_err().name(), "label-array-shape");
    }
}

fn fence_wait_stop(fence: *const c_void, callbacks: *const super::fence_wait::Callbacks) -> String {
    let caught = std::panic::catch_unwind(|| super::fence_wait::wait(fence, 7, callbacks));
    let payload = caught.expect_err("the wait stops by name");
    payload
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn a_fence_wait_with_a_context_or_a_foreign_fence_stops_by_name() {
    let pair = super::fence_wait::Callbacks { context: 1, comparator: 0 };
    let line = fence_wait_stop(std::ptr::null(), &pair);
    assert!(line.contains("seam=frame/fence-wait refusal=fence-wait-callbacks"), "{line}");
    let line = fence_wait_stop(std::ptr::null(), std::ptr::null());
    assert!(line.contains("refusal=fence-wait-callbacks"), "{line}");
    let pair = super::fence_wait::Callbacks { context: 0, comparator: 0 };
    let line = fence_wait_stop(std::ptr::null(), &pair);
    assert!(line.contains("refusal=console-fence") && line.contains("value=0x7"), "{line}");
}
