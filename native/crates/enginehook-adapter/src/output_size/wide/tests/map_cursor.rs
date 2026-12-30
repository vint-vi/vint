use std::ffi::c_void;

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use crate::output_size::install::{Row, decode, install_for};
use crate::output_size::wide::map_cursor;
use crate::output_size::tests::{FakeImage, by_name, identity, table};

const AUTHORED: (u32, u32) = (3840, 2160);
const CURSOR_SITES: [usize; 7] = [0x2324701, 0x2324714, 0x2322fec, 0x23240fa, 0x232415d, 0x2324356, 0x2324f1d];
const PASS: usize = 0x232474a;

#[test]
fn a_16_9_start_writes_no_cursor_site() {
    let table = table();
    let image = FakeImage::new(&table);
    install_for(&table, image.base, &identity(&table), (2560, 1440)).expect("installed");
    for rva in CURSOR_SITES.into_iter().chain([PASS]) {
        let row = table.sites.iter().find(|s| s.rva == Some(rva as u64)).unwrap();
        assert_eq!(&image.bytes()[rva..rva + row.bytes.len()], &row.bytes[..], "{rva:#x}");
    }
}

#[test]
fn a_wide_start_routes_the_cursor_reads_and_writes() {
    let table = table();
    let image = FakeImage::new(&table);
    install_for(&table, image.base, &identity(&table), (3440, 1440)).expect("installed");
    for rva in CURSOR_SITES {
        let row = table.sites.iter().find(|s| s.rva == Some(rva as u64)).unwrap();
        let now = &image.bytes()[rva..rva + row.bytes.len()];
        assert_eq!(now[0], 0xE8, "call stub at {rva:#x}");
        assert!(now[5..].iter().all(|&b| b == 0x90));
    }
    assert_eq!(&image.bytes()[PASS..PASS + 9], &[0xC5, 0xFB, 0x10, 0x03, 0x48, 0x8D, 0x54, 0x24, 0x40]);
    // The layout row is read only.
    assert_eq!(&image.bytes()[0x5c624d..0x5c625d], &by_name(&table, "ui_layout_scale").bytes[..]);
}

#[test]
fn a_cursor_site_mismatch_refuses_and_patches_nothing_at_every_shape() {
    let table = table();
    for client in [(2560, 1440), (3440, 1440)] {
        let image = FakeImage::new(&table);
        // SAFETY: inside the allocation: the hover read's displacement.
        unsafe { ((image.base + 0x2322fec + 4) as *mut u8).write(0x48) };
        let before = image.bytes().to_vec();
        assert_eq!(install_for(&table, image.base, &identity(&table), client).unwrap_err().name(), "output-size-site-bytes");
        assert_eq!(image.bytes(), &before[..]);
    }
}

#[test]
fn the_cursor_rows_decode_their_registers_and_refuse_other_shapes() {
    let table = table();
    for (name, reg) in [("map_cursor_read_hover", 0u8), ("map_cursor_read_marker", 6), ("map_cursor_read_unproject", 0)] {
        let Row::CursorRead { register, norm_offset, .. } = decode(by_name(&table, name)).unwrap() else { panic!() };
        assert_eq!((register, norm_offset), (reg, 0xa8));
    }
    let Row::CursorWrite { load_len, axis, .. } = decode(by_name(&table, "map_cursor_write_y")).unwrap() else { panic!() };
    assert_eq!((load_len, axis), (5, 1));
    // Another displacement, another load register, a pass that changes more
    // than the source register.
    let hashed = |mut row: enginehook_seam::sitetable::SiteEntry| {
        row.blake3 = blake3::hash(&row.bytes).to_hex().to_string();
        row
    };
    let mut read = by_name(&table, "map_cursor_read_get").clone();
    read.bytes[4] = 0x48;
    assert!(decode(&hashed(read)).is_err());
    let mut write = by_name(&table, "map_cursor_write_x").clone();
    write.bytes[3] = 0x03;
    assert!(decode(&hashed(write)).is_err());
    let mut pass = by_name(&table, "map_cursor_pass").clone();
    pass.bytes[8] = 0x48;
    assert!(decode(&hashed(pass)).is_err());
}

