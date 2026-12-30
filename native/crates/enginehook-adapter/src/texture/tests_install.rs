//! The site rows and the installer: rows against the title image, install
//! against a fake image in plain memory.

use std::ffi::c_void;
use std::path::PathBuf;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::install::{
    BACKING_SITES, CPU_ADDRESS_SITES, CPU_TEXEL_READER_SITES, Form, GATE_SITES, PAGE_OUT_SITES, SKIP_SITES,
    decode, install_table, skip_bytes,
};


const ROWS: &str = include_str!("../../sites/texture.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_parse_and_carry_the_contract_bytes() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    let expected: [(u64, &str); 32] = [
        (0x193de10, "4157415641545657"),
        (0x1defed0, "4157415641554154"),
        (0x4fb0540, "564883ec20"),
        (0x56f802b, "ff9028040000"),
        (0x247ad64, "e8274c8103"),
        (0x247af14, "488b442478"),
        (0xf7db5d, "e8de855200"),
        (0x327d541, "e8fa8b22fe"),
        (0x327d612, "e8298b22fe"),
        (0x327d717, "e8248a22fe"),
        (0xf7dc34, "e807855200"),
        (0xf7dd39, "e802845200"),
        (0x291347b, "e8c0f46b02"),
        (0x1fe2ec5, "e876fafe02"),
        (0x3a16e36, "e825e07e01"),
        (0x1bc32dd, "e87e1b6403"),
        (0x1850a4a, "e811449b03"),
        (0x2ef35d, "e8defd0305"),
        (0x260c937, "e82485bf02"),
        (0x2608c69, "e8f2c1bf02"),
        (0x298868f, "e8ccc78702"),
        (0x5cb575d, "e83ecd00fb"),
        (0x5b67e65, "e836a615fb"),
        (0x2ef265, "ff15654f4a06"),
        (0x2ef309, "ff15b94e4a06"),
        (0x2ef3be, "ff150c4e4a06"),
        (0x979ae9, "e8d2000000"),
        (0x979b06, "488b01ff5058"),
        (0x5d5df1d, "e83e6f4aff"),
        (0x1edb9a9, "e8f2a8ebff"),
        (0xcd17b7, "e8e44a0c01"),
        (0x1df9a8a, "e811c8f9ff"),
    ];
    assert_eq!(
        table.sites.len(),
        expected.len() + CPU_TEXEL_READER_SITES + PAGE_OUT_SITES + 1 + GATE_SITES
            + super::install::DESCRIPTOR_SITES
            + 2 * super::install::RAMP_SITES
            + super::install::SWIZZLE_SITES
            + 3 * super::install::QUERY_RECORD_SITES
            + super::install::LATEST_SITES
            + super::install::LATEST_PAIR_SITES
            + 2 * super::install::STAGED_SITES
            + super::install::SLOT_CREATE_SITES
            + super::install::SLOT_WRITE_END_SITES
            + super::install::SLOT_GATE_SITES
            + super::install::SLOT_CLEAR_SITES
            + super::install::WRITER_SITES
            + super::install::GROUP_DISPATCH_SITES
            + super::install::NON_WRITER_SITES
            // The photo: its target's backing row; the capture rows.
            + 1
            + super::photo::SITES
            // The pictures the CPU decoded.
            + super::linear_image::STATE_SITES
            + super::linear_image::CREATE_SITES
            + super::linear_image::ROWS_SITES
            + super::plane_gate::LOAD_SITES
    );
    for (rva, bytes) in expected {
        let row = table.sites.iter().find(|r| r.rva == Some(rva)).expect("row");
        let hex: String = row.bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, bytes, "{rva:#x}");
        assert_eq!(row.blake3, blake3::hash(&row.bytes).to_hex().to_string());
    }
    let skips = table
        .sites
        .iter()
        .filter(|r| matches!(decode(r).unwrap().form, Form::Skip { .. }))
        .count();
    assert_eq!(skips, SKIP_SITES);
    let entry = decode(table.entry("queued_arm_direct_create").unwrap()).unwrap();
    assert_eq!(entry.form, Form::QueuedArmDirect { create_rva: 0x34beb0 });
    assert_eq!(super::DIRECT_NO_SRV.name(), "texture-queued-arm-without-srv");
    assert_eq!(super::DIRECT_KEY_NULL.name(), "texture-queued-arm-key-null");
    let backing: Vec<Form> = table.sites.iter().map(|r| decode(r).unwrap().form)
        .filter(|f| matches!(f, Form::BackingCall { .. }))
        .collect();
    assert_eq!(
        backing.len(),
        BACKING_SITES + super::install::BACKING_COMMON_SITES + super::install::BACKING_TEXTURE_SITES
    );
    let light = Form::BackingCall { callee_rva: 0x14a6140 };
    assert_eq!(backing.iter().filter(|f| **f == light).count(), BACKING_SITES);
    // The engine's three calls: the same callee, for the copied slots.
    let copied: Vec<Form> = table.sites.iter().map(|r| decode(r).unwrap().form)
        .filter(|f| matches!(f, Form::CopiedBackingCall { .. }))
        .collect();
    assert_eq!(copied, [Form::CopiedBackingCall { callee_rva: 0x14a6140 }; 3]);
    assert_eq!(copied.len(), super::install::COPIED_BACKING_SITES);
    // The engine's call: the backing role on create_common itself.
    let fresh = decode(table.entry("fresh_target_create_14260c730").unwrap()).unwrap();
    assert_eq!(fresh.form, Form::BackingCall { callee_rva: 0x5204e60 });
    // The engine's call: the same role on create_common.
    let default = decode(table.entry("default_target_create_142608bc0").unwrap()).unwrap();
    assert_eq!(default.form, Form::BackingCall { callee_rva: 0x5204e60 });
    assert_eq!(default.rva, 0x2608c69);
    // The engine's call: a texture the GPU copies into, same callee.
    let composited = decode(table.entry("composited_target_create_1429885c0").unwrap()).unwrap();
    assert_eq!((composited.rva, composited.form), (0x298868f, Form::GpuCopiedCall { callee_rva: 0x5204e60 }));
    // The engine's call: the backing role on the texture backing create.
    let pool = decode(table.entry("pool_target_create_145cb56a0").unwrap()).unwrap();
    assert_eq!(pool.form, Form::BackingCall { callee_rva: 0xcc24a0 });
    assert_eq!(pool.rva, 0x5cb575d);
    // The HDR-only target of the bank allocator: the same role and callee.
    let hdr = decode(table.entry("hdr_bank_target_create_145b67c80").unwrap()).unwrap();
    assert_eq!((hdr.rva, hdr.form), (0x5b67e65, Form::BackingCall { callee_rva: 0xcc24a0 }));
    let cpu = decode(table.entry("cpu_address_of_texture_call").unwrap()).unwrap();
    assert_eq!(cpu.form, Form::CpuAddressReadback { callee_rva: 0x4fd2940 });
    assert_eq!(CPU_ADDRESS_SITES, 2);
}

