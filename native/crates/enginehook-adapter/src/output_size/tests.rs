use std::ffi::c_void;

use enginehook_seam::sitetable::{ImageIdentity, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{Row, SCALES_ENTRY, authored_size, call_target, decode};
use super::*;

const ROWS: &str = include_str!("../../sites/output-size.toml");
/// The image bytes: f32 1/3840, 1/2160.
const RECIPROCALS: [u8; 8] = [0x89, 0x88, 0x88, 0x39, 0xd6, 0xb9, 0xf2, 0x39];

const TECHNIQUE: Technique = Technique { scene_at: 0x90, output_at: 0x94, title_scale: 0x3f2a_aaab };

pub(super) fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

pub(super) fn by_name<'a>(table: &'a SiteTable, name: &str) -> &'a enginehook_seam::sitetable::SiteEntry {
    table.sites.iter().find(|s| s.name == name).unwrap()
}

pub(super) fn identity(table: &SiteTable) -> ImageIdentity {
    ImageIdentity { blake3: table.image.blake3.clone(), sha256: table.image.sha256.clone(), size: table.image.size }
}

#[test]
fn the_rows_parse_and_name_the_apply_the_scale_and_the_ui_layout() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), 29);
    let Row::Apply { rva, bytes, apply_rva, width_at, height_at, flag_at, size_at } = decode(&table.sites[0]).unwrap() else {
        panic!("first row is the apply call")
    };
    assert_eq!((rva, apply_rva, width_at, height_at), (0x1d71397, 0x22434a0, 0x204, 0x208));
    assert_eq!((flag_at, size_at), (0x1e8, 0x1ec));
    assert_eq!(call_target(rva, bytes), Some(0x22434a0));
    let Row::Scales { rva, technique, .. } = decode(&table.sites[1]).unwrap() else { panic!("second row is the scales") };
    assert_eq!(rva, 0x28f1e70);
    assert_eq!(technique, TECHNIQUE);
    let Row::RootBlock { flag_at, size_at, .. } = decode(by_name(&table, "ui_root_block")).unwrap() else { panic!() };
    assert_eq!((flag_at, size_at), (0x1e8, 0x1ec));
    let Row::Layout { constants_rva, authored, .. } = decode(by_name(&table, "ui_layout_scale")).unwrap() else { panic!() };
    assert_eq!((constants_rva, authored), (0x615a600, (3840, 2160)));
}

#[test]
fn a_call_to_another_function_or_a_wrong_immediate_is_refused() {
    let mut table = table();
    table.sites[0].bytes = vec![0xE8, 0x05, 0x21, 0x4D, 0x00];
    assert!(decode(&table.sites[0]).is_err());
    let mut table = self::table();
    // Another immediate, a call elsewhere, a max over another field, a store
    // of another instruction, a store over the scene scale, another end.
    let row = table.sites.remove(1);
    for (at, byte) in [(17, 0x3E), (19, 0x7A), (27, 0x98), (34, 0x87), (35, 0x90), (44, 0x90)] {
        let mut scales = row.clone();
        scales.bytes[at] = byte;
        scales.blake3 = blake3::hash(&scales.bytes).to_hex().to_string();
        assert!(decode(&scales).is_err(), "byte {at}");
    }
    assert!(decode(&row).is_ok());
}

#[test]
fn the_rockstar_choice_keeps_the_titles_scale_and_others_draw_at_the_output() {
    use enginehook_settings::model::Upscaler;
    assert_eq!(scene_of(Upscaler::Native), Scene::Output);
    assert_eq!(scene_of(Upscaler::Temporal), Scene::Output);
    assert_eq!(scene_of(Upscaler::Rockstar), Scene::Title);
}

