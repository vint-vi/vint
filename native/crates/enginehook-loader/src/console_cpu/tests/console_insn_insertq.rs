use super::*;
use std::{
    arch::{asm, x86_64::__m256i},
    ffi::c_void,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
use windows_sys::Win32::System::{
    Diagnostics::Debug::{CONTEXT, RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER},
    Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc},
};

const RET: u8 = 0xc3;
/// Where the instructions of a thunk start, and its `ret`.
const STEPS: [usize; 11] = [0, 5, 10, 15, 20, 25, 29, 38, 43, 48, 53];

/// Fresh memory, never given back.
fn page() -> usize {
    let at = unsafe { VirtualAlloc(std::ptr::null(), 0x10000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) } as usize;
    assert_ne!(at, 0);
    at
}

fn put(at: usize, bytes: &[u8]) {
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) };
}

fn get(at: usize, len: usize) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec()
}

/// The title's encoding: 6 bytes, or 7 if a register needs a REX prefix.
fn encoded(what: Insertq) -> Vec<u8> {
    let Insertq { dst, src, len, idx } = what;
    let rex = 0x40 | (dst >> 3) << 2 | src >> 3;
    let mut code = vec![0xf2];
    code.extend((rex != 0x40).then_some(rex));
    code.extend([0x0f, 0x78, 0xc0 | (dst & 7) << 3 | src & 7, len, idx]);
    code
}

/// A function at `at` that is the instruction and a `ret`.
fn function(at: usize, what: Insertq) -> Vec<u8> {
    let old = encoded(what);
    put(at, &old);
    put(at + old.len(), &[RET]);
    old
}

/// What the illegal-instruction handler does for a fault at `at`.
fn fault(at: usize) -> CONTEXT {
    let mut ctx = CONTEXT { Rip: at as u64, ..Default::default() };
    assert_eq!(unsafe { super::super::emulate(&mut ctx) }, -1);
    ctx
}

type Wide = [u64; 4];

/// Calls `code` with these registers and arithmetic flags; the registers and
/// flags after it. The stack pointer must come back.
fn run(code: usize, regs: &[Wide; 16], flags: u64) -> ([Wide; 16], u64) {
    let mut x: [__m256i; 16] = unsafe { std::mem::transmute(*regs) };
    let mut flags = flags | 0x202;
    let moved: u64;
    unsafe {
        asm!(
            "mov {sp}, rsp",
            "push {flags}",
            "popfq",
            "call {code}",
            "pushfq",
            "pop {flags}",
            "sub {sp}, rsp",
            sp = out(reg) moved, flags = inout(reg) flags, code = in(reg) code,
            inout("ymm0") x[0], inout("ymm1") x[1], inout("ymm2") x[2], inout("ymm3") x[3],
            inout("ymm4") x[4], inout("ymm5") x[5], inout("ymm6") x[6], inout("ymm7") x[7],
            inout("ymm8") x[8], inout("ymm9") x[9], inout("ymm10") x[10], inout("ymm11") x[11],
            inout("ymm12") x[12], inout("ymm13") x[13], inout("ymm14") x[14], inout("ymm15") x[15],
        );
    }
    assert_eq!(moved, 0, "the stack pointer");
    (unsafe { std::mem::transmute::<[__m256i; 16], [Wide; 16]>(x) }, flags)
}

/// Sixteen registers with nothing in common.
fn registers() -> [Wide; 16] {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    [(); 16].map(|()| {
        [(); 4].map(|()| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        })
    })
}

/// Runs `code` as `what` and checks every register and flag.
fn check(code: usize, what: Insertq) {
    let before = registers();
    let (dst, src) = (usize::from(what.dst), usize::from(what.src));
    let mut wanted = before;
    wanted[dst][0] = decode::insertq(before[dst][0], before[src][0], what.len, what.idx);
    wanted[dst][1] = 0;
    // None, then carry, parity, adjust, zero, sign and overflow.
    for flags in [0x202, 0xad7] {
        assert_eq!(run(code, &before, flags), (wanted, flags), "{what:?}");
    }
}

