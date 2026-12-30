use super::*;

use crate::test_support::Page;

fn read_bytes(at: usize, len: usize) -> Vec<u8> {
    // SAFETY: callers name mapped bytes; the tests only read their own
    // pages, relay pages and copies.
    unsafe { std::slice::from_raw_parts(at as *const u8, len).to_vec() }
}

fn destination(at: usize, jump: &[u8]) -> usize {
    let rel = i32::from_le_bytes(jump[1..5].try_into().expect("four bytes"));
    (at as i64 + JUMP_LEN as i64 + i64::from(rel)) as usize
}

/// The five bytes at `at`, asserted to be a direct `jmp rel32`, and the
/// address it goes to.
fn jump_to(at: usize) -> (Vec<u8>, usize) {
    let bytes = read_bytes(at, JUMP_LEN);
    assert_eq!(bytes[0], 0xE9, "a jump at {at:#x} is a direct rel32");
    let to = destination(at, &bytes);
    (bytes, to)
}

fn call0(at: usize) -> i32 {
    // SAFETY: the test pages hold `extern "C" fn() -> i32` functions.
    unsafe { std::mem::transmute::<usize, extern "C" fn() -> i32>(at)() }
}

fn entry(f: extern "C" fn() -> i32) -> usize {
    f as *const () as usize
}

static ORIGINAL_RIP: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

extern "C" fn hook_rip_plus_one() -> i32 {
    // SAFETY: set by `detour` before the site is reachable.
    let original: extern "C" fn() -> i32 =
        unsafe { std::mem::transmute(ORIGINAL_RIP.load(Ordering::Acquire)) };
    original() + 1
}

extern "C" fn hook_call_plus_one() -> i32 {
    // SAFETY: set by `detour` before the site is reachable.
    let original: extern "C" fn() -> i32 =
        unsafe { std::mem::transmute(TRAMPOLINE.load(Ordering::Acquire)) };
    original() + 1
}

extern "C" fn hook_seven() -> i32 {
    7
}

/// `patch` writes exactly `new`, refuses a mismatch before touching the
/// image, and round-trips to the original bytes.
#[test]
fn patch_round_trips_and_refuses_before_writing() {
    let page = Page::new().expect("a code page");
    let old = [0x55u8, 0x48, 0x89, 0xe5, 0xc3];
    let new = [0x31u8, 0xc0, 0x90, 0x90, 0xc3];
    page.write(0x100, &old);
    page.write(0x105, &[0x90; 8]);

    // SAFETY: synthetic code, whole instructions by construction of the
    // test; nothing executes while it is patched.
    unsafe { patch(page.at(0x100), &old, &new) }.expect("install");
    assert_eq!(page.read(0x100, 5), new);
    assert_eq!(page.read(0x105, 8), [0x90; 8], "nothing after the patch");

    // SAFETY: as above.
    unsafe { patch(page.at(0x100), &new, &old) }.expect("restore");
    assert_eq!(page.read(0x100, 5), old, "restore is byte for byte");

    let before = page.read(0x100, 16);

    // The site no longer holds `new`: refused, and left alone.
    // SAFETY: as above.
    let error = unsafe { patch(page.at(0x100), &new, &old) }.expect_err("wrong expected bytes");
    assert!(matches!(error, DetourError::OtherCode(_)), "{error:?}");
    assert_eq!(
        page.read(0x100, 16),
        before,
        "a refused patch writes nothing"
    );

    // SAFETY: as above.
    let error = unsafe { patch(page.at(0x100), &old, &[0u8; 4]) }.expect_err("length mismatch");
    assert!(matches!(error, DetourError::Length(4)), "{error:?}");
    // SAFETY: as above.
    let error = unsafe { patch(page.at(0x100), &[], &[]) }.expect_err("empty patch");
    assert!(matches!(error, DetourError::Length(_)), "{error:?}");
    assert_eq!(
        page.read(0x100, 16),
        before,
        "length refusals write nothing"
    );
}

