use super::*;
use crate::test_support::Page;

/// A `'static` expected window with its digest. The table's type wants
/// `'static`; tests are allowed to leak these few bytes.
fn expected(bytes: &[u8]) -> Expected {
    let bytes: &'static [u8] = Box::leak(bytes.to_vec().into_boxed_slice());
    let digest: &'static str = Box::leak(blake3::hash(bytes).to_hex().to_string().into_boxed_str());
    Expected {
        bytes,
        blake3: digest,
    }
}

fn site(
    name: &'static str,
    rva: Option<usize>,
    expected: Expected,
    injection: Injection,
    write: &'static [u8],
    stub: &'static [u8],
    hook: usize,
) -> SiteSpec {
    SiteSpec {
        name,
        rva,
        expected,
        kind: injection.kind(),
        flags: SiteFlags::WHOLE_INSTRUCTIONS.union(SiteFlags::WRITES_CODE),
        injection,
        write,
        stub,
        hook,
    }
}

fn code(bytes: &[u8]) -> &'static [u8] {
    Box::leak(bytes.to_vec().into_boxed_slice())
}

extern "system" fn hook_seven() -> i32 {
    7
}

#[test]
fn expected_checks_length_digest_and_instructions() {
    static GOOD: [u8; 5] = [0xE9, 0x0B, 0x00, 0x00, 0x00];
    assert!(expected(&GOOD).check().is_ok());

    assert_eq!(Expected::UNKNOWN.check(), Err(ExpectedError::Unverified));

    // Bytes without a digest are still unmeasured.
    let no_digest = Expected {
        bytes: &GOOD,
        blake3: "",
    };
    assert_eq!(no_digest.check(), Err(ExpectedError::Unverified));

    let short = Expected {
        bytes: &GOOD[..4],
        blake3: "x",
    };
    assert_eq!(short.check(), Err(ExpectedError::Length(4)));

    let wrong = Expected {
        bytes: &GOOD,
        blake3: "0000",
    };
    assert_eq!(wrong.check(), Err(ExpectedError::Digest));

    // A window that cuts an instruction in half.
    static CUT: [u8; 5] = [0x48, 0x8B, 0x05, 0x00, 0x00];
    let cut = Expected {
        bytes: &CUT,
        blake3: Box::leak(blake3::hash(&CUT).to_hex().to_string().into_boxed_str()),
    };
    assert_eq!(cut.check(), Err(ExpectedError::Instructions { at: 0 }));
}

#[test]
fn installs_a_direct_entry_and_restores_it_exactly() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    // 0x100: mov eax,42 ; ret. 0x800: mov eax,7 ; ret.
    page.write(0x100, &[0xB8, 0x2A, 0x00, 0x00, 0x00, 0xC3]);
    page.write(0x800, &[0xB8, 0x07, 0x00, 0x00, 0x00, 0xC3]);
    let original = page.read(0x100, 6);
    assert_eq!(page.call0(0x100), 42);

    let site = site(
        "direct-entry",
        Some(0x100),
        expected(&original[..5]),
        Injection::Entry,
        &[],
        &[],
        page.at(0x800),
    );
    // SAFETY: our page, no thread runs the site, the hook lives in it.
    let mut installed = unsafe { install_site(base, 0x1000, site) }.expect("install");
    assert_eq!(installed.copied(), 5);
    assert!(installed.trampoline().is_some());
    assert_eq!(page.read(0x100, 1), vec![0xE9]);
    assert_eq!(page.call0(0x100), 7);
    assert_eq!(page.read(0x105, 1), original[5..6].to_vec());

    // The entry is a direct jump to a relay of ours, the relay is a
    // direct jump to the hook, and the copy returns directly to the
    // instruction after the window.
    let (_, relay) = jump_at(page.at(0x100));
    let (_, hook) = jump_at(relay);
    assert_eq!(hook, page.at(0x800), "the relay jumps to the hook");
    let copy = installed.trampoline().expect("a trampoline");
    let (_, back) = jump_at(copy + 5);
    assert_eq!(back, page.at(0x105), "the copy returns after the window");

    // The hook's original: the relocated instruction, then the return
    // into the title at +5.
    // SAFETY: the trampoline of this test holds the copied instruction and a jump back into the
    // test page, which returns an i32.
    let cp: extern "system" fn() -> i32 = unsafe { std::mem::transmute(copy) };
    assert_eq!(cp(), 42, "the copy executes the displaced instruction");

    // SAFETY: ours, no thread runs it.
    unsafe { installed.restore() }.expect("restore");
    assert_eq!(page.read(0x100, 6), original);
    assert_eq!(page.call0(0x100), 42);
}