#[test]
fn other_block_reads_or_layout_targets_are_refused() {
    let table = table();
    // The flag load of another register, a height read not at width + 4.
    let mut block = by_name(&table, "ui_root_block").clone();
    block.bytes[1] = 0x8B;
    assert!(decode(&block).is_err());
    let mut block = by_name(&table, "ui_root_block").clone();
    block.bytes[29] = 0xF4;
    assert!(decode(&block).is_err());
    let mut layout = by_name(&table, "ui_layout_scale").clone();
    layout.bytes[4] = 0xAF;
    assert!(decode(&layout).is_err());
}

#[test]
fn the_authored_size_must_match_the_titles_reciprocals() {
    assert_eq!(authored_size((3840, 2160), [1.0 / 3840.0, 1.0 / 2160.0]), Ok((3840, 2160)));
    let refused = authored_size((3840, 2160), [1.0 / 1920.0, 1.0 / 2160.0]).unwrap_err();
    assert_eq!(refused.name(), "output-size-ui-layout-constants");
    assert!(authored_size((0, 2160), [0.0, 1.0 / 2160.0]).is_err());
}

#[test]
fn the_output_is_the_scaled_client_and_an_empty_output_is_refused() {
    assert_eq!(output_size((2560, 1440)), Ok((2560, 1440)));
    // No client chosen in this process: the title's own.
    assert_eq!(output_size(enginehook_contract::display::client()), Ok((2560, 1440)));
    assert_eq!(output_size((0, 1440)).unwrap_err().name(), "output-size-empty");
    assert_eq!(output_size((2560, 0)).unwrap_err().name(), "output-size-empty");
}

#[test]
fn the_size_lands_in_the_settings_fields_only() {
    let mut block = vec![0xAAu8; 0x400];
    block[0x204..0x208].copy_from_slice(&3840u32.to_le_bytes());
    block[0x208..0x20C].copy_from_slice(&2160u32.to_le_bytes());
    // SAFETY: a 0x400-byte block covers both fields.
    let before = unsafe { write_size(block.as_mut_ptr(), 0x204, 0x208, (2560, 1440)) };
    assert_eq!(before, (3840, 2160));
    assert_eq!(u32::from_le_bytes(block[0x204..0x208].try_into().unwrap()), 2560);
    assert_eq!(u32::from_le_bytes(block[0x208..0x20C].try_into().unwrap()), 1440);
    assert!(block[..0x204].iter().chain(&block[0x20C..]).all(|&b| b == 0xAA));
}

#[test]
fn the_legacy_ui_lands_in_its_three_fields_only() {
    let mut block = vec![0xAAu8; 0x400];
    block[0x1e8] = 0;
    let legacy = Legacy { flag_at: 0x1e8, size_at: 0x1ec, size: (3840, 2160) };
    // SAFETY: a 0x400-byte block covers the fields.
    let (flag, size) = unsafe { write_legacy(block.as_mut_ptr(), &legacy) };
    assert_eq!((flag, size), (0, (0xAAAA_AAAA, 0xAAAA_AAAA)));
    assert_eq!(block[0x1e8], 1);
    assert_eq!(u32::from_le_bytes(block[0x1ec..0x1f0].try_into().unwrap()), 3840);
    assert_eq!(u32::from_le_bytes(block[0x1f0..0x1f4].try_into().unwrap()), 2160);
    assert!(block[..0x1e8].iter().chain(&block[0x1e9..0x1ec]).chain(&block[0x1f4..]).all(|&b| b == 0xAA));
}

#[test]
fn the_boot_mode_gives_the_rate_and_not_the_size() {
    let table = table();
    let row = by_name(&table, "boot_mode_copy");
    let Row::ModeCopy { rva, new, .. } = decode(row).unwrap() else { panic!() };
    assert_eq!(rva, 0x1e0fd2c);
    // `mov rax, [rax+8]; mov [rsi+11Ch], rax; nop`: the rate after the size at 0x114.
    assert_eq!(new, [0x48, 0x8B, 0x40, 0x08, 0x48, 0x89, 0x86, 0x1C, 0x01, 0x00, 0x00, 0x90]);
    // Another source register form, another destination field.
    for (at, byte) in [(3, 0x01), (7, 0x87), (8, 0x18)] {
        let mut other = row.clone();
        other.bytes[at] = byte;
        assert!(decode(&other).is_err(), "byte {at}");
    }
}