/// The fields of the title, and the edges.
const FIELDS: [(u8, u8); 14] = [
    (8, 0), (24, 0), (16, 16), (16, 48), (8, 8), (8, 16), (8, 24), (0, 0), (1, 0), (1, 63), (63, 0), (63, 1), (32, 32), (0xc8, 0x48),
];

#[test]
fn a_thunk_does_what_the_emulator_does_for_every_register_pair() {
    let at = page();
    for (dst, src) in (0..16).flat_map(|d| (0..16).map(move |s| (d, s))) {
        for (len, idx) in FIELDS {
            let what = Insertq { dst, src, len, idx };
            put(at, &what.slot().unwrap());
            check(at, what);
        }
    }
}

#[test]
fn a_thunk_does_every_field() {
    let at = page();
    for (len, idx) in (0..64).flat_map(|l| (0..64).map(move |i| (l, i))) {
        let what = Insertq { dst: 1, src: 2, len, idx };
        let width = if len == 0 { 64 } else { len };
        assert_eq!(what.slot().is_some(), width + idx <= 64);
        if let Some(slot) = what.slot() {
            put(at, &slot);
            check(at, what);
        }
    }
}

/// The emulator, and so the thunk, against a processor that has the instruction.
#[test]
fn the_processors_own_instruction_agrees() {
    if !is_x86_feature_detected!("sse4a") {
        return;
    }
    let at = page();
    for (dst, src) in [(0, 1), (1, 2), (0, 0), (9, 7), (14, 13), (11, 12), (3, 15)] {
        for (len, idx) in FIELDS {
            function(at, Insertq { dst, src, len, idx });
            let before = registers();
            let (after, flags) = run(at, &before, 0xad7);
            let (dst, src) = (usize::from(dst), usize::from(src));
            assert_eq!(after[dst][0], decode::insertq(before[dst][0], before[src][0], len, idx));
            assert_eq!(after[dst][2..], before[dst][2..], "the upper half of the wide register stays");
            assert_eq!(flags, 0xad7);
        }
    }
}

#[test]
fn a_fault_makes_the_place_a_call() {
    let base = page();
    // The two lengths, at the start of a 16-byte block and at its end.
    for (k, (dst, src)) in [(1, 2), (9, 7), (0, 0), (14, 13)].into_iter().enumerate() {
        let what = Insertq { dst, src, len: 16, idx: 16 };
        let len = encoded(what).len();
        for (block, at) in [(0, 0), (1, 16 - len)] {
            let at = base + k * 64 + block * 32 + at;
            let old = function(at, what);
            assert_eq!(fault(at).Rip as usize, at + len, "the first time it is emulated");
            let new = get(at, len);
            assert_eq!((new[0], &new[5..]), (0xe8, if len == 6 { &[0x90][..] } else { &[0x66, 0x90] }));
            assert_eq!(get(at + len, 1), [RET]);
            check(at, what);

            // A thread that faulted on the old bytes and finds the new ones runs the call.
            let late = fault(at);
            assert_eq!(late.Rip as usize, at);
            assert_ne!(old, new);
        }
    }
}

#[test]
fn what_cannot_be_replaced_is_emulated_each_time() {
    let base = page();
    let what = Insertq { dst: 0, src: 0, len: 8, idx: 8 };
    // Across two blocks, a field past bit 63, and the register form.
    let (across, past) = (base + 14, base + 64);
    function(across, what);
    function(past, Insertq { len: 16, idx: 56, ..what });
    let register = base + 128;
    put(register, &[0xf2, 0x0f, 0x79, 0xc1]);
    for (at, len) in [(across, 6), (past, 6), (register, 4)] {
        let old = get(at, len);
        for _ in 0..2 {
            assert_eq!(fault(at).Rip as usize, at + len);
            assert_eq!(get(at, len), old);
        }
    }
    assert!(!what.replaceable(across, 6) && what.replaceable(base, 6));
    assert!(!what.replaceable(base, 5) && !what.replaceable(base, 8));
}