/// The bytes at `at` are a direct `jmp rel32`; returns them and the
/// address they go to.
fn jump_at(at: usize) -> (Vec<u8>, usize) {
    // SAFETY: the tests read their own page and the relay pages written
    // for them.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, 5) }.to_vec();
    assert_eq!(bytes[0], 0xE9, "a direct jump at {at:#x}");
    let rel = i32::from_le_bytes(bytes[1..5].try_into().expect("four bytes"));
    (bytes, (at as i64 + 5 + i64::from(rel)) as usize)
}

#[test]
fn an_entry_over_a_relative_branch_declines_cleanly() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    // 0x100: jcc +5 ; the window cannot be relocated.
    page.write(0x100, &[0x74, 0x05, 0x90, 0x90, 0x90]);
    let before = page.read(0x100, 5);
    let site = site(
        "jcc-entry",
        Some(0x100),
        expected(&before),
        Injection::Entry,
        &[],
        &[],
        hook_seven as *const () as usize,
    );
    // SAFETY: nothing is written for a refused site.
    let refused = unsafe { install_site(base, 0x1000, site) };
    assert!(
        matches!(refused, Err(SiteError::NotDisplaceable { .. })),
        "{refused:?}"
    );
    assert_eq!(page.read(0x100, 5), before);
}

#[test]
fn installs_a_window_patch_and_refuses_a_mismatch() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    // mov eax,1 ; nop.
    page.write(0x200, &[0xB8, 0x01, 0x00, 0x00, 0x00, 0x90]);
    let before = page.read(0x200, 6);
    let write = code(&[0x31, 0xC0, 0x90, 0x90, 0x90, 0x90]);
    let site = site(
        "window-bytes",
        Some(0x200),
        expected(&before),
        Injection::Bytes,
        write,
        &[],
        0,
    );
    // SAFETY: our page, no thread runs the site.
    let mut installed = unsafe { install_site(base, 0x1000, site) }.expect("install");
    assert_eq!(page.read(0x200, 6), write);
    // SAFETY: ours, no thread runs it.
    unsafe { installed.restore() }.expect("restore");
    assert_eq!(page.read(0x200, 6), before);

    // The same site, but the image no longer holds the expected bytes.
    page.write(0x200, &[0xB8, 0x02, 0x00, 0x00, 0x00, 0x90]);
    // SAFETY: our page, no thread runs the site.
    let refused = unsafe { install_site(base, 0x1000, site) };
    assert!(matches!(
        refused,
        Err(SiteError::OtherCode { offset: 1, .. })
    ));
    assert_eq!(
        page.read(0x200, 6),
        vec![0xB8, 0x02, 0x00, 0x00, 0x00, 0x90]
    );
}

#[test]
fn a_stub_form_lands_within_reach_and_restores() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    page.write(0x400, &[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
    let before = page.read(0x400, 6);
    let stub = code(&[0xB8, 0x05, 0x00, 0x00, 0x00, 0xC3]);
    for (injection, opcode) in [(Injection::CallStub, 0xE8), (Injection::JumpStub, 0xE9)] {
        let site = site(
            "window-stub",
            Some(0x400),
            expected(&before),
            injection,
            &[],
            stub,
            0,
        );
        // SAFETY: our page, no thread runs the site.
        let mut installed = unsafe { install_site(base, 0x1000, site) }.expect("install");
        assert_eq!(page.read(0x400, 1), vec![opcode]);
        let at = installed.stub().expect("stub address");
        let displacement = i32::from_le_bytes(page.read(0x401, 4).try_into().unwrap());
        assert_eq!(base as i64 + 0x400 + 5 + displacement as i64, at as i64);
        // SAFETY: ours, no thread runs it.
        unsafe { installed.restore() }.expect("restore");
        assert_eq!(page.read(0x400, 6), before);
    }
}

#[test]
fn restore_refuses_a_site_changed_after_install() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    page.write(0x300, &[0xB8, 0x01, 0x00, 0x00, 0x00, 0x90]);
    let before = page.read(0x300, 6);
    let site = site(
        "changed",
        Some(0x300),
        expected(&before),
        Injection::Bytes,
        code(&[0x90; 6]),
        &[],
        0,
    );
    // SAFETY: our page, no thread runs the site.
    let mut installed = unsafe { install_site(base, 0x1000, site) }.expect("install");
    page.write(0x300, &[0xCC]);
    assert!(matches!(
        // SAFETY: ours, no thread runs it.
        unsafe { installed.restore() },
        Err(SiteError::Changed { offset: 0, .. })
    ));
    assert_eq!(page.read(0x300, 1), vec![0xCC]);
}