/// A call-site patch keeps the arguments and reaches the hook directly
/// when the hook is near; a hook beyond the site's own 32-bit reach goes
/// through a five-byte relay of ours, which is a direct `jmp` too.
#[test]
fn call_site_reaches_the_hook_and_restores() {
    // The hook is a Rust function in the test's own text, so the page
    // lies near it: a direct `rel32` needs both ends close.
    let page = Page::near(entry(hook_seven)).expect("a code page");
    // `call 0x100; ret`; at 0x100 `mov eax,42; ret`.
    let old = [0xE8u8, 0xFB, 0, 0, 0];
    page.write(0x000, &old);
    page.write(0x005, &[0xC3]);
    page.write(0x100, &[0xB8, 0x2A, 0, 0, 0, 0xC3]);
    assert_eq!(call0(page.at(0)), 42, "the call before the patch");

    // SAFETY: a direct call and whole instructions in our page.
    unsafe { call_site(page.at(0), &old, entry(hook_seven)) }.expect("call site");
    let written = page.read(0, JUMP_LEN);
    assert_eq!(written[0], 0xE8, "the instruction is still a call");
    assert_eq!(call0(page.at(0)), 7, "the call goes to the hook");
    let to = destination(page.at(0), &written);
    assert_eq!(
        to,
        entry(hook_seven),
        "a hook in reach is jumped to directly"
    );

    // SAFETY: as above; restore from the bytes just written.
    unsafe { patch(page.at(0), &written, &old) }.expect("restore");
    assert_eq!(call0(page.at(0)), 42, "the original call after restore");

    // A byte that is not a call, or a call that is not there, is refused
    // before writing (the C++ "expected bytes differ" refusal).
    let before = page.read(0, 16);
    // SAFETY: as above.
    let error = unsafe { call_site(page.at(0), &[0xE9, 0xFB, 0, 0, 0], entry(hook_seven)) }
        .expect_err("not a call");
    assert!(matches!(error, DetourError::OtherCode(_)), "{error:?}");
    // SAFETY: as above.
    let error = unsafe { call_site(page.at(0), &[0xE8, 0xFA, 0, 0, 0], entry(hook_seven)) }
        .expect_err("different call");
    assert!(matches!(error, DetourError::OtherCode(_)), "{error:?}");
    assert_eq!(page.read(0, 16), before, "refusals write nothing");
}

/// A hook just beyond the site's own 32-bit reach is reached through a
/// page of ours between the two: the relay is a direct `jmp rel32` to
/// the hook, not an indirect branch. Nothing is executed here (the hook
/// address is synthetic), only the bytes are read.
#[test]
fn a_relay_is_a_direct_jump_to_a_hook_beyond_the_sites_reach() {
    let page = Page::new().expect("a code page");
    let old = [0xE8u8, 0xFB, 0, 0, 0];
    page.write(0x000, &old);
    page.write(0x005, &[0xC3]);
    // 2.25 GiB above the site: out of the site's own reach, in reach of a
    // page placed between.
    let hook = page.at(0) + 0x9000_0000;
    // SAFETY: a direct call in our page; the hook is never called.
    unsafe { call_site(page.at(0), &old, hook) }.expect("call site");
    let written = page.read(0, JUMP_LEN);
    assert_eq!(written[0], 0xE8);
    let relay = destination(page.at(0), &written);
    assert_ne!(relay, hook, "a page of ours stands between the two");
    let (relay_jump, to) = jump_to(relay);
    assert_eq!(to, hook, "the relay is a direct jump to the hook");
    assert_eq!(relay_jump[0], 0xE9);
    assert!(
        (relay as i64 - page.at(0) as i64).unsigned_abs() < 0x1_0000_0000,
        "the relay is within rel32 of the site"
    );
    // SAFETY: the bytes just written, restored before anything runs.
    unsafe { patch(page.at(0), &written, &old) }.expect("restore");
}