#[test]
fn a_table_without_the_boot_mode_row_is_refused_and_patches_nothing() {
    let mut table = table();
    let image = FakeImage::new(&table);
    table.sites.retain(|s| s.name != "boot_mode_copy");
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &identity(&table)).unwrap_err().name(), "output-size-site-row");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_table_without_a_shape_row_or_with_the_camera_asking_another_load_is_refused() {
    for name in ["device_aspect_store", "camera_aspect_load", "animated_fov_aspect"] {
        let mut table = table();
        let image = FakeImage::new(&table);
        table.sites.retain(|s| s.name != name);
        let before = image.bytes().to_vec();
        assert_eq!(install_table(&table, image.base, &identity(&table)).unwrap_err().name(), "output-size-site-row", "{name}");
        assert_eq!(image.bytes(), &before[..]);
    }
    // The animated camera must ask the function the load row changes.
    let mut table = table();
    let image = FakeImage::new(&table);
    let load = table.sites.iter_mut().find(|s| s.name == "camera_aspect_load").unwrap();
    load.rva = Some(0x73c0e0);
    // Its operand still reaches the cached aspect from the new place.
    load.bytes[4..8].copy_from_slice(&(0x6c3_2270i32 - (0x73c0e0 + 8)).to_le_bytes());
    load.blake3 = blake3::hash(&load.bytes).to_hex().to_string();
    let image2 = FakeImage::new(&table);
    assert_eq!(install_table(&table, image2.base, &identity(&table)).unwrap_err().name(), "output-size-site-row");
    drop(image);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_installed_boot_copy_keeps_an_output_no_title_mode_has() {
    let table = table();
    let Row::ModeCopy { new, .. } = decode(by_name(&table, "boot_mode_copy")).unwrap() else { panic!() };
    for output in [(5120u32, 2880u32), (3440, 1440), (5120, 1440), (2560, 1440)] {
        let mut block = [0u32; 0x130 / 4];
        (block[0x114 / 4], block[0x118 / 4]) = output;
        let mode = [3840u32, 2160, 60, 1];
        // `push rsi; mov rsi, rdx; mov rax, rcx; <new>; pop rsi; ret`.
        let mut code = vec![0x56, 0x48, 0x89, 0xD6, 0x48, 0x89, 0xC8];
        code.extend_from_slice(&new);
        code.extend_from_slice(&[0x5E, 0xC3]);
        // SAFETY: a fresh executable page holding the leaf function above; it
        // reads the mode's 16 bytes and writes inside `block`.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
            assert!(!page.is_null());
            std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast::<u8>(), code.len());
            let run: extern "system" fn(*const u32, *mut u32) = std::mem::transmute(page);
            run(mode.as_ptr(), block.as_mut_ptr());
            VirtualFree(page, 0, MEM_RELEASE);
        }
        assert_eq!(&block[0x114 / 4..0x124 / 4], &[output.0, output.1, 60, 1]);
        assert!(block[..0x114 / 4].iter().chain(&block[0x124 / 4..]).all(|&v| v == 0));
    }
}

pub(super) struct FakeImage {
    pub(super) base: usize,
    len: usize,
}

