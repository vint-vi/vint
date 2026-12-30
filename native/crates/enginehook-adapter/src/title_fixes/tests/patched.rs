//! The fixes of one place in the title's code, run as code, and the clock of
//! the save wait.

use std::time::{Duration, Instant};

use windows_sys::Win32::System::Memory::PAGE_EXECUTE_READWRITE;

use super::super::save_wait::Clock;
use super::*;

/// Code in a page of its own, with room for data behind it.
pub(super) struct Page(pub(super) usize);

impl Page {
    /// Where a test may keep data.
    const DATA: usize = 0x800;

    pub(super) fn new(pieces: &[(usize, &[u8])]) -> Page {
        // SAFETY: a page of our own, given back by `drop`.
        let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(page, 0);
        for (at, code) in pieces {
            assert!(at + code.len() <= 0x1000);
            // SAFETY: inside the page.
            unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (page + at) as *mut u8, code.len()) };
        }
        Page(page)
    }

    fn data(&self) -> *mut u64 {
        (self.0 + Page::DATA) as *mut u64
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: the page made in `new`.
        unsafe { VirtualFree(self.0 as *mut c_void, 0, MEM_RELEASE) };
    }
}

/// The address, the title's bytes and ours of a patch row.
fn patched(name: &str) -> (usize, Vec<u8>, Vec<u8>) {
    let table = table();
    let row = decode(table.sites.iter().find(|row| row.name == name).unwrap()).unwrap();
    let Form::Patch { to } = &row.form else { panic!("{name} is a patch") };
    (row.rva, row.bytes.to_vec(), to.clone())
}

/// An operand relative to the next instruction, for code moved into a page:
/// where its four bytes are, where that instruction starts, what it names in
/// the title, and what it is to name in the page.
type Operand = (usize, usize, usize, usize);

/// `code` of the title at `rva`, to run at `at` of a page.
fn moved(code: &[u8], rva: usize, at: usize, operands: &[Operand]) -> Vec<u8> {
    let mut code = code.to_vec();
    for &(operand, next, named, here) in operands {
        let bytes = &mut code[operand..operand + 4];
        let displacement = i32::from_le_bytes((&*bytes).try_into().unwrap());
        assert_eq!((rva + next).checked_add_signed(displacement as isize), Some(named), "operand at {operand}");
        bytes.copy_from_slice(&(here as i32 - (at + next) as i32).to_le_bytes());
    }
    code
}

/// How many frames and seconds pass until a request that may take 100 frames
/// is given up, looked at once a frame of `per_second`.
fn given_up(per_second: f64) -> (u32, f64) {
    let start = Instant::now();
    let mut clock = Clock::new();
    let limit = clock.at(7, start) + 100;
    let passed = |frames: u32| f64::from(frames) / per_second;
    let frames = (1..).find(|n| clock.at(7 + n, start + Duration::from_secs_f64(passed(*n))) > limit).unwrap();
    (frames, passed(frames))
}

#[test]
fn a_save_waits_its_time_at_any_frame_rate() {
    // As the title made for 30 frames a second, or slower: 101 frames.
    assert!((101..=102).contains(&given_up(30.0).0));
    assert_eq!(given_up(12.0).0, 101);
    for per_second in [45.0, 60.0, 120.0, 400.0] {
        let (frames, seconds) = given_up(per_second);
        assert!(frames > 101 && (3.33..3.45).contains(&seconds), "{per_second}: {frames} frames, {seconds} s");
    }
}

#[test]
fn the_save_clock_stands_still_with_the_title_and_never_runs_ahead() {
    let start = Instant::now();
    let after = |seconds: u64| start + Duration::from_secs(seconds);
    let mut clock = Clock::new();
    assert_eq!(clock.at(u32::MAX, start), 0);
    // Paused for a minute.
    assert_eq!(clock.at(u32::MAX, after(60)), 0);
    // Three long frames, one of them past the counter's end.
    assert_eq!(clock.at(2, after(90)), 3);
}

#[test]
fn the_probe_grid_keeps_the_limit_it_starts_with() {
    let (rva, title, ours) = patched("probe_grid_limit");
    const HEAD: [u8; 2] = [0x41, 0x57]; // push r15
    const TAIL: [u8; 6] = [0x44, 0x89, 0xF8, 0x41, 0x5F, 0xC3]; // mov eax, r15d; pop r15; ret
    let limit = |code: &[u8], held: u64| {
        let page = Page::new(&[(0, &[&HEAD[..], code, &TAIL].concat())]);
        // SAFETY: the page's own code and data; it keeps `r15`.
        unsafe {
            page.data().write(held);
            std::mem::transmute::<usize, extern "system" fn() -> u32>(page.0)()
        }
    };
    let title = moved(&title, rva, HEAD.len(), &[(3, 7, 0x6b4_dc88, Page::DATA)]);
    assert_eq!((limit(&title, 32), limit(&title, 8)), (32, 8), "the title's holds what Ultra left");
    assert_eq!((limit(&ours, 32), limit(&ours, 8)), (32, 32));
}