#[test]
fn the_readiness_gate_row_carries_the_slot_facts() {
    let table = table();
    let gate = decode(table.entry("readback_slot_gate_call").unwrap()).unwrap();
    assert_eq!(gate.rva, 0x84a885);
    assert_eq!(
        gate.form,
        Form::ReadinessGate {
            callee_rva: 0x84a8c0,
            states: 0xa922988,
            slots: 5,
            state_stride: 12,
            objects: [0x76b4250, 0x76b42f0],
            object_stride: 0x20,
            group: super::readback::GroupFacts {
                base: 0xa91d450,
                stride: 0xf0,
                object_stride: 0x30,
                count: 0xa91d3ac,
                most: 3,
                slot_flags: 0xa91d72c,
                mask: 8,
            },
        }
    );
    assert_eq!(super::readback::NOT_SUBMITTED.name(), "texture-readback-not-submitted");
    assert_eq!(super::readback::NOT_RECORDED.name(), "texture-readback-not-recorded");
}

#[test]
fn a_state_address_maps_to_its_slot_or_to_none() {
    use super::readback::slot_of;
    let (base, stride, slots) = (0x1000, 12, 5);
    assert_eq!(slot_of(base, base, stride, slots), Some(0));
    assert_eq!(slot_of(base + 4 * stride, base, stride, slots), Some(4));
    assert_eq!(slot_of(base + 5 * stride, base, stride, slots), None, "past the slots");
    assert_eq!(slot_of(base + 4, base, stride, slots), None, "inside an entry");
    assert_eq!(slot_of(base - stride, base, stride, slots), None, "before the slots");
}