/// Entry replacement: a five-byte `jmp` to a hook in reach is direct; a
/// hook no page can reach from the site goes through a relay with the
/// absolute address. Both restore exactly.
#[test]
fn replace_direct_and_indirect_forms() {
    let page = Page::new().expect("a code page");
    let site = [0xE9u8, 0xFB, 0, 0, 0]; // jmp 0x100
    page.write(0x000, &site);
    page.write(0x100, &[0xB8, 0x2A, 0, 0, 0, 0xC3]); // mov eax,42; ret
    page.write(0x800, &[0xB8, 0x07, 0, 0, 0, 0xC3]); // mov eax,7; ret
    assert_eq!(call0(page.at(0)), 42);

    // A hook in the same page: `jmp rel32` straight to it.
    // SAFETY: a whole five-byte entry in our page.
    unsafe { replace(page.at(0), &site, page.at(0x800)) }.expect("direct replace");
    let direct = page.read(0, JUMP_LEN);
    assert_eq!(direct[0], 0xE9);
    assert_eq!(destination(page.at(0), &direct), page.at(0x800));
    assert_eq!(call0(page.at(0)), 7, "the direct entry reaches the hook");

    // SAFETY: restore with the bytes just written.
    unsafe { patch(page.at(0), &direct, &site) }.expect("restore direct");
    assert_eq!(call0(page.at(0)), 42);

    // A hook 16 GiB away: the relay holds the absolute address, and the
    // entry jumps to that relay. The hook is synthetic and never called.
    let far = page.at(0) + 0x4_0000_0000;
    // SAFETY: a whole five-byte entry in our page.
    unsafe { replace(page.at(0), &site, far) }.expect("absolute relay");
    let (_, relay) = jump_to(page.at(0));
    assert_ne!(relay, far);
    let relay_bytes = read_bytes(relay, ABS_LEN);
    assert_eq!(
        &relay_bytes[..ABS_JUMP.len()],
        &ABS_JUMP,
        "the absolute jump"
    );
    assert_eq!(
        u64::from_le_bytes(
            relay_bytes[ABS_JUMP.len()..ABS_LEN]
                .try_into()
                .expect("eight bytes")
        ),
        far as u64
    );

    let entry = page.read(0, JUMP_LEN);
    // SAFETY: restore with the bytes just written.
    unsafe { patch(page.at(0), &entry, &site) }.expect("restore absolute");
    assert_eq!(call0(page.at(0)), 42, "the entry is back");
}

/// The encoder: a hook in reach gets a direct `jmp rel32`, one out of
/// reach the absolute `jmp [rip+0]; <hook>`; and the absolute form,
/// laid in a page 4 GiB away from its target, really reaches it.
#[test]
fn the_absolute_transfer_is_encoded_and_reaches_a_far_function() {
    let page = Page::new().expect("a code page");
    let at = page.at(0x900);

    // A synthetic hook no page reaches: the absolute form, by the bytes.
    let far = page.at(0) + 0x4_0000_0000;
    let (bytes, len) = transfer(at, far);
    assert_eq!(len, ABS_LEN);
    assert_eq!(&bytes[..ABS_JUMP.len()], &ABS_JUMP);
    assert_eq!(
        u64::from_le_bytes(bytes[ABS_JUMP.len()..].try_into().expect("eight bytes")),
        far as u64
    );

    // A page 4 GiB away holding `mov eax,7; ret`: the absolute jump
    // reaches it, and the page is really executed.
    let target = Page::near(page.at(0) + 0x1_0000_0000).expect("a page 4 GiB away");
    assert!(
        !reaches(page.at(0x900), target.at(0)),
        "4 GiB is out of a 32-bit displacement"
    );
    target.write(0, &[0xB8, 0x07, 0, 0, 0, 0xC3]);
    let (bytes, len) = transfer(at, target.at(0));
    assert_eq!(len, ABS_LEN, "the absolute form at that distance");
    page.write(0x900, &bytes[..len]);
    assert_eq!(call0(at), 7, "the absolute transfer reaches the far page");

    // A real function: whichever form fits, the transfer reaches it.
    let hook = entry(hook_seven);
    let (bytes, len) = transfer(at, hook);
    assert_eq!(
        len == JUMP_LEN,
        reaches(at, hook),
        "direct exactly when it fits"
    );
    page.write(0x900, &bytes[..len]);
    assert_eq!(call0(at), 7, "the transfer reaches the function");
}

