use std::ffi::c_void;
use std::path::{Path, PathBuf};

use enginehook_d3d12::upscale::ffx::{CREATE_UPSCALE, CREATE_UPSCALE_VERSION, CreatePlan, Header};
use enginehook_d3d12::upscale::model::Model;
use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::decode::*;
use super::hooks::ORIGINAL_PICK;
use super::install::{IMPORTS, Row, decode, rows_text};
use super::*;
// VINT, 2026-12-30. Cover explicit mask selection and the default-off path.
use enginehook_settings::model::FsrMasks;

fn table() -> SiteTable {
    SiteTable::parse(rows_text()).expect("the rows parse")
}

#[test]
fn the_rows_decode_one_pick_one_scale_the_four_imports_and_the_jitter() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).expect("a row")).collect();
    assert!(matches!(rows[0], Row::Pick { rva: 0x7e93f0, .. }));
    assert!(matches!(rows[1], Row::Scale { rva: 0x28ef6a4, .. }));
    let thunks: Vec<(usize, usize)> = rows
        .iter()
        .filter_map(|r| if let Row::Thunk { rva, entry, .. } = r { Some((*rva, *entry)) } else { None })
        .collect();
    assert_eq!(thunks, vec![(0x5f3ff90, 0), (0x5f3ffa0, 1), (0x5f3ffb0, 2), (0x5f3ffc0, 3)]);
    assert_eq!(IMPORTS[2], "ffxDispatch");
    let Some(Row::Jitter { rva: 0x28ef574, bytes }) = rows.last() else { panic!("the jitter row is the last") };
    // `jnz` to `jmp`, over the same 57h bytes; nothing else changes.
    let code = sdk_sequence(bytes);
    assert_eq!((code.len(), &code[14..]), (16, &[0xEB, 0x57][..]));
    assert_eq!(code[..14], bytes[..14]);
    assert!(!is_sequence_choice(&code));
}

#[test]
fn a_thunk_to_another_slot_or_another_answer_is_refused() {
    let mut table = table();
    table.sites[2].bytes[2] = 0x33;
    assert_eq!(decode(&table.sites[2]).err().map(|r| r.name()), Some("fsr4-site-row"));
    let text = rows_text().replacen("answer = 7", "answer = 6", 1);
    let table = SiteTable::parse(&text).expect("parses");
    assert_eq!(decode(&table.sites[0]).err().map(|r| r.name()), Some("fsr4-site-row"));
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_render_scale_code_loads_the_scale_as_it_is_now() {
    let scale = AtomicU32::new(0);
    let mut code = scale_code(scale.as_ptr() as usize, 22);
    assert_eq!(code.len(), 22);
    assert!(code[14..].iter().all(|&b| b == 0x90));
    code.push(0xC3);
    // SAFETY: a fresh executable page holding the leaf function above, which
    // loads `scale` into xmm0; released after the last call.
    unsafe {
        let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
        assert!(!page.is_null());
        std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast::<u8>(), code.len());
        let run: extern "system" fn() -> f32 = std::mem::transmute(page);
        for value in [2.0f32 / 3.0, 0.5, 1.0] {
            scale.store(value.to_bits(), Ordering::Release);
            assert_eq!(run(), value);
        }
        VirtualFree(page, 0, MEM_RELEASE);
    }
    assert_eq!(thunk_slot(0x5f3ff90, &[0xFF, 0x25, 0x32, 0x40, 0x85, 0x00]), Some(0x6793fc8));
}

/// The title's own pick, for the tests.
extern "system" fn title_pick() -> u32 {
    6
}

/// On the software device the menu's question is answered by name, whatever
/// the user picks, and a folder without the DLLs by the missing file.
#[test]
fn a_device_without_fsr4_is_refused_by_name() {
    use enginehook_d3d12::device::{AdapterRequest, DeviceRequirements, open};
    let open = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software device");
    let vendored = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fidelityfx-sdk-2.4.0/Kits/FidelityFX/signedbin");
    let choice = |dll_dir: PathBuf, model| Choice { percent: 67, scale: 2.0 / 3.0, dll_dir, model, masks: FsrMasks::Off, sharpness: None };
    let ask = |choice: &Choice| {
        check(choice, None, open.device(), (1706, 960), (2560, 1440)).err().map(|r| r.name()).expect("a refusal")
    };
    assert_eq!(ask(&choice(vendored.join("absent"), Model::Int8Lite)), "fsr4-upscaler-dll-missing");
    assert_eq!(ask(&choice(vendored.clone(), Model::Int8Lite)), "fsr4-model-unsupported");
    let auto = ask(&choice(vendored, Model::Auto));
    assert!(["fsr4-no-provider", "fsr4-provider-not-4"].contains(&auto), "{auto}");
}

/// A title create chain on the stack: upscale -> backend -> version.
#[repr(C)]
struct Link {
    header: Header,
    field: u64,
}

#[repr(C)]
struct Create {
    header: Header,
    flags: u32,
    sizes: [u32; 4],
    message: u64,
}