impl FakeImage {
    pub(super) fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0616_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len()) };
        }
        // The layout reciprocals the image carries. SAFETY: inside the allocation.
        unsafe { std::ptr::copy_nonoverlapping(RECIPROCALS.as_ptr(), (base + 0x615a600) as *mut u8, 8) };
        FakeImage { base, len }
    }

    pub(super) fn bytes(&self) -> &[u8] {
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

#[test]
fn a_byte_mismatch_refuses_and_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + 0x28f1e78 + 7) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &identity(&table)).unwrap_err().name(), "output-size-site-bytes");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn another_image_refuses_before_reading_the_code() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = identity(&table);
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &other).unwrap_err().name(), "output-size-image-mismatch");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn other_layout_constants_refuse_before_any_write() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation: 1/3840 becomes 1/1920.
    unsafe { ((image.base + 0x615a600) as *mut f32).write_unaligned(1.0 / 1920.0) };
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &identity(&table)).unwrap_err().name(),
        "output-size-ui-layout-constants"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_redirects_the_call_replaces_the_scales_and_leaves_the_read_rows() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.base, &identity(&table)).expect("installed");
    let call = &image.bytes()[0x1d71397..0x1d71397 + 5];
    assert_eq!(call[0], 0xE8);
    assert_ne!(call, &[0xE8, 0x04, 0x21, 0x4D, 0x00]);
    let scales = &image.bytes()[0x28f1e70..0x28f1e70 + 45];
    assert_eq!((scales[0], &scales[5..8]), (0xE9, &[0xCC; 3][..]), "the entry jumps to the hook");
    assert_eq!(scales[8..], by_name(&table, "technique_scales").bytes[SCALES_ENTRY.len()..]);
    let mode = &image.bytes()[0x1e0fd2c..0x1e0fd2c + 12];
    assert_eq!(mode, &[0x48, 0x8B, 0x40, 0x08, 0x48, 0x89, 0x86, 0x1C, 0x01, 0x00, 0x00, 0x90]);
    let targets = &image.bytes()[0x21b9a24..0x21b9a24 + 5];
    assert!(targets[0] == 0xE8 && targets != &by_name(&table, "display_targets_call").bytes[..]);
    let mask = &image.bytes()[0x28f3b30..0x28f3b30 + 5];
    assert!(mask[0] == 0xE8 && mask != &by_name(&table, "mask_copy_call").bytes[..]);
    // The camera code's aspect is the device's; the animated camera's branch is always taken.
    assert_eq!(&image.bytes()[0x73c0d0..0x73c0d0 + 9], &[0xC5, 0xFA, 0x10, 0x05, 0x88, 0x78, 0x20, 0x0A, 0xC3]);
    let step = &image.bytes()[0x4163225..0x4163225 + 39];
    assert_eq!((step[16], &step[..16], &step[17..]), (0xEB, &by_name(&table, "animated_fov_aspect").bytes[..16], &by_name(&table, "animated_fov_aspect").bytes[17..]));
    for name in
        ["ui_root_block", "ui_layout_scale", "current_settings_call", "display_targets_choice", "display_targets_count", "device_aspect_store", "mask_upscale_pass"]
    {
        let row = by_name(&table, name);
        let rva = row.rva.unwrap() as usize;
        assert_eq!(&image.bytes()[rva..rva + row.bytes.len()], &row.bytes[..]);
    }
}

#[test]
fn the_size_query_reads_the_taken_scene() {
    let mut object = vec![0xAAu8; 0x200];
    let read = |object: &[u8], at: usize| f32::from_le_bytes(object[at..at + 4].try_into().unwrap());
    for (scene, scale) in [(Scene::Output, 1.0), (Scene::Title, 2.0 / 3.0), (Scene::Output, 1.0)] {
        // SAFETY: the object covers both fields.
        unsafe { write_scales(object.as_mut_ptr(), &TECHNIQUE, scene_bits(scene, &TECHNIQUE)) };
        assert_eq!((read(&object, 0x90), read(&object, 0x94)), (scale, 1.0));
    }
    assert!(object[..0x90].iter().chain(&object[0x98..]).all(|&b| b == 0xAA));
}