/// `detour` copies the displaced instructions, relocates a RIP-relative
/// operand, and the copy returns to the instruction after them. The hook
/// is a Rust function far from `VirtualAlloc(null)`, so the relay is the
/// absolute form and the copy starts after its 14 bytes.
#[test]
fn detour_relocates_rip_relative_and_returns_to_the_site() {
    let page = Page::new().expect("a code page");
    // `mov rax,[rip+0x10]; ret`, with the qword at 0x17.
    let displaced = [0x48u8, 0x8B, 0x05, 0x10, 0, 0, 0];
    page.write(0, &displaced);
    page.write(7, &[0xC3]);
    page.write(0x17, &42u64.to_le_bytes());
    assert_eq!(call0(page.at(0)), 42);

    ORIGINAL_RIP.store(0, Ordering::SeqCst);
    // SAFETY: whole instructions in our page, no thread executes them.
    unsafe {
        detour(
            page.at(0),
            &displaced,
            &[3],
            entry(hook_rip_plus_one),
            &ORIGINAL_RIP,
        )
    }
    .expect("detour");
    let copied = ORIGINAL_RIP.load(Ordering::Acquire);
    let relay = relay_of(&page);
    let relay_bytes = read_bytes(relay, ABS_LEN);
    let jump_len = if relay_bytes[0] == 0xE9 {
        JUMP_LEN
    } else {
        ABS_LEN
    };
    assert_eq!(copied, relay + jump_len, "the copy after the relay");
    // The copy differs from the source only in the RIP displacement: it
    // must aim at the same absolute address from its new place.
    let copy = read_bytes(copied, displaced.len());
    assert_eq!(&copy[..3], &displaced[..3]);
    let old_aim = (page.at(0) + 7) as i64 + 0x10;
    let moved = i32::from_le_bytes(copy[3..7].try_into().expect("four bytes"));
    assert_eq!(
        copied as i64 + 7 + i64::from(moved),
        old_aim,
        "the operand still points at the same qword"
    );

    assert_eq!(
        call0(page.at(0)),
        43,
        "the hook runs and calls the original"
    );
    assert_eq!(call0(copied), 42, "the copy returns to the site's tail");

    // Both transfers are the form the distance allows: the relay to the
    // hook and the copy back into the function.
    let (_, site_jump) = jump_to(page.at(0));
    assert_eq!(site_jump, relay, "the site jumps to the relay directly");
    if jump_len == JUMP_LEN {
        let (_, hooked) = jump_to(relay);
        assert_eq!(hooked, entry(hook_rip_plus_one), "a direct relay");
    } else {
        assert_eq!(
            &relay_bytes[..ABS_JUMP.len()],
            &ABS_JUMP,
            "the absolute relay"
        );
        assert_eq!(
            u64::from_le_bytes(
                relay_bytes[ABS_JUMP.len()..]
                    .try_into()
                    .expect("eight bytes")
            ),
            entry(hook_rip_plus_one) as u64
        );
    }
    let (_, back) = jump_to(copied + displaced.len());
    assert_eq!(
        back,
        page.at(0) + displaced.len(),
        "the copy returns after the window"
    );

    let entry = page.read(0, displaced.len());
    assert_eq!(entry[0], 0xE9);
    assert_eq!(&entry[5..], &[0xCC; 2], "traps over the rest of the window");
    // SAFETY: restore from the bytes just written.
    unsafe { patch(page.at(0), &entry, &displaced) }.expect("restore");
    assert_eq!(call0(page.at(0)), 42, "the function is back after restore");
}

fn relay_of(page: &Page) -> usize {
    destination(page.at(0), &page.read(0, 5))
}

/// `detour` relocates a `call rel32` in the window: the callee and the
/// return into the copy are both preserved.
#[test]
fn detour_relocates_a_relative_call() {
    let page = Page::near(entry(hook_call_plus_one)).expect("a code page");
    // `call 0x100` (five bytes), then `ret`; 0x100 returns 42.
    let displaced = [0xE8u8, 0xFB, 0, 0, 0];
    page.write(0, &displaced);
    page.write(5, &[0xC3]);
    page.write(0x100, &[0xB8, 0x2A, 0, 0, 0, 0xC3]);
    assert_eq!(call0(page.at(0)), 42);

    TRAMPOLINE.store(0, Ordering::SeqCst);
    // SAFETY: as in the RIP-relative test; `arch::displaced` names the
    // call's displacement at offset 1.
    unsafe {
        detour(
            page.at(0),
            &displaced,
            &[1],
            entry(hook_call_plus_one),
            &TRAMPOLINE,
        )
    }
    .expect("detour over a call");
    assert_eq!(
        call0(page.at(0)),
        43,
        "the relocated call reaches the same target"
    );
    assert_eq!(call0(TRAMPOLINE.load(Ordering::Acquire)), 42);

    let entry = page.read(0, 5);
    // SAFETY: restore.
    unsafe { patch(page.at(0), &entry, &displaced) }.expect("restore");
    assert_eq!(call0(page.at(0)), 42);
}