#[test]
fn a_stack_walk_from_anywhere_in_a_thunk_finds_the_caller() {
    let at = page();
    let what = Insertq { dst: 9, src: 7, len: 8, idx: 0 };
    let old = function(at, what);
    let mut rewrites = Rewrites::new();
    assert!(rewrites.replace_insertq(at, &old, what));
    let distance = i32::from_le_bytes(get(at + 1, 4).try_into().unwrap());
    let thunk = (at as i64 + 5 + i64::from(distance)) as usize;
    let ret = *STEPS.last().unwrap();
    assert_eq!(get(thunk + ret, 1), [RET]);
    assert_eq!(get(thunk + STEPS[9], 5), EPILOG[..5]);

    // The title's stack pointer at the instruction; the call pushed below it.
    let title = page() as u64 + 64;
    put(title as usize - 8, &(at + 5).to_le_bytes());
    for step in STEPS {
        let inside = step >= PROLOG.len() && step < ret;
        let mut ctx = CONTEXT { Rip: (thunk + step) as u64, Rsp: title - 8 - if inside { 24 } else { 0 }, ..Default::default() };
        let mut image = 0;
        let entry = unsafe { RtlLookupFunctionEntry(ctx.Rip, &mut image, std::ptr::null_mut()) };
        assert!(!entry.is_null(), "step {step}");
        let (mut data, mut frame) = (std::ptr::null_mut::<c_void>(), 0);
        unsafe { RtlVirtualUnwind(UNW_FLAG_NHANDLER, image, ctx.Rip, entry, &mut ctx, &mut data, &mut frame, std::ptr::null_mut()) };
        assert_eq!((ctx.Rip, ctx.Rsp), (at as u64 + 5, title), "step {step}");
    }
}

#[test]
fn a_full_region_is_followed_by_another() {
    let at = page();
    let mut rewrites = Rewrites::new();
    for k in 0..SLOTS + 2 {
        let what = Insertq { dst: (k % 16) as u8, src: (k / 16 % 16) as u8, len: 16, idx: (k % 49) as u8 };
        let place = at + k * 16;
        let old = function(place, what);
        assert!(rewrites.replace_insertq(place, &old, what));
        check(place, what);
    }
    assert_eq!(rewrites.thunks.iter().map(|t| t.used).collect::<Vec<_>>(), [SLOTS, 2]);

    // Bytes changed meanwhile: nothing is written and the slot stays free.
    let what = Insertq { dst: 1, src: 2, len: 8, idx: 8 };
    let place = at + 0xf000;
    put(place, &[0x90; 6]);
    assert!(!rewrites.replace_insertq(place, &encoded(what), what));
    assert_eq!((get(place, 6), rewrites.thunks[1].used), (vec![0x90; 6], 2));
}

/// On a processor that has the instruction: threads run the place while it changes.
#[test]
fn a_place_changes_under_running_threads() {
    if !is_x86_feature_detected!("sse4a") {
        return;
    }
    let base = page();
    let before = registers();
    for k in 0..200 {
        let what = Insertq { dst: 0, src: 1, len: 16, idx: 16 };
        // Within eight bytes, and across the middle of the block.
        let at = base + k * 32 + k % 2 * 5;
        let old = function(at, what);
        let wanted = decode::insertq(before[0][0], before[1][0], 16, 16);
        let (stop, started) = (AtomicBool::new(false), std::sync::Barrier::new(4));
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    started.wait();
                    while !stop.load(Relaxed) {
                        assert_eq!(run(at, &before, 0).0[0][0], wanted);
                    }
                });
            }
            started.wait();
            fault(at);
            (0..200).for_each(|_| assert_eq!(run(at, &before, 0).0[0][0], wanted));
            stop.store(true, Relaxed);
        });
        assert_ne!(get(at, 6), old);
    }
}