#[test]
fn below_the_output_size_the_mask_ends_in_the_titles_upscale_pass() {
    let table = table();
    let Row::MaskCopy { rva, copy_rva, .. } = decode(by_name(&table, "mask_copy_call")).unwrap() else { panic!() };
    let Row::MaskUpscale { rva: upscale, copy_rva: tail, .. } = decode(by_name(&table, "mask_upscale_pass")).unwrap() else { panic!() };
    assert_eq!((rva, copy_rva, upscale, tail), (0x28f3b30, 0x28f1360, 0x28f0d50, 0x28f1360));
    let pass = MaskPass { copy: copy_rva, upscale };
    assert_eq!(mask_end(scene_bits(Scene::Output, &TECHNIQUE), &pass), copy_rva);
    assert_eq!(mask_end(scene_bits(Scene::Title, &TECHNIQUE), &pass), upscale);
    // Another entry, another first call, another tail.
    for at in [0, 9, 22] {
        let mut row = by_name(&table, "mask_upscale_pass").clone();
        row.bytes[at] ^= 0x01;
        row.blake3 = blake3::hash(&row.bytes).to_hex().to_string();
        assert!(decode(&row).is_err(), "byte {at}");
    }
}

#[test]
fn the_display_target_rows_name_the_titles_functions_and_globals() {
    let table = table();
    let row = |name| decode(by_name(&table, name)).unwrap();
    assert!(matches!(row("current_settings_call"), Row::CurrentSettings { rva: 0x26192b5, target_rva: 0x504c1b0, .. }));
    assert!(matches!(row("display_targets_call"), Row::TargetsCall { rva: 0x21b9a24, target_rva: 0x248d810, .. }));
    assert!(matches!(
        row("display_targets_choice"),
        Row::TargetsChoice { ui_list_rva: 0xa9439b8, ui_plane_rva: 0xa9438f4, .. }
    ));
    assert!(matches!(row("display_targets_count"), Row::TargetsCount { to_make_rva: 0xa94390c, live_rva: 0xa9437b4, .. }));
    // Another target, another test, another operand form, another length.
    for (name, at, byte) in [
        ("current_settings_call", 1, 0xF7),
        ("display_targets_call", 1, 0xE8),
        ("display_targets_choice", 1, 0x89),
        ("display_targets_choice", 9, 0x39),
        ("display_targets_choice", 14, 0x3A),
        ("display_targets_count", 1, 0xBD),
        ("display_targets_count", 5, 0x89),
        ("display_targets_count", 12, 0x0D),
    ] {
        let mut other = by_name(&table, name).clone();
        other.bytes[at] = byte;
        other.blake3 = blake3::hash(&other.bytes).to_hex().to_string();
        assert_eq!(decode(&other).err().map(Refusal::name), Some("output-size-site-row"), "{name} byte {at}");
    }
    for name in ["current_settings_call", "display_targets_call", "display_targets_choice", "display_targets_count"] {
        let mut short = self::table();
        let image = FakeImage::new(&short);
        short.sites.retain(|s| s.name != name);
        assert_eq!(install_table(&short, image.base, &identity(&short)).unwrap_err().name(), "output-size-site-row", "{name}");
    }
}

/// The planes are made again only when the byte and the planes disagree.
mod title {
    use std::cell::{Cell, RefCell};

    thread_local! {
        pub static UI: Cell<[usize; 4]> = const { Cell::new([0; 4]) };
        pub static BASE: Cell<[usize; 4]> = const { Cell::new([0; 4]) };
        pub static LIST: Cell<usize> = const { Cell::new(0) };
        pub static PLANE: Cell<u8> = const { Cell::new(1) };
        pub static MAKE: Cell<u32> = const { Cell::new(2) };
        pub static LIVE: Cell<u32> = const { Cell::new(2) };
        /// Whether the title's function does nothing at all.
        pub static DEAF: Cell<bool> = const { Cell::new(false) };
        pub static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
        static NEXT: Cell<usize> = const { Cell::new(100) };
    }