/// `call_stub` lays a call to a nearby stub over the displaced bytes and
/// leaves what follows untouched; the stub's bytes are at the call's
/// target. The C++ five-byte entry case, with the loader's stub primitive.
#[test]
fn call_stub_lays_the_call_and_restores() {
    let page = Page::new().expect("a code page");
    let old = [0xB8u8, 0x2A, 0, 0, 0]; // mov eax,42
    page.write(0, &old);
    page.write(5, &[0xC3]);
    let stub = [0xB8u8, 0x07, 0, 0, 0, 0xC3]; // mov eax,7; ret
    assert_eq!(call0(page.at(0)), 42);

    // SAFETY: whole instructions, our executable page.
    unsafe { call_stub(page.at(0), &old, &stub) }.expect("stub");
    let entry = page.read(0, 5);
    assert_eq!(entry[0], 0xE8, "the site calls the stub");
    let placed = destination(page.at(0), &entry);
    assert_eq!(
        read_bytes(placed, stub.len()),
        stub,
        "the stub lies at the call's target"
    );
    assert_eq!(call0(page.at(0)), 7);

    // SAFETY: restore.
    unsafe { patch(page.at(0), &entry, &old) }.expect("restore");
    assert_eq!(call0(page.at(0)), 42, "the displaced bytes are back");

    // A stub larger than a slot, or too few displaced bytes, is refused
    // before any write.
    let before = page.read(0, 16);
    let big = vec![0x90u8; SLOT + 1];
    // SAFETY: refused before writing.
    let error = unsafe { call_stub(page.at(0), &old, &big) }.expect_err("stub too long");
    assert!(matches!(error, DetourError::Length(_)), "{error:?}");
    // SAFETY: refused before writing.
    let error = unsafe { call_stub(page.at(0), &old[..4], &stub) }.expect_err("window too short");
    assert!(matches!(error, DetourError::Length(4)), "{error:?}");
    assert_eq!(page.read(0, 16), before, "refusals write nothing");
}

/// `place_code` puts exactly the stub's bytes in a fresh executable page
/// near the site, and `jump_stub` lays a five-byte jump to it.
#[test]
fn jump_stub_lays_the_jump_and_restores() {
    let page = Page::new().expect("a code page");
    let old = [0xB8u8, 0x2A, 0, 0, 0]; // mov eax,42
    page.write(0, &old);
    page.write(5, &[0xC3]);
    let stub = [0xB8u8, 0x07, 0, 0, 0, 0xC3]; // mov eax,7; ret
    assert_eq!(call0(page.at(0)), 42);

    // SAFETY: whole instructions, our executable page.
    let placed = unsafe { jump_stub(page.at(0), &old, &stub) }.expect("jump stub");
    assert_eq!(
        read_bytes(placed, stub.len()),
        stub,
        "the stub lies at its page"
    );
    let entry = page.read(0, 5);
    assert_eq!(entry[0], 0xE9, "the site jumps to the stub");
    assert_eq!(destination(page.at(0), &entry), placed);
    assert_eq!(call0(page.at(0)), 7);

    // SAFETY: restore.
    unsafe { patch(page.at(0), &entry, &old) }.expect("restore");
    assert_eq!(call0(page.at(0)), 42);
}