#[test]
fn the_three_bink_plane_creators_carry_the_plane_call() {
    let table = table();
    let mut planes: Vec<usize> = table
        .sites
        .iter()
        .map(|r| decode(r).unwrap())
        .filter(|d| d.form == Form::PlaneCall { callee_rva: 0x5204e60 })
        .map(|d| d.rva)
        .collect();
    planes.sort_unstable();
    assert_eq!(planes, [0x1850a4a, 0x1bc32dd, 0x3a16e36]);
    assert_eq!(planes.len(), super::install::PLANE_CALL_SITES);
    // The old stop form is gone: a row naming it refuses the table.
    let stop = ROWS.replacen("form = \"plane-call\"", "form = \"plane-creator-stop\"", 1);
    let stop = SiteTable::parse(&stop).expect("the rows parse");
    assert!(stop.sites.iter().any(|r| decode(r).is_err()));
}

#[test]
fn every_fetch_of_a_bink_decode_import_goes_to_the_gate() {
    // Every reference to the two IAT slots in the image. A missing one decodes
    // frames the ready mark never copies.
    use super::plane_gate::{Decode, Fetch, LOAD_SITES, LoadReg};
    let table = table();
    let mut gates: Vec<(usize, Decode, Fetch)> = table
        .sites
        .iter()
        .map(|r| decode(r).unwrap())
        .filter_map(|d| match d.form {
            Form::DecodeGate { which, fetch, .. } => Some((d.rva, which, fetch)),
            _ => None,
        })
        .collect();
    gates.sort_unstable_by_key(|g| g.0);
    assert_eq!(gates, [
        (0x2ef1ca, Decode::AsyncMulti, Fetch::Load(LoadReg::R14)),
        (0x2ef265, Decode::AsyncMulti, Fetch::Call),
        (0x2ef293, Decode::AsyncMulti, Fetch::Load(LoadReg::R15)),
        (0x2ef309, Decode::DoFrame, Fetch::Call),
        (0x2ef3be, Decode::AsyncMulti, Fetch::Call),
    ]);
    assert_eq!(gates.len(), super::install::DECODE_GATE_SITES);
    assert_eq!(gates.iter().filter(|g| matches!(g.2, Fetch::Load(_))).count(), LOAD_SITES);
    // Without one of the loads the table is refused and nothing is written.
    let mut short = table.clone();
    short.sites.retain(|r| r.name != "bink_decode_gate_catch_up_loop");
    let image = FakeImage::new(&short);
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&short, image.base, &short.image).unwrap_err().name(), "texture-site-row");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_gate_row_is_one_of_the_fetch_forms_on_its_own_slot() {
    use super::plane_gate::{Decode, Fetch, LoadReg, decode_row};
    let load = [0x4c, 0x8b, 0x35, 0xff, 0x4f, 0x4a, 0x06];
    let ok = Some((Decode::AsyncMulti, Fetch::Load(LoadReg::R14)));
    assert_eq!(decode_row(0x2ef1ca, &load, 0x67941d0, Some("async-multi")), ok);
    assert_eq!(decode_row(0x2ef1ca, &load, 0x67941c8, Some("async-multi")), None, "another slot");
    assert_eq!(decode_row(0x2ef1cb, &load, 0x67941d0, Some("async-multi")), None, "another place");
    assert_eq!(decode_row(0x2ef1ca, &load, 0x67941d0, Some("next-frame")), None, "another import");
    assert_eq!(decode_row(0x2ef1ca, &load, 0x67941d0, None), None);
    // `mov rbx, [rip+disp32]`: a register no loop of the row calls through.
    let rbx = [0x48, 0x8b, 0x1d, 0xff, 0x4f, 0x4a, 0x06];
    assert_eq!(decode_row(0x2ef1ca, &rbx, 0x67941d0, Some("async-multi")), None);
    // `mov r14, imm64; ret` and `mov r15, imm64; ret`.
    let hook = 0x1122_3344_5566_7788;
    let r14 = [0x49, 0xbe, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0xc3];
    assert_eq!(LoadReg::R14.load(hook), r14);
    assert_eq!((LoadReg::R15.load(hook)[1], LoadReg::R15.load(hook)[10]), (0xbf, 0xc3));
}

