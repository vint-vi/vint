use crate::output_size::install::{Row, decode, install_for};
use crate::output_size::tests::{FakeImage, by_name, identity, table};
use crate::output_size::wide::wide_canvas::{self, Canvas, Movie};

const CANVAS: Canvas =
    Canvas { getter: 0, fit_at: 0xe8, mode_at: 0x1c, own_at: 0x155, design_at: 0x98, stretch: 1, authored: [3840.0, 2160.0] };
const MOVIE: Movie =
    Movie { mode_at: 0xf0, no_border: 3, view_at: 0xb0, scissor_at: 0xc0, flags_at: 0xd0, use_scissor: 4, stage: (16, 9) };
const WRITTEN: [&str; 3] = ["canvas_design_call", "movie_view_update", "movie_scale_mode"];

#[test]
fn the_rows_give_the_records_offsets() {
    let table = table();
    let Row::CanvasCall { getter_rva, .. } = decode(by_name(&table, "canvas_design_call")).unwrap() else { panic!() };
    assert_eq!(getter_rva, 0x7bcd50);
    let Row::CanvasFit { fit_at, .. } = decode(by_name(&table, "canvas_fit_object")).unwrap() else { panic!() };
    assert_eq!(fit_at, CANVAS.fit_at);
    let Row::CanvasGetter { own_at, design_at, .. } = decode(by_name(&table, "canvas_design_getter")).unwrap() else { panic!() };
    assert_eq!((own_at, design_at), (CANVAS.own_at, CANVAS.design_at));
    let Row::CanvasMode { mode_at, stretch, .. } = decode(by_name(&table, "canvas_fit_mode")).unwrap() else { panic!() };
    assert_eq!((mode_at, stretch), (CANVAS.mode_at, CANVAS.stretch));
    let Row::MovieUpdate { movie, .. } = decode(by_name(&table, "movie_view_update")).unwrap() else { panic!() };
    assert_eq!(Movie { mode_at: MOVIE.mode_at, no_border: MOVIE.no_border, ..movie }, MOVIE);
    let Row::MovieMode { mode_at, no_border, show_all, .. } = decode(by_name(&table, "movie_scale_mode")).unwrap() else { panic!() };
    assert_eq!((mode_at, no_border, show_all), (0xf0, 3, 1));
}

#[test]
fn rows_of_another_shape_are_refused() {
    let table = table();
    // (row, byte to change): another register kept, a call elsewhere, another
    // base register, a getter that tests another value, a mode load from
    // another register, another prologue, a load from another register.
    for (name, at) in [
        ("canvas_fit_entry", 2),
        ("canvas_design_call", 1),
        ("canvas_fit_object", 2),
        ("canvas_design_getter", 6),
        ("canvas_fit_mode", 6),
        ("movie_view_update", 7),
        ("movie_scale_mode", 1),
    ] {
        let mut row = by_name(&table, name).clone();
        row.bytes[at] ^= 0x01;
        row.blake3 = blake3::hash(&row.bytes).to_hex().to_string();
        assert!(decode(&row).is_err(), "{name}");
    }
}

#[test]
fn a_16_9_start_writes_none_of_the_wide_rows() {
    let table = table();
    let image = FakeImage::new(&table);
    install_for(&table, image.base, &identity(&table), (2560, 1440)).expect("installed");
    for name in WRITTEN {
        let row = by_name(&table, name);
        let rva = row.rva.unwrap() as usize;
        assert_eq!(&image.bytes()[rva..rva + row.bytes.len()], &row.bytes[..], "{name}");
    }
}

#[test]
fn a_wide_start_routes_the_design_call_the_mode_load_and_the_view_update() {
    let table = table();
    let image = FakeImage::new(&table);
    install_for(&table, image.base, &identity(&table), (5120, 1440)).expect("installed");
    let now = |name: &str| {
        let row = by_name(&table, name);
        let rva = row.rva.unwrap() as usize;
        (image.bytes()[rva..rva + row.bytes.len()].to_vec(), row.bytes.clone())
    };
    let (call, old) = now("canvas_design_call");
    assert!(call[0] == 0xE8 && call != old);
    let (load, _) = now("movie_scale_mode");
    assert_eq!((load[0], load[5]), (0xE8, 0x90));
    let (entry, _) = now("movie_view_update");
    assert_eq!(entry[0], 0xE9);
    for name in ["canvas_fit_entry", "canvas_fit_object", "canvas_design_getter", "canvas_fit_mode"] {
        let (bytes, old) = now(name);
        assert_eq!(bytes, old, "{name}");
    }
}