/// Every refusal of the window contract happens before a byte is
/// written; `original` stays unset.
#[test]
fn window_refusals_leave_the_image_untouched() {
    let page = Page::new().expect("a code page");
    let old = [0x90u8; 8];
    page.write(0, &old);
    let before = page.read(0, 32);
    let original = AtomicUsize::new(0);

    // SAFETY: the wrong bytes are refused before writing.
    let error = unsafe { detour(page.at(0), &[0xCC; 8], &[], entry(hook_seven), &original) }
        .expect_err("wrong expected bytes");
    assert!(matches!(error, DetourError::OtherCode(_)), "{error:?}");
    assert_eq!(original.load(Ordering::Acquire), 0);

    // SAFETY: refused before writing.
    let error = unsafe { detour(page.at(0), &[0x90; 4], &[], entry(hook_seven), &original) }
        .expect_err("shorter than five");
    assert!(matches!(error, DetourError::Length(4)), "{error:?}");
    // SAFETY: refused before writing.
    let error = unsafe {
        detour(
            page.at(0),
            &[0x90; MAX_DISPLACED + 1],
            &[],
            entry(hook_seven),
            &original,
        )
    }
    .expect_err("longer than the window");
    assert!(matches!(error, DetourError::Length(_)), "{error:?}");
    // SAFETY: the displacement is not inside the window.
    let error = unsafe { detour(page.at(0), &old, &[5], entry(hook_seven), &original) }
        .expect_err("displacement past the window");
    assert!(matches!(error, DetourError::Displacement(5)), "{error:?}");
    assert_eq!(page.read(0, 32), before, "refusals write nothing");
    assert_eq!(original.load(Ordering::Acquire), 0, "no copy is published");

    // `replace` refuses a site whose bytes differ, too.
    // SAFETY: refused before writing.
    let error = unsafe { replace(page.at(0), &[0xCC; 8], entry(hook_seven)) }
        .expect_err("wrong expected entry");
    assert!(matches!(error, DetourError::OtherCode(_)), "{error:?}");
    assert_eq!(page.read(0, 32), before);
}

/// A far hook is reached through the relay's absolute jump; the detour
/// executes end to end (the test binary's text is far from
/// `VirtualAlloc(null)`), and the copy still returns into the function.
#[test]
fn a_far_hook_takes_the_absolute_relay_and_reaches_it() {
    let page = Page::new().expect("a code page");
    // `mov eax,42; ret`: a five-byte window and its continuation.
    let displaced = [0xB8u8, 0x2A, 0x00, 0x00, 0x00];
    page.write(0, &displaced);
    page.write(5, &[0xC3]);
    let hook = entry(hook_call_plus_one);
    TRAMPOLINE.store(0, Ordering::SeqCst);
    // SAFETY: whole instructions in our page, no thread executes them.
    unsafe { detour(page.at(0), &displaced, &[], hook, &TRAMPOLINE) }.expect("detour");
    let copied = TRAMPOLINE.load(Ordering::Acquire);
    let (_, relay) = jump_to(page.at(0));
    let bytes = read_bytes(relay, ABS_LEN);
    let direct = reaches(relay, hook);
    assert_eq!(direct, bytes[0] == 0xE9, "the form the distance allows");
    if !direct {
        assert_eq!(&bytes[..ABS_JUMP.len()], &ABS_JUMP, "the absolute relay");
        assert_eq!(
            u64::from_le_bytes(bytes[ABS_JUMP.len()..].try_into().expect("eight bytes")),
            hook as u64
        );
    }
    let jump_len = if direct { JUMP_LEN } else { ABS_LEN };
    assert_eq!(copied, relay + jump_len, "the copy after the relay");
    assert_eq!(
        call0(page.at(0)),
        43,
        "the relay reaches the hook, the hook the copy"
    );
    assert_eq!(call0(copied), 42, "the copy returns into the function");

    let entry = page.read(0, displaced.len());
    // SAFETY: restore from the bytes just written.
    unsafe { patch(page.at(0), &entry, &displaced) }.expect("restore");
    assert_eq!(call0(page.at(0)), 42, "the function is as it was");
}

/// Under a CFG policy that reads as on, the absolute relay is refused
/// before a byte is written (no page between the two can make it
/// direct), and the copy is never published.
#[test]
fn cfg_refuses_the_absolute_relay_before_writing() {
    let page = Page::new().expect("a code page");
    let displaced = [0xB8u8, 0x2A, 0x00, 0x00, 0x00];
    page.write(0, &displaced);
    page.write(5, &[0xC3]);
    let before = page.read(0, 32);
    let original = AtomicUsize::new(0);
    // 16 GiB away: no page the site reaches can reach it directly.
    let far = page.at(0) + 0x4_0000_0000;
    let cfg_on = Mitigations {
        control_flow_guard: Some(true),
        ..Mitigations::default()
    };
    // SAFETY: refused before writing.
    let error = unsafe { detour_with(page.at(0), &displaced, &[], far, &original, cfg_on) }
        .expect_err("only an indirect relay is possible");
    assert!(
        matches!(error, DetourError::IndirectUnderCfg(at) if at == far),
        "{error:?}"
    );
    assert_eq!(page.read(0, 32), before, "a refused detour writes nothing");
    assert_eq!(original.load(Ordering::Acquire), 0, "no copy is published");
    assert_eq!(call0(page.at(0)), 42, "the function is as it was");
}