#[test]
fn the_cpu_address_siblings_carry_their_forms() {
    let table = table();
    let forms: Vec<Form> = table.sites.iter().map(|r| decode(r).unwrap().form).collect();
    let readers = forms.iter().filter(|f| **f == Form::CpuTexelReaderTripwire { callee_rva: 0x4fd2940 });
    assert_eq!(readers.count(), CPU_TEXEL_READER_SITES);
    let page_out = decode(table.entry("dstorage_page_out_cpu_address").unwrap()).unwrap();
    assert_eq!((page_out.rva, page_out.form), (0x43c4e87, Form::PageOutTripwire { callee_rva: 0x4fd2940 }));
    let free = decode(table.entry("release_ds_backing_free").unwrap()).unwrap();
    assert_eq!((free.rva, free.form), (0x4fb04f0, Form::Skip { resume_rva: 0x4fb0506 }));
    assert_eq!(skip_bytes(free.rva, 5, 0x4fb0506).unwrap(), [0xE9, 0x11, 0, 0, 0]);
    assert_eq!(super::CPU_TEXEL_READER_UNPORTED.name(), "texture-cpu-texel-reader-unported");
    assert_eq!(super::PAGE_OUT_CPU_ADDRESS_UNPORTED.name(), "texture-page-out-cpu-address-unported");
}

#[test]
fn a_slot_write_end_whose_detail_is_not_inside_the_entry_refuses_the_table() {
    let mut table = table();
    let row = table.sites.iter_mut().find(|r| r.name == "slot_write_end_140ba1240").unwrap();
    // The state dword's own offset: the detail object would overlap it.
    row.fields.insert("detail".into(), enginehook_seam::sitetable::Field::Int(0x30));
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &table.image).unwrap_err().name(), "texture-site-row");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_cpu_address_row_whose_callee_is_not_its_call_target_refuses() {
    let mut table = table();
    let row = table.sites.iter_mut().find(|r| r.name == "cpu_address_of_texture_call").unwrap();
    row.fields.insert("callee".into(), enginehook_seam::sitetable::Field::Int(0x4fd2980));
    assert_eq!(decode(row).map(|_| ()).unwrap_err().name(), "texture-site-row");
}

#[test]
fn a_backing_row_whose_callee_is_not_its_call_target_refuses() {
    let mut table = table();
    let row = table.sites.iter_mut().find(|r| r.name == "light_depth_slot_create_6").unwrap();
    row.fields.insert("callee".into(), enginehook_seam::sitetable::Field::Int(0x14a6150));
    assert_eq!(decode(row).map(|_| ()).unwrap_err().name(), "texture-site-row");
}

