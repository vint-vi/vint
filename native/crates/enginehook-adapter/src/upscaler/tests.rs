use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use enginehook_seam::sitetable::SiteTable;
use enginehook_settings::hub;
use enginehook_settings::input::vk;
use enginehook_settings::model::{InternalResolution, Settings, Upscaler};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::hooks::{FRAME, ORIGINAL_SIZES, REQUEST, render_frame, reset_sizes};
use super::install::{Row, decode, loop_call, rows_text};
use super::reset::{Callbacks, run_all};
use super::*;
use crate::output_size::{Scene, Technique};

fn table() -> SiteTable {
    SiteTable::parse(rows_text()).expect("the rows parse")
}

#[test]
fn the_rows_name_the_frame_call_the_request_and_the_size_callback() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).expect("a row")).collect();
    assert!(matches!(rows[0], Row::Frame { rva: 0x23cf0ff, target_rva: 0x23cf210, .. }));
    assert!(matches!(rows[1], Row::Request { rva: 0x2473670, .. }));
    assert!(matches!(rows[2], Row::Sizes { rva: 0x26192a0, .. }));
    let list = Callbacks { entries: 0x75ddc18, count: 0x75ddc1c };
    assert!(matches!(rows[3], Row::Callbacks { rva: 0x24735bf, list: found, .. } if found == list));
}

#[test]
fn another_call_target_store_or_prologue_is_refused() {
    let table = table();
    for (row, at, byte) in [(0, 1, 0x0D), (1, 6, 0), (1, 7, 0x90), (2, 0, 0x57), (3, 11, 0x1E), (3, 33, 0x20), (3, 42, 0xEE)] {
        let mut site = table.sites[row].clone();
        site.bytes[at] = byte;
        site.blake3 = blake3::hash(&site.bytes).to_hex().to_string();
        assert_eq!(decode(&site).err().map(Refusal::name), Some("upscaler-site-row"), "row {row} byte {at}");
    }
}

#[test]
fn a_byte_mismatch_or_a_missing_row_refuses_and_writes_nothing() {
    let mut table = table();
    let len = 0x0262_0000;
    // SAFETY: a fresh allocation; every row lies inside it.
    unsafe {
        let base = VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), (base + row.rva.unwrap() as usize) as *mut u8, row.bytes.len());
        }
        let call = std::slice::from_raw_parts((base + 0x23cf0ff) as *const u8, 5);
        ((base + 0x26192a0) as *mut u8).write(0x57);
        assert_eq!(install_table(&table, base, &table.image).unwrap_err().name(), "upscaler-site-bytes");
        assert_eq!(call, &table.sites[0].bytes[..]);
        table.sites.pop();
        assert_eq!(install_table(&table, base, &table.image).unwrap_err().name(), "upscaler-site-row");
        assert_eq!(call, &table.sites[0].bytes[..]);
        VirtualFree(base as *mut c_void, 0, MEM_RELEASE);
    }
}

static FRAMES: AtomicU32 = AtomicU32::new(0);
static REQUESTS: AtomicU32 = AtomicU32::new(0);
static SIZES: AtomicU32 = AtomicU32::new(0);

extern "system" fn title_frame(_driver: *mut c_void) {
    FRAMES.fetch_add(1, Ordering::Relaxed);
}

extern "system" fn title_request() {
    REQUESTS.fetch_add(1, Ordering::Relaxed);
}

extern "system" fn title_sizes() {
    SIZES.fetch_add(1, Ordering::Relaxed);
}

/// The scene scale a size query would write now.
fn scene_now() -> f32 {
    let mut object = [0u8; 0x100];
    crate::output_size::technique_scales(object.as_mut_ptr());
    f32::from_le_bytes(object[0x90..0x94].try_into().unwrap())
}

/// The whole way of a menu change, with the title's functions stood in for.
#[test]
fn a_menu_change_is_asked_at_the_frame_and_taken_only_in_the_size_callback() {
    FRAME.store(title_frame as *const () as usize, Ordering::Release);
    REQUEST.store(title_request as *const () as usize, Ordering::Release);
    ORIGINAL_SIZES.store(title_sizes as *const () as usize, Ordering::Release);
    crate::output_size::set_technique(Technique { scene_at: 0x90, output_at: 0x94, title_scale: 0x3f2a_aaab });
    let folder = tempfile::tempdir().expect("a folder");
    let (boot, _) = hub::init(folder.path().join("settings.ini"));
    assert_eq!(boot.upscaler, Upscaler::Native);
    take(Choice::of_settings(&boot).expect("native")).expect("taken");
    hub::upscaler_runs(&boot);
    let frame = || {
        render_frame(std::ptr::null_mut());
        (FRAMES.swap(0, Ordering::Relaxed), REQUESTS.swap(0, Ordering::Relaxed))
    };
    assert_eq!(frame(), (1, 0), "nothing asked");
    let press = |code| assert!(hub::key(code, false, false));
    let menu_step = |code| {
        for key in [vk::F10, vk::TAB, vk::TAB, vk::DOWN, vk::DOWN, vk::DOWN, code, vk::F10] {
            press(key);
        }
        // The tab stays; the next step starts from the first one again.
        for key in [vk::F10, vk::TAB, vk::TAB, vk::TAB, vk::F10] {
            press(key);
        }
    };
    menu_step(vk::RIGHT);
    assert_eq!(hub::settings().upscaler, Upscaler::Rockstar);
    // Before the title's boot ended the choice waits.
    assert_eq!(frame(), (1, 0));
    crate::title_settings::hooks::boot_for_test(true);
    assert_eq!(frame(), (1, 1), "the reset is asked before the frame");
    assert_eq!(frame(), (1, 1), "and again until it is taken");
    assert_eq!(scene_now(), 1.0, "nothing changes before the reset");
    reset_sizes();
    assert_eq!((scene_now(), SIZES.swap(0, Ordering::Relaxed)), (2.0 / 3.0, 1));
    assert_eq!(frame(), (1, 0), "one reset per choice");
    // A reset of the title's own changes nothing.
    reset_sizes();
    assert_eq!(scene_now(), 2.0 / 3.0);
    // FSR 4 with no device here: refused, never asked, the rows go back.
    menu_step(vk::RIGHT);
    assert_eq!(hub::settings().upscaler, Upscaler::Temporal);
    assert_eq!(frame(), (1, 0));
    assert_eq!(hub::settings().upscaler, Upscaler::Rockstar);
    reset_sizes();
    assert_eq!(scene_now(), 2.0 / 3.0);
    crate::title_settings::hooks::boot_for_test(false);
    // The output is part of what is taken: `true` asks the title's resize.
    let at = |internal| Choice::of_settings(&Settings { internal, ..boot.clone() }).expect("a choice");
    assert_eq!(take(at(InternalResolution::P2160)), Ok(true));
    assert_eq!(enginehook_contract::display::output(), (3840, 2160));
    assert_eq!(take(at(InternalResolution::P2160)), Ok(false), "the same output is no resize");
    assert_eq!(take(at(boot.internal)), Ok(true));
}