/// Under CFG a hook in reach still takes the direct relay, and the
/// detour installs: only the indirect form is refused.
#[test]
fn cfg_admits_a_direct_relay() {
    let page = Page::near(entry(hook_call_plus_one)).expect("a code page");
    let displaced = [0xE8u8, 0xFB, 0, 0, 0]; // call 0x100
    page.write(0, &displaced);
    page.write(5, &[0xC3]);
    page.write(0x100, &[0xB8, 0x2A, 0, 0, 0, 0xC3]);
    let cfg_on = Mitigations {
        control_flow_guard: Some(true),
        ..Mitigations::default()
    };
    TRAMPOLINE.store(0, Ordering::SeqCst);
    // SAFETY: whole instructions in our page, no thread executes them.
    unsafe {
        detour_with(
            page.at(0),
            &displaced,
            &[1],
            entry(hook_call_plus_one),
            &TRAMPOLINE,
            cfg_on,
        )
    }
    .expect("a direct relay needs no CFG proof");
    let (_, relay) = jump_to(page.at(0));
    let (_, hooked) = jump_to(relay);
    assert_eq!(
        hooked,
        entry(hook_call_plus_one),
        "the relay is a direct jump"
    );
    assert_eq!(call0(page.at(0)), 43);

    let entry = page.read(0, 5);
    // SAFETY: restore.
    unsafe { patch(page.at(0), &entry, &displaced) }.expect("restore");
}

/// A set of patches installed together: a refusal rolls back the ones
/// already installed, and an uninstall refuses a site that changed.
/// Test-local, over `patch`: the
/// loader's `HookSet` is in `site.rs`.
#[test]
fn a_hook_set_rolls_back_and_uninstall_refuses_a_changed_site() {
    struct Installed {
        target: usize,
        old: Vec<u8>,
        new: Vec<u8>,
    }

    struct Set(Vec<Installed>);

    impl Set {
        fn install(&mut self, sites: &[(usize, &[u8], &[u8])]) -> Result<(), DetourError> {
            for &(target, old, new) in sites {
                // SAFETY: the caller's sites are whole instructions.
                match unsafe { patch(target, old, new) } {
                    Ok(()) => self.0.push(Installed {
                        target,
                        old: old.to_vec(),
                        new: new.to_vec(),
                    }),
                    Err(error) => {
                        let _ = self.uninstall();
                        return Err(error);
                    }
                }
            }
            Ok(())
        }

        fn uninstall(&mut self) -> Result<(), DetourError> {
            let mut first = Ok(());
            for site in self.0.drain(..).rev() {
                // SAFETY: the bytes this set wrote, or the site changed.
                if let Err(error) = unsafe { patch(site.target, &site.new, &site.old) }
                    && first.is_ok()
                {
                    first = Err(error);
                }
            }
            first
        }
    }

    let page = Page::new().expect("a code page");
    let old = [0x55u8, 0x48, 0x89, 0xe5, 0xC3];
    let new = [0x31u8, 0xc0, 0x90, 0x90, 0xc3];
    page.write(0x100, &old);
    page.write(0x200, &old);
    let before = page.read(0x100, 0x100);

    let mut set = Set(Vec::new());
    let error = set
        .install(&[
            (page.at(0x100), &old, &new),
            (page.at(0x200), &[0xCC; 5], &new), // wrong bytes
        ])
        .expect_err("the second site is refused");
    assert!(matches!(error, DetourError::OtherCode(_)), "{error:?}");
    assert_eq!(
        page.read(0x100, 0x100),
        before,
        "the first site is rolled back exactly"
    );

    // Both sites valid: install, then change one behind the set's back.
    set.install(&[(page.at(0x100), &old, &new), (page.at(0x200), &old, &new)])
        .expect("install the set");
    assert_eq!(page.read(0x100, 5), new);
    assert_eq!(page.read(0x200, 5), new);
    page.write(0x100, &[0xCC]);

    let error = set.uninstall().expect_err("the changed site is refused");
    assert!(matches!(error, DetourError::OtherCode(_)), "{error:?}");
    assert_eq!(
        page.read(0x100, 1),
        [0xCC],
        "the changed site is left alone"
    );
    assert_eq!(page.read(0x200, 5), old, "the other site is restored");
}