#[test]
fn the_backing_mark_is_taken_once_by_one_create() {
    use super::backing::{take, under_mark};
    use super::record::WindowRole;
    assert_eq!(take(), WindowRole::Content, "no mark outside a backing call");
    let roles = under_mark(|| (take(), take())).expect("one create took it");
    assert_eq!(roles, (WindowRole::Backing, WindowRole::Content), "only the first create");
    assert_eq!(under_mark(|| ()).unwrap_err().name(), "texture-backing-no-create");
    let nested = under_mark(|| {
        let inner = under_mark(|| ()).unwrap_err().name();
        let _ = take();
        inner
    });
    assert_eq!(nested.unwrap(), "texture-backing-nested");
    assert_eq!(take(), WindowRole::Content, "the mark is cleared after the call");
}

#[test]
fn the_tracker_skips_resume_where_the_contract_says() {
    let table = table();
    let begin = decode(table.entry("rt_init_tracker_begin").unwrap()).unwrap();
    assert_eq!(begin.form, Form::Skip { resume_rva: 0x247ad69 });
    assert_eq!(skip_bytes(begin.rva, 5, 0x247ad69).unwrap(), [0x0F, 0x1F, 0x44, 0, 0]);
    let check = decode(table.entry("rt_init_tracker_check").unwrap()).unwrap();
    assert_eq!(check.form, Form::Skip { resume_rva: 0x247af3d });
    assert_eq!(skip_bytes(check.rva, 5, 0x247af3d).unwrap(), [0xE9, 0x24, 0, 0, 0]);
}

fn image_file() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let path = root.join("game/title/game_scarlett_master.exe");
    path.exists().then_some(path)
}

/// The file bytes of `rva .. rva + len` from the PE section table.
fn image_bytes(file: &[u8], rva: usize, len: usize) -> Option<&[u8]> {
    let u16_at = |at: usize| u16::from_le_bytes(file[at..at + 2].try_into().unwrap()) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let nt = u32_at(0x3C);
    let sections = u16_at(nt + 6);
    let table = nt + 24 + u16_at(nt + 20);
    (0..sections).find_map(|i| {
        let at = table + 40 * i;
        let (virtual_size, va, raw_size, raw) =
            (u32_at(at + 8), u32_at(at + 12), u32_at(at + 16), u32_at(at + 20));
        (rva >= va && rva + len <= va + virtual_size.min(raw_size))
            .then(|| &file[raw + rva - va..raw + rva - va + len])
    })
}

#[test]
fn every_row_matches_the_title_image_when_it_is_present() {
    let Some(path) = image_file() else {
        eprintln!("title image not found: skipped");
        return;
    };
    let file = std::fs::read(path).expect("the image reads");
    assert_eq!(file.len() as u64, table().image.size.unwrap());
    for row in &table().sites {
        let live = image_bytes(&file, row.rva.unwrap() as usize, row.bytes.len())
            .unwrap_or_else(|| panic!("{} is outside the sections", row.name));
        assert_eq!(live, &row.bytes[..], "{}", row.name);
    }
}

/// A committed buffer standing in for the loaded image, with the rows' bytes
/// written at their RVAs.
struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0600_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe {
            VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
        } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe {
                std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len())
            };
        }
        let create = base + super::install::CREATE_COMMON_RVA;
        let prologue = super::install::CREATE_COMMON_PROLOGUE;
        // SAFETY: inside the allocation.
        unsafe { std::ptr::copy_nonoverlapping(prologue.as_ptr(), create as *mut u8, prologue.len()) };
        // The create body's load of the state-table pointer, which the create row's
        // fields name. SAFETY: inside the allocation.
        unsafe { std::ptr::copy_nonoverlapping(STATE_LOAD_BYTES.as_ptr(), (base + STATE_LOAD_RVA) as *mut u8, STATE_LOAD_BYTES.len()) };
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
fn a_byte_mismatch_refuses_and_patches_nothing() {
    let table = table();
    for victim in ["texture_create", "texture_release", "rt_init_tracker_check"] {
        let image = FakeImage::new(&table);
        let row = table.entry(victim).unwrap();
        // SAFETY: inside the allocation.
        unsafe { ((image.base + row.rva.unwrap() as usize + 2) as *mut u8).write(0x77) };
        let before = image.bytes().to_vec();
        let refusal = install_table(&table, image.base, &table.image).unwrap_err();
        assert_eq!(refusal.name(), "texture-site-bytes", "{victim}");
        assert_eq!(image.bytes(), &before[..], "{victim}: no site was patched");
    }
}