/// A title list: the head before the first entry's argument, then entries.
#[test]
fn the_callbacks_run_in_order_with_the_titles_argument() {
    static SEEN: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
    extern "system" fn callback(argument: *mut c_void) {
        SEEN.lock().unwrap().push(argument as usize);
    }
    let mut words = [0usize; 4 * 3 + 1];
    // The count is the upper half of the first word (`entries + 4`).
    words[0] = 3 << 32;
    for entry in 0..3 {
        words[entry * 4 + 4] = callback as *const () as usize;
    }
    let base = words.as_ptr() as usize;
    let list = Callbacks { entries: base, count: base + 4 };
    let mut after = Vec::new();
    // SAFETY: the list above.
    unsafe { run_all(&list, || after.push(SEEN.lock().unwrap().len())) };
    assert_eq!(*SEEN.lock().unwrap(), [base + 8, base + 0x28, base + 0x48]);
    assert_eq!(after, [1, 2, 3], "each callback is settled before the next");
    let none = 0i32;
    // SAFETY: as above, no entry.
    unsafe { run_all(&Callbacks { count: &raw const none as usize, ..list }, || panic!("no callback")) };
}

#[test]
fn the_loop_becomes_a_call_that_keeps_the_titles_registers() {
    let table = table();
    let row = table.sites.iter().find(|s| s.name == "reset_callbacks").unwrap();
    let new = loop_call(0x1122_3344_5566_7788);
    assert_eq!(new.len(), row.bytes.len());
    assert_eq!(new[..12], [0x48, 0xB8, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0xFF, 0xD0]);
    assert!(new[12..].iter().all(|&b| b == 0x90));
}

#[test]
fn an_output_of_5120x2880_needs_a_scene_below_it() {
    let five = |upscaler, render_scale| {
        let settings = Settings { internal: InternalResolution::P2880, upscaler, render_scale, ..Settings::default() };
        Choice::of_settings(&settings).map(|choice| choice.output).map_err(Refusal::name)
    };
    assert_eq!(five(Upscaler::Native, 50), Err("upscaler-output-undrawable"));
    assert_eq!(five(Upscaler::Temporal, 100), Err("upscaler-output-undrawable"));
    assert_eq!(five(Upscaler::Temporal, 50), Ok((5120, 2880)));
    assert_eq!(five(Upscaler::Rockstar, 100), Ok((5120, 2880)));
}

#[test]
fn each_upscaler_is_one_choice() {
    let of = |upscaler| Choice::of_settings(&Settings { upscaler, ..Settings::default() }).expect("a choice");
    assert_eq!(of(Upscaler::Native), Choice { output: (2560, 1440), scene: Scene::Output, fsr4: None });
    assert_eq!(of(Upscaler::Rockstar), Choice { output: (2560, 1440), scene: Scene::Title, fsr4: None });
    let fsr4 = of(Upscaler::Temporal);
    assert_eq!((fsr4.scene, fsr4.fsr4.map(|c| c.percent)), (Scene::Output, Some(Settings::default().render_scale)));
}

#[test]
fn every_refusal_fits_the_menus_line() {
    use enginehook_d3d12::upscale::{ffx, model};
    for refusal in [
        ffx::UPSCALER_MISSING,
        ffx::LOADER_MISSING,
        ffx::LOADER_EXPORTS,
        ffx::NO_PROVIDER,
        ffx::PROVIDER_NOT_4,
        ffx::OWN_UPSCALER,
        model::MODEL_DLL_UNKNOWN,
        model::MODEL_LAYOUT,
        model::MODEL_PATCH,
        model::MODEL_UNSUPPORTED,
        model::MODEL_OWN_UPSCALER,
        crate::fsr4::DLL_DIR,
        NO_DEVICE,
        UNDRAWABLE,
    ] {
        let line = format!("Not applied: {} ({})", in_words(refusal), refusal.name());
        assert!(line.len() <= 64, "{line}");
    }
}