#[test]
fn a_table_without_a_cursor_reader_is_refused() {
    let mut table = table();
    table.sites.retain(|s| s.name != "map_cursor_read_norm");
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    assert_eq!(install_for(&table, image.base, &identity(&table), (3440, 1440)).unwrap_err().name(), "output-size-site-row");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn the_plan_is_none_at_the_authored_root_and_centres_a_wider_one() {
    let near = |a: f32, b: f32| (a - b).abs() < 1e-2;
    assert_eq!(map_cursor::plan(AUTHORED, AUTHORED), Ok(None));
    // 3440x1440: root 5160x2160, the pane 660 to the right.
    let p = map_cursor::plan(AUTHORED, (5160, 2160)).unwrap().unwrap();
    assert_eq!(p.physical, [5160.0, 2160.0]);
    assert!(near(p.inv, 1.0) && near(p.off[0], -660.0) && near(p.off[1], 0.0));
    let ui = p.to_ui([2580.0, 1080.0]);
    assert!(near(ui[0], 1920.0) && near(ui[1], 1080.0), "the root's centre is the pane's centre");
    // 32:9: root 7680x2160, the pane 1920 to the right.
    let p = map_cursor::plan(AUTHORED, (7680, 2160)).unwrap().unwrap();
    assert!(near(p.inv, 1.0) && near(p.off[0], -1920.0) && near(p.off[1], 0.0));
    assert_eq!(map_cursor::plan(AUTHORED, (0, 2160)).unwrap_err().name(), "output-size-empty");
}

/// An executable copy of `code`, freed on drop.
struct Code(usize);

impl Code {
    fn new(code: &[u8]) -> Code {
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};
        // SAFETY: a fresh page, written, then made executable (never both).
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) as usize;
            assert_ne!(page, 0);
            std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
            let mut old = 0u32;
            assert_ne!(VirtualProtect(page as *const c_void, 0x1000, PAGE_EXECUTE_READ, &mut old), 0);
            Code(page)
        }
    }
}

impl Drop for Code {
    fn drop(&mut self) {
        // SAFETY: the page made in `new`.
        unsafe { VirtualFree(self.0 as *mut c_void, 0, MEM_RELEASE) };
    }
}

fn lanes(v: std::arch::x86_64::__m128) -> [f32; 4] {
    // SAFETY: a 16-byte vector as four f32.
    unsafe { std::mem::transmute(v) }
}

#[test]
fn the_read_stubs_give_the_titles_pixels_from_the_normalized_position() {
    use std::arch::x86_64::__m128;
    let table = table();
    let mut object = vec![0u8; 0x200];
    object[0xa8..0xac].copy_from_slice(&0.25f32.to_le_bytes());
    object[0xac..0xb0].copy_from_slice(&0.75f32.to_le_bytes());
    // The binding holds pane units, which the readers must not see.
    object[0x140..0x144].copy_from_slice(&630.0f32.to_le_bytes());
    let physical = [5160.0f32, 2160.0];
    let want = [0.25f32 * 5160.0, 0.75 * 2160.0, 0.0, 0.0];
    let Row::CursorRead { bytes, register, norm_offset, .. } = decode(by_name(&table, "map_cursor_read_get")).unwrap() else {
        panic!()
    };
    let stub = map_cursor::read_stub(bytes, register, norm_offset, physical);
    assert!(stub.len() <= 48);
    let code = Code::new(&stub);
    let out: __m128;
    // SAFETY: the stub reads [rdi+0xa8] and its own data, writes xmm0 only.
    unsafe {
        std::arch::asm!("call {f}", f = in(reg) code.0, in("rdi") object.as_ptr(), out("xmm0") out);
    }
    assert_eq!(lanes(out), want);
    let Row::CursorRead { bytes, register, norm_offset, .. } = decode(by_name(&table, "map_cursor_read_marker")).unwrap() else {
        panic!()
    };
    let code = Code::new(&map_cursor::read_stub(bytes, register, norm_offset, physical));
    let out: __m128;
    // SAFETY: as above, with rcx and xmm6.
    unsafe {
        std::arch::asm!("call {f}", f = in(reg) code.0, in("rcx") object.as_ptr(), out("xmm6") out);
    }
    assert_eq!(lanes(out), want);
}

#[test]
fn the_write_stubs_publish_pane_units_and_keep_the_lea() {
    use std::arch::x86_64::__m128;
    let table = table();
    let plan = map_cursor::plan(AUTHORED, (5160, 2160)).unwrap().unwrap();
    let object = vec![0u8; 0x200];
    let px = [1290.0f32, 1620.0];
    let want = plan.to_ui(px);
    for (name, axis) in [("map_cursor_write_x", 0usize), ("map_cursor_write_y", 1)] {
        let Row::CursorWrite { bytes, load_len, .. } = decode(by_name(&table, name)).unwrap() else { panic!() };
        let stub = map_cursor::write_stub(bytes, load_len, plan.inv, plan.off[axis]);
        assert!(stub.len() <= 48);
        let code = Code::new(&stub);
        let (value, lea): (__m128, usize);
        // SAFETY: the stub reads [rbx(+4)] and its own data and writes xmm1
        // and the lea's register (rsi for x, rcx for y); rbx is restored.
        unsafe {
            if axis == 0 {
                std::arch::asm!("push rbx", "mov rbx, {p}", "call {f}", "pop rbx",
                    p = in(reg) px.as_ptr(), f = in(reg) code.0, in("rdi") object.as_ptr(),
                    out("xmm1") value, out("rsi") lea);
            } else {
                std::arch::asm!("push rbx", "mov rbx, {p}", "call {f}", "pop rbx",
                    p = in(reg) px.as_ptr(), f = in(reg) code.0, in("rdi") object.as_ptr(),
                    out("xmm1") value, out("rcx") lea);
            }
        }
        assert_eq!(lanes(value)[0], want[axis]);
        assert_eq!(lea, object.as_ptr() as usize + 0x140 + 4 * axis);
    }
    assert!((want[0] - 630.0).abs() < 1e-2 && (want[1] - 1620.0).abs() < 1e-2);
}