#[test]
fn a_queue_of_tests_ends_when_it_is_empty_itself() {
    let (rva, title, ours) = patched("probe_queue_next");
    // `(list, element, test)`: `rsi` the list, its elements from +8 in `r15`,
    // `rbx` the finished one, `r12` its test.
    const ENTER: [u8; 26] = [
        0x53, 0x56, 0x41, 0x54, 0x41, 0x57, // push rbx, rsi, r12, r15
        0x48, 0x83, 0xEC, 0x28, // sub rsp, 28h
        0x48, 0x89, 0xCE, // mov rsi, rcx
        0x4C, 0x8D, 0x79, 0x08, // lea r15, [rcx+8]
        0x48, 0x89, 0xD3, // mov rbx, rdx
        0x4D, 0x89, 0xC4, // mov r12, r8
        0x90, 0x90, 0xE9, // jmp to the step
    ];
    // Behind the step, where the title's function ends.
    const LEAVE: [u8; 13] = [0x31, 0xC0, 0x48, 0x83, 0xC4, 0x28, 0x41, 0x5F, 0x41, 0x5C, 0x5E, 0x5B, 0xC3];
    // memmove down: `rdi` and `rsi` kept around `rep movsb`.
    const MOVE: [u8; 16] = [0x57, 0x56, 0x48, 0x89, 0xCF, 0x48, 0x89, 0xD6, 0x4C, 0x89, 0xC1, 0xF3, 0xA4, 0x5E, 0x5F, 0xC3];
    // The head of the title's loop, 22h bytes before the step: here it answers 1.
    const AT: usize = 0x100;
    const HEAD: [u8; 7] = [0xB8, 1, 0, 0, 0, 0xEB, 0x22 - 7 + 47 + 2];
    const SHARED: usize = 0x763_a938;
    const MEMMOVE: usize = 0x5f4_0570;
    let count = Page::DATA + 0x100;
    let run = |code: &[u8], held: &[u64], finished: usize| {
        assert_eq!(code.len(), 47);
        let jump = (AT as i32 - (ENTER.len() as i32 + 4)).to_le_bytes();
        let page = Page::new(&[(0, &[&ENTER[..], &jump].concat()), (AT - 0x22, &HEAD), (AT, code), (AT + 47, &LEAVE), (0x200, &MOVE)]);
        let list = page.data();
        // SAFETY: the page's own code and data; it keeps the registers a
        // function must. The test's flag is at +20h of it.
        unsafe {
            (list as *mut u32).add(1).write(held.len() as u32);
            list.add(1).copy_from_nonoverlapping(held.as_ptr(), held.len());
            let shared = (page.0 + count) as *mut u8;
            shared.write(9);
            let test = list.add(0x40);
            test.add(4).write(u64::MAX);
            let step: extern "system" fn(*mut u64, *mut u64, *mut u64) -> u32 = std::mem::transmute(page.0);
            let again = step(list, list.add(1 + finished), test);
            assert_eq!((shared.read(), test.add(4).read()), (8, u64::from(u32::MAX) << 32));
            let left = (list as *const u32).add(1).read() as usize;
            (again, std::slice::from_raw_parts(list.add(1), left).to_vec())
        }
    };
    let title = moved(&title, rva, AT, &[(18, 22, SHARED, count), (33, 37, MEMMOVE, 0x200)]);
    let ours = moved(&ours, rva, AT, &[(16, 20, SHARED, count), (34, 38, MEMMOVE, 0x200)]);
    for code in [&title, &ours] {
        assert_eq!(run(code, &[1, 2, 3], 0), (1, vec![2, 3]));
        assert_eq!(run(code, &[1, 2, 3], 2), (1, vec![1, 2]));
    }
    assert_eq!(run(&title, &[1], 0), (1, vec![]), "the title goes on with an empty queue");
    assert_eq!(run(&ours, &[1], 0), (0, vec![]));
}