#[test]
fn a_set_refusal_rolls_back_what_it_installed() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    page.write(0x100, &[0xB8, 0x01, 0x00, 0x00, 0x00, 0x90]);
    page.write(0x200, &[0xB8, 0x02, 0x00, 0x00, 0x00, 0x90]);
    let one = page.read(0x100, 6);
    let two = page.read(0x200, 6);
    let patch = code(&[0x90; 6]);
    let sites = [
        site(
            "set-one",
            Some(0x100),
            expected(&one),
            Injection::Bytes,
            patch,
            &[],
            0,
        ),
        site(
            "set-two",
            Some(0x200),
            // Wrong bytes: the second site is refused.
            expected(&[0xB8, 0x03, 0x00, 0x00, 0x00, 0x90]),
            Injection::Bytes,
            patch,
            &[],
            0,
        ),
    ];
    // SAFETY: our page, no thread runs either site.
    let set = unsafe { HookSet::install(base, 0x1000, &sites) };
    assert!(matches!(
        set,
        Err(SetError::Refused {
            site: "set-two",
            rolled_back: 1,
            unrestored: 0,
            ..
        })
    ));
    assert_eq!(page.read(0x100, 6), one);
    assert_eq!(page.read(0x200, 6), two);
}

#[test]
fn refuses_an_unverified_or_undecided_site() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    let unknown = site(
        "placeholder",
        None,
        Expected::UNKNOWN,
        Injection::Undecided,
        &[],
        &[],
        0,
    );
    assert!(matches!(
        // SAFETY: nothing is written for a refused site.
        unsafe { install_site(base, 0x1000, unknown) },
        Err(SiteError::UnverifiedRva { .. })
    ));

    let mut decided = unknown;
    decided.rva = Some(0x100);
    assert!(matches!(
        // SAFETY: nothing is written for a refused site.
        unsafe { install_site(base, 0x1000, decided) },
        Err(SiteError::Undecided { .. })
    ));
}

