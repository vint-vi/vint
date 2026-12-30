//! Our loop for the instance descriptors: its rows against a plain reading of
//! the title's loop, and the call that takes the loop's place.

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

use super::super::instances::{self, SOURCES_NULL};
use super::super::tests::LIST;
use super::*;
use crate::xdxr::decode::pc_instance_flags;

/// Not aligned for the vector loads, as nothing promises it.
const SKEW: usize = 8;

fn random(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// The descriptors the title's loop writes, word by word as its instructions
/// say, and the addresses in them.
fn plain(sources: &[[u32; 24]], select: u64) -> (Vec<u32>, Vec<u64>) {
    let (mut rows, mut named) = (Vec::new(), Vec::new());
    for source in sources {
        let pair = |at: usize| u64::from(source[at]) | u64::from(source[at + 1]) << 32;
        if ((pair(18) >> 24) & select) << 29 == 0 {
            continue;
        }
        for row in 0..3 {
            rows.extend((0..4).map(|column| source[column * 4 + row]));
        }
        let flags = pc_instance_flags((pair(18) >> 59) as u32).unwrap();
        rows.extend([source[16], source[18] & 0xFF_FFFF | u32::from(flags) << 24, source[20], source[21]]);
        named.push(pair(20));
    }
    (rows, named)
}

fn request(sources: *const u32, count: usize, select: u64) -> [u64; 4] {
    [sources as u64, 0, 0x1400_0000 | count as u64, select]
}

#[test]
fn the_rows_are_the_ones_the_title_writes() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut named = Vec::new();
    let mut written = 0;
    for turn in 0..400 {
        let count = 1 + random(&mut seed) as usize % 70;
        // Any bits: a transform is moved, never computed with.
        let sources: Vec<[u32; 24]> = (0..count).map(|_| std::array::from_fn(|_| random(&mut seed) as u32)).collect();
        // One structure, all, the last tested bit, the first past it, none.
        let select = [1 << (random(&mut seed) % 35), u64::MAX, 1 << 34, 1 << 35, 0][turn % 5];
        let mut skewed = vec![0u8; SKEW + count * 96];
        let words: Vec<u8> = sources.iter().flatten().flat_map(|word| word.to_le_bytes()).collect();
        skewed[SKEW..].copy_from_slice(&words);
        let mut out = vec![0xA5u8; SKEW + count * ROW];
        let asked = request(skewed[SKEW..].as_ptr().cast(), count, select);
        // SAFETY: the request, its sources and room for each of them, above.
        let answer = unsafe { write(asked.as_ptr().cast(), out[SKEW..].as_mut_ptr(), &LIST, &mut named) };
        let (rows, addresses) = plain(&sources, select);
        assert_eq!((answer, &named), (Ok(addresses.len() as u32), &addresses), "turn {turn}");
        let rows: Vec<u8> = rows.iter().flat_map(|word| word.to_le_bytes()).collect();
        assert!(out[SKEW..].starts_with(&rows), "turn {turn}");
        assert!(out[SKEW + rows.len()..].iter().all(|&byte| byte == 0xA5), "nothing past the last row");
        written += named.len();
    }
    assert!(written > 1000, "{written} rows compared");
}

#[test]
fn a_request_of_no_sources_writes_nothing_and_a_null_list_is_refused() {
    let mut named = vec![7];
    let ask = |count, named: &mut Vec<u64>| {
        let asked = request(std::ptr::null(), count, 1);
        // SAFETY: refused, or answered, before a source is read or a row written.
        unsafe { write(asked.as_ptr().cast(), std::ptr::null_mut(), &LIST, named) }
    };
    assert_eq!((ask(0, &mut named), named.len()), (Ok(0), 0));
    assert_eq!(ask(1, &mut named), Err(SOURCES_NULL));
}

#[test]
fn a_row_that_places_a_source_otherwise_is_not_the_layout() {
    assert!(is_the_layout(&LIST));
    for other in [
        instances::Layout { stride: 0x68, ..LIST },
        instances::Layout { member: 0x40, ..LIST },
        instances::Layout { address: 0x58, ..LIST },
        instances::Layout { member_shift: 23, ..LIST },
        instances::Layout { member_bits: 34, ..LIST },
    ] {
        assert!(!is_the_layout(&other));
    }
}

extern "system" fn stand_in(request: u64, to: u64) -> u32 {
    assert_eq!((request, to), (0x1111_2222_3333, 0x4444_5555_6666));
    42
}

/// The bytes over the loop run as the title's code would run them: the
/// request in `rsi`, the destination in `r12`, the answer in `ebx`.
#[test]
fn the_call_over_the_loop_hands_the_titles_registers_over_and_goes_on_after_it() {
    const LOOP: usize = 0x40;
    const EXIT: usize = 0x120;
    // SAFETY: a fresh allocation, left to the end of the tests.
    let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) } as usize;
    assert_ne!(page, 0);
    let put = |at: usize, bytes: &[u8]| {
        // SAFETY: inside the page, before anything runs there.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (page + at) as *mut u8, bytes.len()) }
    };
    // push rsi / push r12 / push rbx / sub rsp, 20h / mov rsi, rcx / mov r12, rdx / jmp the loop
    put(0, &[0x56, 0x41, 0x54, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0x49, 0x89, 0xD4, 0xEB, (LOOP - 16) as u8]);
    put(0x200, &near_jump(stand_in as *const () as usize));
    put(LOOP, &call_over_the_loop(page + LOOP, page + 0x200, page + EXIT).unwrap());
    // mov eax, ebx / add rsp, 20h / pop rbx / pop r12 / pop rsi / ret
    put(EXIT, &[0x89, 0xD8, 0x48, 0x83, 0xC4, 0x20, 0x5B, 0x41, 0x5C, 0x5E, 0xC3]);
    // SAFETY: the function just written, which keeps the caller's registers.
    let run = unsafe { std::mem::transmute::<usize, extern "system" fn(u64, u64) -> u32>(page) };
    assert_eq!(run(0x1111_2222_3333, 0x4444_5555_6666), 42);
    assert_eq!(call_over_the_loop(0, 1 << 32, 0), None, "out of reach");
}

#[test]
fn the_rows_cover_the_titles_loop_and_say_where_it_goes_on() {
    let table = SiteTable::parse(include_str!("../../../sites/bvh-memory.toml")).unwrap();
    assert_eq!(super::super::install::loop_exit_of(&table), Ok(0x758db));
}