fn plan_of(backend_kind: u64, device: u64, with_version: bool, console: usize) -> Result<CreatePlan, &'static str> {
    let mut version = Link { header: Header { kind: CREATE_UPSCALE_VERSION, next: std::ptr::null_mut() }, field: 0x0100_1001 };
    let next = if with_version { (&raw mut version).cast() } else { std::ptr::null_mut() };
    let mut backend = Link { header: Header { kind: backend_kind, next }, field: device };
    let create = Create {
        header: Header { kind: CREATE_UPSCALE, next: (&raw mut backend).cast() },
        flags: 0x19,
        sizes: [1706, 960, 2560, 1440],
        message: 0,
    };
    // SAFETY: a complete chain on this frame.
    unsafe { create_plan((&raw const create).cast(), console) }.map_err(|r| r.name())
}

#[test]
fn the_create_chain_decodes_into_the_sdk_plan() {
    assert_eq!(
        plan_of(TITLE_BACKEND, 0x1234, true, 0x1234),
        Ok(CreatePlan { flags: 0x19, max_render: (1706, 960), max_upscale: (2560, 1440), version: 0x0100_1001 })
    );
    assert_eq!(plan_of(TITLE_BACKEND, 0x9999, true, 0x1234), Err("fsr4-backend-unknown"), "another device");
    assert_eq!(plan_of(0x0000_0002, 0x1234, true, 0x1234), Err("fsr4-backend-unknown"), "a PC backend link");
    assert_eq!(plan_of(TITLE_BACKEND, 0x1234, false, 0x1234), Err("fsr4-backend-unknown"), "no version link");
    // SAFETY: null is refused before any read.
    assert_eq!(unsafe { create_plan(std::ptr::null(), 1) }.err().map(|r| r.name()), Some("fsr4-desc-unknown"));
}

#[test]
fn only_the_title_query_and_dispatch_types_pass() {
    let head = |kind| Header { kind, next: std::ptr::null_mut() };
    for kind in [0x10004, 0x10005, 0x10008] {
        assert!(query_known(&head(kind)).is_ok());
    }
    assert_eq!(query_known(&head(0x10003)).err().map(|r| r.name()), Some("fsr4-desc-unknown"));
    let mut other = head(0x10004);
    let chained = &raw mut other;
    assert!(query_known(&Header { kind: 0x10004, next: chained }).is_err(), "a chained link");
    assert!(dispatch_known(&head(0x10001)).is_ok());
    assert!(dispatch_known(&head(0x10006)).is_err());
    assert_eq!(RESOURCES.iter().filter(|(_, required)| *required).count(), 4);
}

#[test]
fn the_dll_folder_is_beside_the_binary_unless_the_user_names_one() {
    let exe = Path::new("C:/games/eh/enginehook.exe");
    assert_eq!(dll_dir("", Some(exe)), Ok(PathBuf::from("C:/games/eh")));
    assert_eq!(dll_dir("  ", Some(exe)), Ok(PathBuf::from("C:/games/eh")));
    assert_eq!(dll_dir("D:/mods/lite", Some(exe)), Ok(PathBuf::from("D:/mods/lite")));
    assert_eq!(dll_dir("lite", Some(exe)), Ok(PathBuf::from("C:/games/eh/lite")));
    assert_eq!(dll_dir("", None).err().map(|r| r.name()), Some("fsr4-dll-dir-invalid"));
}

#[test]
fn only_fsr4_makes_a_choice() {
    let mut settings = enginehook_settings::model::Settings::default();
    assert_eq!(of_settings(&settings), Ok(None));
    settings.upscaler = enginehook_settings::model::Upscaler::Temporal;
    settings.render_scale = 50;
    settings.fsr4_model = enginehook_settings::model::Fsr4Model::Int8Lite;
    let choice = of_settings(&settings).expect("a folder").expect("FSR 4");
    assert_eq!((choice.percent, choice.scale), (50, 0.5));
    assert_eq!(choice.model, enginehook_d3d12::upscale::model::Model::Int8Lite);
    assert_eq!(choice.masks, FsrMasks::Off);
    assert_eq!(choice.sharpness, None);
    settings.fsr_sharpness = Some(20);
    assert_eq!(of_settings(&settings).unwrap().unwrap().sharpness, Some(20));
    settings.fsr_masks = FsrMasks::Composition;
    assert_eq!(of_settings(&settings).unwrap().unwrap().masks, FsrMasks::Composition);
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0600_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len()) };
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

#[test]
fn a_byte_mismatch_or_another_image_refuses_and_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + 0x5f3ffb2) as *mut u8).write(0x77) };
    let before = image.bytes()[0x7e93f0..0x7e93fb].to_vec();
    assert_eq!(install_table(&table, image.base, &table.image).unwrap_err().name(), "fsr4-site-bytes");
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.base, &other).unwrap_err().name(), "fsr4-image-mismatch");
    assert_eq!(&image.bytes()[0x7e93f0..0x7e93fb], &before[..]);
}