#[test]
fn glass_after_the_water_gets_the_scene_behind_it() {
    let (_, title, ours) = patched("glass_without_scene");
    // `(list, after water)` in `esi` and `edi`; answers the title's `je`.
    const HEAD: [u8; 6] = [0x56, 0x57, 0x89, 0xCE, 0x89, 0xD7]; // push rsi, rdi; mov esi, ecx; mov edi, edx
    const TAIL: [u8; 9] = [0x0F, 0x94, 0xC0, 0x0F, 0xB6, 0xC0, 0x5F, 0x5E, 0xC3]; // sete al; movzx eax, al; pop; ret
    let black = |code: &[u8], list: u32, after_water: u32| {
        let page = Page::new(&[(0, &[&HEAD[..], code, &TAIL].concat())]);
        // SAFETY: the page's own code; it keeps the registers a function must.
        unsafe { std::mem::transmute::<usize, extern "system" fn(u32, u32) -> u32>(page.0)(list, after_water) != 0 }
    };
    for list in 0..0x40 {
        let glass = list == 0xB || list == 0x2B;
        for after_water in [0, 1] {
            assert_eq!(black(&title, list, after_water), glass);
            assert_eq!(black(&ours, list, after_water), glass && after_water == 0, "{list:#x} {after_water}");
        }
    }
}

#[test]
fn a_hair_box_is_queued_when_the_sun_is_traced() {
    let (rva, title, ours) = patched("hair_box_flag");
    // `(flags + 10h)` as `rbp`; behind the window the title's other way in
    // (`mov eax, [rbp-10h]; xor ecx, ecx`), then our end.
    const HEAD: [u8; 4] = [0x55, 0x48, 0x89, 0xCD]; // push rbp; mov rbp, rcx
    const TAIL: [u8; 14] = [0x8B, 0x45, 0xF0, 0x31, 0xC9, 0x25, 0xFF, 0xFF, 0xFF, 0xEF, 0x09, 0xC8, 0x5D, 0xC3];
    const BYTES: usize = Page::DATA + 0x10;
    let flags = |code: &[u8], lamps: [u8; 3], sun: &[u64]| {
        let page = Page::new(&[(0, &[&HEAD[..], code, &TAIL].concat()), (BYTES, &lamps)]);
        // SAFETY: the page's own code and data; it keeps `rbp`.
        unsafe {
            page.data().write(sun.as_ptr() as u64);
            page.data().add(1).write(0xFEED_BEEF);
            std::mem::transmute::<usize, extern "system" fn(usize) -> u32>(page.0)(page.0 + Page::DATA + 0x18)
        }
    };
    let lamps = [(2, 7, 0x8d7_aae0, BYTES), (11, 15, 0x8d5_9c29, BYTES + 1), (17, 21, 0x8d5_9c28, BYTES + 2)];
    let title = moved(&title, rva, HEAD.len(), &lamps);
    let ours = moved(&ours, rva, HEAD.len(), &[(3, 7, 0x8fd_c570, Page::DATA)]);
    const WITH: u32 = 0xFEED_BEEF;
    const WITHOUT: u32 = WITH & !(1 << 28);
    let mut sun = vec![0u64; 0x250 / 8];
    for (level, made) in [(4, 0), (4, 1 << 40), (5, 0), (5, 1 << 40), (6, 1)] {
        (sun[1], sun[0x248 / 8]) = (level, made);
        let expected = if level >= 5 && made != 0 { WITH } else { WITHOUT };
        for bytes in [[0, 0, 0], [1, 1, 0], [1, 0, 1]] {
            assert_eq!(flags(&ours, bytes, &sun), expected, "{level} {made:#x} {bytes:?}");
            // The title's own follows the lamps, whatever the sun does.
            assert_eq!(flags(&title, bytes, &sun), if bytes[0] != 0 { WITH } else { WITHOUT });
        }
    }
}

#[test]
fn the_shadows_take_the_effect_there_is() {
    let (rva, title, ours) = patched("shadow_effect");
    // `(phase)` in `rsi`: `rcx` as the title's next call gets it.
    const HEAD: [u8; 4] = [0x56, 0x48, 0x89, 0xCE]; // push rsi; mov rsi, rcx
    const TAIL: [u8; 5] = [0x48, 0x89, 0xC8, 0x5E, 0xC3]; // mov rax, rcx; pop rsi; ret
    let mut phase = vec![0u64; 0x49e8 / 8];
    phase[0x49e0 / 8] = 0xF4EED;
    let effect = |code: &[u8]| {
        let page = Page::new(&[(0, &[&HEAD[..], code, &TAIL].concat())]);
        // SAFETY: the page's own code and data; it keeps `rsi`.
        unsafe {
            page.data().write(0x4EA1);
            std::mem::transmute::<usize, extern "system" fn(*const u64) -> u64>(page.0)(phase.as_ptr())
        }
    };
    assert_eq!(effect(&title), 0xF4EED);
    assert_eq!(effect(&moved(&ours, rva, HEAD.len(), &[(3, 7, 0x84d_ca20, Page::DATA)])), 0x4EA1);
}