/// `mov rax, [rip+0x09005a30]`: the rip target.
const STATE_LOAD_RVA: usize = 0x193e089;
const STATE_LOAD_BYTES: [u8; 7] = [0x48, 0x8b, 0x05, 0x30, 0x5a, 0x00, 0x09];

#[test]
fn the_create_refuses_when_its_state_table_load_names_another_global() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation: the displacement's low byte.
    unsafe { ((image.base + STATE_LOAD_RVA + 3) as *mut u8).write(0x38) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "texture-site-bytes");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

#[test]
fn the_queued_arm_refuses_when_create_common_is_not_there() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + super::install::CREATE_COMMON_RVA + 3) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "texture-site-bytes");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

#[test]
fn another_image_or_a_missing_row_refuses_whole() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &other).unwrap_err().name(),
        "texture-image-mismatch"
    );
    let mut short = table.clone();
    let at = short.sites.iter().position(|r| r.name == "lazy_create_slot_call").unwrap();
    short.sites.remove(at);
    assert_eq!(
        install_table(&short, image.base, &short.image).unwrap_err().name(),
        "texture-site-row"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_patches_exactly_the_rows() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes();
    let mut allowed = 0;
    for row in &table.sites {
        let rva = row.rva.unwrap() as usize;
        let new = &after[rva..rva + row.bytes.len()];
        // The known non-writer rows are patched in diagnostics builds only.
        if !cfg!(feature = "diagnostics") && row.name.starts_with("non_writer_") {
            assert_eq!(new, &row.bytes[..], "{} is left as it is", row.name);
            continue;
        }
        assert_ne!(new, &row.bytes[..], "{} was patched", row.name);
        if row.name == "descriptor_computers_linear_142e7a650" {
            assert_eq!(new, &[0x41, 0xb5, 0x00, 0x90, 0x49, 0xc1, 0xe7, 0x04], "the selector load is 0");
        } else {
            assert!(matches!(new[0], 0xE8 | 0xE9 | 0x0F), "{}: a call, jump or no-op", row.name);
        }
        allowed += row.bytes.len();
    }
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(changed <= allowed, "only the rows' windows changed ({changed} > {allowed})");
    let check = 0x247af14;
    assert_eq!(&after[check..check + 5], &[0xE9, 0x24, 0, 0, 0]);
}

#[test]
fn the_query_group_call_is_a_cpu_address_readback() {
    let table = table();
    let row = decode(table.entry("cpu_address_query_group_call").unwrap()).unwrap();
    assert_eq!((row.rva, row.form), (0x1fe2ec5, Form::CpuAddressReadback { callee_rva: 0x4fd2940 }));
}

#[test]
fn the_gate_waits_for_the_slot_of_every_group_the_reader_reads() {
    use super::readback::{GROUP_COUNT, GroupFacts, group_objects};
    let g = GroupFacts { base: 0x1000, stride: 0xf0, object_stride: 0x30, count: 0, most: 3, slot_flags: 0, mask: 8 };
    assert_eq!(group_objects(&g, 2, 0, 2).unwrap(), Vec::<usize>::new(), "flags without the mask: groups not read");
    assert_eq!(group_objects(&g, 2, 8, 0).unwrap(), vec![0x1060]);
    assert_eq!(group_objects(&g, 4, 0x18, 2).unwrap(), vec![0x10c0, 0x11b0, 0x12a0]);
    assert_eq!(group_objects(&g, 0, 8, 3).unwrap_err(), GROUP_COUNT, "a group past the created ones");
}