/// The process's CFG policy decides one thing only: whether a stub's own
/// bytes may hold an indirect branch. The entry form is direct now, and
/// a direct stub is admitted with CFG on.
#[test]
fn cfg_admits_direct_forms_and_refuses_an_indirect_stub() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    page.write(0x400, &[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
    // A no-op entry to admit with CFG on.
    page.write(0x100, &[0xB8, 0x2A, 0x00, 0x00, 0x00, 0xC3]);
    page.write(0x800, &[0xB8, 0x07, 0x00, 0x00, 0x00, 0xC3]);
    let before = page.read(0x400, 6);
    let entry_before = page.read(0x100, 6);
    let cfg_on = Mitigations {
        control_flow_guard: Some(true),
        ..Mitigations::default()
    };

    // An entry detour: its relay and the copy's return are direct.
    let entry_site = site(
        "cfg-entry",
        Some(0x100),
        expected(&entry_before[..5]),
        Injection::Entry,
        &[],
        &[],
        page.at(0x800),
    );
    // SAFETY: our page, no thread runs the site.
    let mut entry = unsafe { install_with(base, 0x1000, entry_site, cfg_on) }
        .expect("a direct entry needs no CFG proof");
    assert_eq!(page.call0(0x100), 7);
    // SAFETY: ours, no thread runs it.
    unsafe { entry.restore() }.expect("restore");
    assert_eq!(page.read(0x100, 6), entry_before);

    // A stub of direct bytes is admitted and runs.
    let direct = code(&[0xB8, 0x05, 0x00, 0x00, 0x00, 0xC3]);
    let direct_site = site(
        "cfg-stub-direct",
        Some(0x400),
        expected(&before),
        Injection::JumpStub,
        &[],
        direct,
        0,
    );
    // SAFETY: our page, no thread runs the site.
    let mut stub = unsafe { install_with(base, 0x1000, direct_site, cfg_on) }
        .expect("a direct stub is admitted under CFG");
    assert_eq!(page.call0(0x400), 5);
    // SAFETY: ours, no thread runs it.
    unsafe { stub.restore() }.expect("restore");

    // An entry detour whose hook is 16 GiB away needs the absolute
    // relay; with CFG proven on it is refused before a byte is written.
    let far = page.at(0x100) + 0x4_0000_0000;
    let far_site = site(
        "cfg-entry-far",
        Some(0x100),
        expected(&entry_before[..5]),
        Injection::Entry,
        &[],
        &[],
        far,
    );
    // SAFETY: refused before writing.
    let refused = unsafe { install_with(base, 0x1000, far_site, cfg_on) };
    assert!(
        matches!(refused, Err(SiteError::IndirectUnderCfg { at, .. }) if at == far),
        "{refused:?}"
    );
    assert_eq!(page.read(0x100, 6), entry_before, "nothing is written");

    // A stub that holds an indirect branch is refused before a write,
    // because CFG reads as on.
    let mut indirect = vec![0xFF, 0x25, 0, 0, 0, 0]; // jmp [rip+0]
    indirect.extend(0x0000_1000_0000u64.to_le_bytes());
    let indirect_site = site(
        "cfg-stub-indirect",
        Some(0x400),
        expected(&before),
        Injection::CallStub,
        &[],
        code(&indirect),
        0,
    );
    // SAFETY: refused before writing.
    let refused = unsafe { install_with(base, 0x1000, indirect_site, cfg_on) };
    assert!(
        matches!(refused, Err(SiteError::IndirectUnderCfg { at: 0, .. })),
        "{refused:?}"
    );
    assert_eq!(page.read(0x400, 6), before, "nothing is written");
}

/// A set whose second site is refused (an entry window over a `jcc`, which
/// cannot be relocated) rolls the first site back to its exact bytes: the
/// site the detour displaced is the one that must come back.
#[test]
fn a_set_refusal_restores_a_detoured_site_exactly() {
    let page = Page::new().expect("a code page");
    let base = page.base();
    page.write(0x100, &[0xB8, 0x2A, 0x00, 0x00, 0x00, 0xC3]);
    // 0x200: `jcc +5; nop; nop; nop`: a window `arch::displaced` refuses.
    page.write(0x200, &[0x74, 0x05, 0x90, 0x90, 0x90]);
    page.write(0x800, &[0xB8, 0x07, 0x00, 0x00, 0x00, 0xC3]);
    let one = page.read(0x100, 6);
    let two = page.read(0x200, 5);
    let sites = [
        site(
            "set-entry",
            Some(0x100),
            expected(&one[..5]),
            Injection::Entry,
            &[],
            &[],
            page.at(0x800),
        ),
        site(
            "set-not-displaceable",
            Some(0x200),
            expected(&two),
            Injection::Entry,
            &[],
            &[],
            page.at(0x800),
        ),
    ];
    // SAFETY: our page, no thread runs either site.
    let set = unsafe { HookSet::install(base, 0x1000, &sites) };
    match set {
        Err(SetError::Refused {
            site: "set-not-displaceable",
            error: SiteError::NotDisplaceable { .. },
            rolled_back: 1,
            unrestored: 0,
        }) => {}
        other => panic!("unexpected: {other:?}"),
    }
    assert_eq!(
        page.read(0x100, 6),
        one,
        "the detoured site is restored exactly"
    );
    assert_eq!(page.read(0x200, 5), two, "the refused site is untouched");
    assert_eq!(page.call0(0x100), 42, "the first site runs as it did");
}