static BUSY: AtomicUsize = AtomicUsize::new(0);
static UNSET: AtomicUsize = AtomicUsize::new(0);

extern "C" fn hook_busy_plus_ten() -> i32 {
    match BUSY.load(Ordering::Acquire) {
        0 => {
            UNSET.fetch_add(1, Ordering::Relaxed);
            13
        }
        // SAFETY: the copy of a test function.
        original => unsafe { std::mem::transmute::<usize, extern "C" fn() -> i32>(original)() + 10 },
    }
}

/// An export's entry is replaced while other threads call it without a pause:
/// each call gives the function's answer or the hook's, and the hook always
/// finds the original.
#[test]
fn an_export_is_detoured_while_threads_run_it() {
    use std::sync::atomic::AtomicBool;
    const ROOM: usize = 0x40;
    // xor eax, eax; inc eax (three times); ret: the jump lands inside the third.
    const CODE: [u8; 9] = [0x31, 0xC0, 0xFF, 0xC0, 0xFF, 0xC0, 0xFF, 0xC0, 0xC3];
    let page = Page::new().expect("a code page");
    for round in 0..crate::test_support::SIZE / ROOM - 1 {
        page.write(round * ROOM, &CODE);
        let target = page.at(round * ROOM);
        BUSY.store(0, Ordering::Release);
        let done = AtomicBool::new(false);
        let calling = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    calling.fetch_add(1, Ordering::Relaxed);
                    while !done.load(Ordering::Relaxed) {
                        let answer = call0(target);
                        if answer != 3 && answer != 13 {
                            UNSET.fetch_add(1 << 32, Ordering::Relaxed);
                        }
                    }
                });
            }
            while calling.load(Ordering::Relaxed) < 3 {
                std::hint::spin_loop();
            }
            // SAFETY: a whole function on our page; the hook has its signature.
            let placed = unsafe { detour_export(target, entry(hook_busy_plus_ten), &BUSY) };
            let after = call0(target);
            done.store(true, Ordering::Relaxed);
            placed.expect("placed under its callers");
            assert_eq!(after, 13);
        });
    }
    assert_eq!(UNSET.load(Ordering::Relaxed), 0, "low half: calls that found no original; high half: wrong answers");
}

/// A title site: the entry and one slot of ours are all that is written, byte
/// for byte, and no thread is held (the holder's lock is taken here, and the
/// detour does not wait for it).
#[test]
fn a_title_detour_writes_its_entry_and_slot_and_holds_nobody() {
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    // mov ecx, 5; lea eax, [rcx + 2]; ret
    const CODE: [u8; 9] = [0xB9, 5, 0, 0, 0, 0x8D, 0x41, 2, 0xC3];
    let page = Page::new().expect("a code page");
    page.write(0x200, &CODE);
    let target = page.at(0x200);
    let mut want = page.read(0, crate::test_support::SIZE);
    let taken = crate::held::ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: a whole function nobody runs; the hook has its signature.
        let placed = unsafe { detour(target, &CODE[..8], &[], entry(hook_seven), &ORIGINAL) };
        _ = tell.send(placed.is_ok());
    });
    assert_eq!(told.recv_timeout(std::time::Duration::from_secs(20)), Ok(true));
    drop(taken);
    let (jump, relay) = jump_to(target);
    want[0x200..0x205].copy_from_slice(&jump);
    want[0x205..0x208].fill(0xCC);
    assert_eq!(page.read(0, crate::test_support::SIZE), want, "nothing but the entry");
    let (to_hook, jump_len) = transfer(relay, entry(hook_seven));
    let copy = relay + jump_len;
    let back = branch(copy + 8, target + 8).expect("in reach");
    let slot = [&to_hook[..jump_len], &CODE[..8], &back].concat();
    assert_eq!(read_bytes(relay, slot.len()), slot);
    assert_eq!(ORIGINAL.load(Ordering::Acquire), copy);
    assert_eq!((call0(target), call0(copy)), (7, 7));
}