#[test]
fn a_table_whose_design_call_misses_the_getter_row_is_refused() {
    let mut table = table();
    table.sites.retain(|s| s.name != "canvas_design_getter");
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    assert_eq!(install_for(&table, image.base, &identity(&table), (3440, 1440)).unwrap_err().name(), "output-size-site-row");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn only_an_authored_canvas_in_a_wider_view_is_widened() {
    let authored = CANVAS.authored;
    assert_eq!(wide_canvas::widened(authored, authored, [5160.0, 2160.0]), Some(5160.0));
    assert_eq!(wide_canvas::widened(authored, authored, [3440.0, 1440.0]), Some(5160.0));
    assert_eq!(wide_canvas::widened(authored, authored, [7680.0, 2160.0]), Some(7680.0));
    assert_eq!(wide_canvas::widened(authored, authored, [3840.0, 2160.0]), None);
    assert_eq!(wide_canvas::widened(authored, authored, [1600.0, 1200.0]), None);
    assert_eq!(wide_canvas::widened(authored, authored, [5160.0, 0.0]), None);
    // Already widened, or a canvas of another design.
    assert_eq!(wide_canvas::widened(authored, [5160.0, 2160.0], [5160.0, 2160.0]), None);
    assert_eq!(wide_canvas::widened(authored, [1920.0, 1080.0], [5160.0, 2160.0]), None);
}

fn records(mode: u32, own: u8, design: [f32; 2]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut fit = vec![0u8; 0x40];
    fit[0x1c..0x20].copy_from_slice(&mode.to_le_bytes());
    let mut owner = vec![0u8; 0x100];
    owner[0xe8..0xf0].copy_from_slice(&(fit.as_ptr() as usize).to_le_bytes());
    let mut pane = vec![0xAAu8; 0x200];
    pane[0x155] = own;
    pane[0x98..0x9c].copy_from_slice(&design[0].to_le_bytes());
    pane[0x9c..0xa0].copy_from_slice(&design[1].to_le_bytes());
    (fit, owner, pane)
}

fn design_of(pane: &[u8]) -> [f32; 2] {
    [f32::from_le_bytes(pane[0x98..0x9c].try_into().unwrap()), f32::from_le_bytes(pane[0x9c..0xa0].try_into().unwrap())]
}

#[test]
fn the_stretch_canvas_gets_the_views_shape_and_nothing_else_is_written() {
    let view = [5160.0f32, 2160.0];
    let (_fit, owner, mut pane) = records(1, 1, [3840.0, 2160.0]);
    // SAFETY: the three records above.
    unsafe { wide_canvas::widen(&CANVAS, pane.as_mut_ptr(), owner.as_ptr(), &view) };
    assert_eq!(design_of(&pane), [5160.0, 2160.0]);
    assert!(pane[..0x98].iter().chain(&pane[0xa0..0x155]).chain(&pane[0x156..]).all(|&b| b == 0xAA));
    // Again: the same.
    // SAFETY: records made here, as above.
    unsafe { wide_canvas::widen(&CANVAS, pane.as_mut_ptr(), owner.as_ptr(), &view) };
    assert_eq!(design_of(&pane), [5160.0, 2160.0]);
    // Another fit mode, the default design, no fit record: untouched.
    for (mode, own) in [(0u32, 1u8), (2, 1), (3, 1), (1, 0)] {
        let (_fit, owner, mut pane) = records(mode, own, [3840.0, 2160.0]);
        // SAFETY: records made here, as above.
        unsafe { wide_canvas::widen(&CANVAS, pane.as_mut_ptr(), owner.as_ptr(), &view) };
        assert_eq!(design_of(&pane), [3840.0, 2160.0], "mode {mode} own {own}");
    }
    let (_fit, mut owner, mut pane) = records(1, 1, [3840.0, 2160.0]);
    owner[0xe8..0xf0].fill(0);
    // SAFETY: records made here, as above.
    unsafe { wide_canvas::widen(&CANVAS, pane.as_mut_ptr(), owner.as_ptr(), &view) };
    assert_eq!(design_of(&pane), [3840.0, 2160.0]);
}

#[test]
fn the_stage_is_centred_in_a_wider_view_only() {
    assert_eq!(wide_canvas::stage_rect([0, 0, 5160, 2160], (16, 9)), Some([660, 0, 3840, 2160]));
    assert_eq!(wide_canvas::stage_rect([10, 20, 7680, 2160], (16, 9)), Some([1930, 20, 3840, 2160]));
    assert_eq!(wide_canvas::stage_rect([0, 0, 3840, 2160], (16, 9)), None);
    assert_eq!(wide_canvas::stage_rect([0, 0, 1600, 1200], (16, 9)), None);
    assert_eq!(wide_canvas::stage_rect([0, 0, 0, 2160], (16, 9)), None);
}

#[test]
fn a_covering_movie_is_clipped_to_its_stage_and_others_are_left() {
    let movie = |mode: u32, view: [i32; 4]| {
        let mut m = vec![0u8; 0x100];
        m[0xf0..0xf4].copy_from_slice(&mode.to_le_bytes());
        for (i, v) in view.into_iter().enumerate() {
            m[0xb0 + 4 * i..0xb4 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        m[0xd0] = 1;
        m
    };
    let int = |m: &[u8], at: usize| i32::from_le_bytes(m[at..at + 4].try_into().unwrap());
    let mut m = movie(3, [0, 0, 5160, 2160]);
    // SAFETY: the record above.
    unsafe { wide_canvas::clip(&MOVIE, m.as_mut_ptr()) };
    assert_eq!([int(&m, 0xc0), int(&m, 0xc4), int(&m, 0xc8), int(&m, 0xcc)], [660, 0, 3840, 2160]);
    assert_eq!(int(&m, 0xd0), 5);
    for (mode, view) in [(0u32, [0, 0, 5160, 2160]), (1, [0, 0, 5160, 2160]), (3, [0, 0, 3840, 2160])] {
        let mut m = movie(mode, view);
        let before = m.clone();
        // SAFETY: records made here, as above.
        unsafe { wide_canvas::clip(&MOVIE, m.as_mut_ptr()) };
        assert_eq!(m, before, "mode {mode}");
    }
}

#[test]
fn the_mode_stub_reads_no_border_as_show_all() {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
    };
    let table = table();
    let Row::MovieMode { bytes, no_border, show_all, .. } = decode(by_name(&table, "movie_scale_mode")).unwrap() else { panic!() };
    let stub = wide_canvas::mode_stub(bytes, no_border, show_all);
    assert!(stub.len() <= 48 && *stub.last().unwrap() == 0xC3);
    // SAFETY: a fresh page, written, then made executable; freed below.
    let page = unsafe {
        let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) as usize;
        assert_ne!(page, 0);
        std::ptr::copy_nonoverlapping(stub.as_ptr(), page as *mut u8, stub.len());
        let mut old = 0u32;
        assert_ne!(VirtualProtect(page as *const c_void, 0x1000, PAGE_EXECUTE_READ, &mut old), 0);
        page
    };
    for (mode, want) in [(0u32, 0u64), (1, 1), (2, 2), (3, 1), (7, 7)] {
        let mut movie = vec![0u8; 0x100];
        movie[0xf0..0xf4].copy_from_slice(&mode.to_le_bytes());
        let out: u64;
        // SAFETY: the stub reads [rsi+0xf0] and writes rax only.
        unsafe {
            std::arch::asm!("call {f}", f = in(reg) page, in("rsi") movie.as_ptr(), out("rax") out);
        }
        assert_eq!(out, want, "mode {mode}");
    }
    // SAFETY: the page made above.
    unsafe { VirtualFree(page as *mut c_void, 0, MEM_RELEASE) };
}

#[test]
fn the_design_stub_hands_the_owner_and_the_view_over() {
    let stub = wide_canvas::design_stub(0x1122_3344_5566_7788);
    assert_eq!(stub.len(), 29);
    // sub rsp, 28h; mov rdx, rbx; mov r8, rdi; call [rip+5]; add rsp, 28h; ret; the address.
    assert_eq!(&stub[..10], &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xDA, 0x49, 0x89, 0xF8]);
    assert_eq!(&stub[10..21], &[0xFF, 0x15, 0x05, 0, 0, 0, 0x48, 0x83, 0xC4, 0x28, 0xC3]);
    assert_eq!(u64::from_le_bytes(stub[21..].try_into().unwrap()), 0x1122_3344_5566_7788);
}