    pub extern "system" fn remake() {
        if DEAF.get() || (PLANE.get() != 0) == (UI.get()[0] != 0) {
            return;
        }
        LOG.with_borrow_mut(|l| l.push("remake"));
        let live = LIVE.get() as usize;
        let mut base = BASE.get();
        base[..live].fill(0);
        let mut ui = UI.get();
        if PLANE.get() == 0 {
            ui[..live].fill(0);
        }
        for i in 0..MAKE.get() as usize {
            assert_eq!(base[i], 0, "a plane made over a live one is lost");
            base[i] = NEXT.replace(NEXT.get() + 1);
            if PLANE.get() == 1 {
                assert_eq!(ui[i], 0, "a UI plane made over a live one is lost");
                ui[i] = NEXT.replace(NEXT.get() + 1);
            }
        }
        BASE.set(base);
        UI.set(ui);
        LIVE.set(MAKE.get());
    }

    pub fn between() {
        assert!(UI.get() == [0; 4] && BASE.get() == [0; 4], "the old planes are gone first");
        LOG.with_borrow_mut(|l| l.push("settle"));
    }

    pub fn targets() -> super::resize::Targets {
        UI.set([11, 12, 0, 0]);
        BASE.set([1, 2, 0, 0]);
        LIST.set(UI.with(|ui| ui.as_ptr() as usize));
        super::resize::Targets {
            current_settings: 0,
            remake: remake as *const () as usize,
            ui_list: LIST.with(|v| v.as_ptr() as usize),
            ui_plane: PLANE.with(|v| v.as_ptr() as usize),
            to_make: MAKE.with(|v| v.as_ptr() as usize),
            live: LIVE.with(|v| v.as_ptr() as usize),
        }
    }
}

#[test]
fn a_new_output_makes_both_plane_sets_again_and_loses_none() {
    let targets = title::targets();
    title::remake();
    assert!(title::LOG.with_borrow(Vec::is_empty), "a size change alone makes nothing: the trap");
    // SAFETY: this thread's own cells.
    let made = unsafe { resize::make_again(&targets, title::between) };
    assert_eq!(made, Ok(2));
    assert_eq!(title::LOG.with_borrow(Clone::clone), ["remake", "settle", "remake"]);
    let (base, ui) = (title::BASE.get(), title::UI.get());
    assert!(base[..2].iter().chain(&ui[..2]).all(|&v| v >= 100) && base[2] == 0 && ui[2] == 0);
    assert_eq!((title::PLANE.get(), title::MAKE.get(), title::LIVE.get()), (1, 2, 2), "the title's values are back");
}

/// The game's Triple buffering makes three of each at start-up; a change of the
/// output size makes all three again.
#[test]
fn three_display_targets_are_made_again_as_two_are() {
    let targets = title::targets();
    title::UI.set([11, 12, 13, 0]);
    title::BASE.set([1, 2, 3, 0]);
    title::MAKE.set(3);
    title::LIVE.set(3);
    // SAFETY: this thread's own cells.
    let made = unsafe { resize::make_again(&targets, title::between) };
    assert_eq!(made, Ok(3));
    let (base, ui) = (title::BASE.get(), title::UI.get());
    assert!(base[..3].iter().chain(&ui[..3]).all(|&v| v >= 100) && base[3] == 0 && ui[3] == 0);
    assert_eq!((title::PLANE.get(), title::MAKE.get(), title::LIVE.get()), (1, 3, 3), "the title's values are back");
}

#[test]
fn display_targets_of_another_shape_are_refused() {
    let targets = title::targets();
    // SAFETY: this thread's own cells.
    let refused = || unsafe { resize::make_again(&targets, title::between) }.err().map(Refusal::name);
    title::PLANE.set(0);
    assert_eq!(refused(), Some("output-size-display-targets"), "no UI plane asked");
    title::PLANE.set(1);
    title::MAKE.set(0);
    assert_eq!(refused(), Some("output-size-display-targets"), "none to make");
    title::MAKE.set(2);
    title::DEAF.set(true);
    assert_eq!(refused(), Some("output-size-display-targets"), "nothing was freed");
    assert_eq!((title::PLANE.get(), title::MAKE.get()), (1, 2), "the title's values are back");
    title::UI.set([0; 4]);
    assert_eq!(refused(), Some("output-size-display-targets"), "no UI plane exists");
}