#[test]
fn install_detours_the_pick_loads_the_scale_and_jumps_the_thunks() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.base, &table.image).expect("installed");
    assert_eq!(image.bytes()[0x7e93f0], 0xE9, "the pick jumps to its hook");
    assert_eq!(&image.bytes()[0x28ef6a4..0x28ef6ba], &scale_code(SCALE.as_ptr() as usize, 22)[..]);
    for rva in [0x5f3ff90usize, 0x5f3ffa0, 0x5f3ffb0, 0x5f3ffc0] {
        assert_eq!(image.bytes()[rva], 0xE9, "thunk {rva:#x} jumps to its stub");
    }
    // The pick follows the taken choice both ways.
    ORIGINAL_PICK.store(title_pick as *const () as usize, Ordering::Release);
    let fsr4 = Choice { percent: 50, scale: 0.5, dll_dir: PathBuf::from("C:/fsr4"), model: Model::Auto, masks: FsrMasks::Off, sharpness: None };
    take_choice(Some(fsr4.clone()));
    assert_eq!((pick(), choice()), (7, Some(fsr4)));
    assert_eq!(f32::from_bits(SCALE.load(Ordering::Acquire)), 0.5);
    take_choice(None);
    assert_eq!((pick(), choice()), (6, None));
}

#[test]
fn frame_inputs_require_render_motion_and_finite_reversed_depth() {
    let title = 1 | 8 | 0x20;
    assert!(frame_inputs_supported(title));
    assert!(!frame_inputs_supported(title & !8));
    for unsupported in [2, 4, 16] {
        assert!(!frame_inputs_supported(title | unsupported));
    }
}

#[test]
fn the_dispatch_facts_are_the_descriptions_own_fields() {
    use enginehook_d3d12::upscale::ffx::{DISPATCH_RESOURCES_AT, DISPATCH_UPSCALE_SIZE, RESOURCE_SIZE};
    let mut desc = [0u8; DISPATCH_UPSCALE_SIZE];
    let mut put = |at: usize, value: u32| desc[at..at + 4].copy_from_slice(&value.to_le_bytes());
    for index in [0, 1, 2, 4, 6] {
        put(DISPATCH_RESOURCES_AT + index * RESOURCE_SIZE + 4, 1);
    }
    for (at, value) in [(0x168, -0.25f32), (0x16C, 0.5), (0x170, 1.0), (0x174, 1.0), (0x18C, 0.3), (0x190, 8.3)] {
        put(at, value.to_bits());
    }
    for (at, value) in [(0x194, 1.0f32), (0x19C, 0.1), (0x1A0, 9000.0), (0x1A4, 0.8)] {
        put(at, value.to_bits());
    }
    for (at, value) in [(0x178, 2560), (0x17C, 1440), (0x180, 3840), (0x184, 2160), (0x198, 1)] {
        put(at, value);
    }
    let facts = dispatch_facts(&desc);
    assert_eq!(facts.optional_given(), ["reactive"]);
    assert_eq!((facts.jitter, facts.vector_scale), ([-0.25, 0.5], [1.0, 1.0]));
    assert_eq!((facts.render, facts.output), ([2560, 1440], [3840, 2160]));
    assert_eq!((facts.frame_time, facts.pre_exposure, facts.reset), (8.3, 1.0, true));
    assert_eq!((facts.near, facts.far, facts.fov), (0.1, 9000.0, 0.8));
    assert_eq!(facts.sharpness, None, "the pass is off whatever the strength says");
    desc[0x188] = 1;
    assert_eq!(dispatch_facts(&desc).sharpness, Some(0.3));
}

#[test]
fn sharpness_preserves_the_title_or_sets_only_rcas() {
    use enginehook_d3d12::upscale::ffx::DISPATCH_UPSCALE_SIZE;
    let mut original = [0xA5; DISPATCH_UPSCALE_SIZE];
    original[0x188] = 1;
    original[0x18C..0x190].copy_from_slice(&0.6f32.to_le_bytes());
    let mut desc = original;
    apply_sharpness(&mut desc, None);
    assert_eq!(desc, original);
    for (percent, strength) in [(0, 0.0f32), (20, 0.2), (100, 1.0), (255, 1.0)] {
        apply_sharpness(&mut desc, Some(percent));
        assert_eq!(dispatch_facts(&desc).sharpness, (percent != 0).then_some(strength));
        assert_eq!(&desc[0x18C..0x190], &strength.to_le_bytes());
        let mut expected = original;
        expected[0x188] = u8::from(percent != 0);
        expected[0x18C..0x190].copy_from_slice(&strength.to_le_bytes());
        assert_eq!(desc, expected);
    }
}

/// The launcher shows the stop's line: it names the setting and what to choose.
#[test]
fn a_saved_model_the_card_does_not_run_says_what_to_change() {
    use enginehook_d3d12::upscale::model::{MODEL_OWN_UPSCALER, MODEL_UNSUPPORTED};
    let text = super::hooks::start_help(MODEL_UNSUPPORTED, "int8");
    assert_eq!(text, "this graphics card does not run the FSR 4 model int8: set FSR 4 model to Auto in the launcher's settings");
    assert_eq!(super::hooks::start_help(MODEL_OWN_UPSCALER, "int8"), "set FSR 4 model to Auto");
}
