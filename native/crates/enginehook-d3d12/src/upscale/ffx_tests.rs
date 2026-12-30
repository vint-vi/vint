use super::*;

#[test]
fn only_fsr4_provider_names_pass() {
    assert!(provider_is_4("FSR 4.1.2"));
    assert!(provider_is_4("FSR 4.1.2 *"), "a driver-provided 4.x");
    assert!(provider_is_4("4.0.3"));
    assert!(!provider_is_4("FSR 3.1.5"));
    assert!(!provider_is_4("FSR 40.1"));
    assert!(!provider_is_4("FSR 4"));
    assert!(!provider_is_4(""));
}

#[test]
fn another_provider_passes_only_with_the_users_own_upscaler() {
    let named = |name: &str| Some(Provider { id: 7, name: name.to_owned() });
    for name in ["3.1.6", "0.0.0"] {
        assert_eq!(accepted(Origin::Shipped, named(name)), None, "{name}");
        assert_eq!(accepted(Origin::TakenOver, named(name)), named(name));
        assert_eq!(accepted(Origin::OtherFiles, named(name)), named(name));
    }
    assert_eq!(accepted(Origin::Shipped, named("4.1.2")), named("4.1.2"));
    assert_eq!(accepted(Origin::Shipped, None), None);
    assert_eq!(accepted(Origin::TakenOver, None).map(|p| p.name).as_deref(), Some("no name given"));
}

/// The four entries of an upscaler that answers OK and writes nothing.
fn silent(origin: Origin) -> Sdk {
    unsafe extern "C" fn create(_: *mut usize, _: *mut Header, _: *const c_void) -> u32 {
        RETURN_OK
    }
    unsafe extern "C" fn destroy(_: *mut usize, _: *const c_void) -> u32 {
        RETURN_OK
    }
    unsafe extern "C" fn call(_: *mut usize, _: *mut Header) -> u32 {
        RETURN_OK
    }
    Sdk {
        create,
        destroy,
        dispatch: call,
        query: call,
        loader: PathBuf::new(),
        upscaler: PathBuf::new(),
        upscaler_version: None,
        upscaler_base: 0,
        upscaler_blake3: String::new(),
        origin,
    }
}

#[test]
fn a_memory_answer_the_users_upscaler_leaves_out_is_zero() {
    #[repr(C)]
    struct Memory {
        header: Header,
        answer: *mut [u64; 2],
    }
    let asked = |origin, kind| {
        let mut answer = [u64::MAX; 2];
        let mut desc = Memory { header: Header { kind, next: std::ptr::null_mut() }, answer: &mut answer };
        let sdk = silent(origin);
        let head: *mut Header = (&raw mut desc).cast();
        // SAFETY: a complete query on this frame.
        unsafe {
            sdk.clear_unwritten(head);
            assert_eq!(sdk.query(1, head), RETURN_OK);
        }
        answer
    };
    assert_eq!(asked(Origin::TakenOver, QUERY_GPU_MEMORY), [0; 2]);
    assert_eq!(asked(Origin::Shipped, QUERY_GPU_MEMORY), [u64::MAX; 2], "the shipped DLL fills it itself");
    assert_eq!(asked(Origin::TakenOver, QUERY_JITTER_OFFSET), [u64::MAX; 2], "another query");
    assert_eq!(silent(Origin::TakenOver).provider(1), None, "no name written");
}

#[test]
fn missing_dlls_are_refused_by_name() {
    let dir = tempfile::tempdir().expect("a temp dir");
    assert_eq!(dll_paths(dir.path()).unwrap_err().name(), "fsr4-upscaler-dll-missing");
    std::fs::write(dir.path().join(UPSCALER_DLL), b"x").expect("write");
    assert_eq!(dll_paths(dir.path()).unwrap_err().name(), "fsr4-loader-missing");
    std::fs::write(dir.path().join(LOADER_DLL), b"x").expect("write");
    let (loader, upscaler) = dll_paths(dir.path()).expect("both present");
    assert_eq!(loader, dir.path().join(LOADER_DLL));
    assert_eq!(upscaler, dir.path().join(UPSCALER_DLL));
}

#[test]
fn a_file_that_is_not_a_dll_does_not_load() {
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join(UPSCALER_DLL), b"not a module").expect("write");
    std::fs::write(dir.path().join(LOADER_DLL), b"not a module").expect("write");
    assert_eq!(Sdk::load(dir.path()).err().map(Refusal::name), Some("fsr4-upscaler-dll-missing"));
}

enginehook_contract::test_card::card_test! {
because "FSR 4 runs on RDNA 3 and later";
/// The vendored signed SDK on the real adapter: loads, creates a context at
/// 1440p output / 960p render with the title's 4.1.1 version link, and the
/// provider is FSR 4.x. Needs an RDNA 3+ GPU and the SDK at
/// `vendor/fidelityfx-sdk-2.4.0`.
fn the_signed_sdk_creates_an_fsr4_context() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../vendor/fidelityfx-sdk-2.4.0/Kits/FidelityFX/signedbin");
    let sdk = Sdk::load(&dir).expect("the signed DLLs load");
    let device = crate::device::open(crate::device::AdapterRequest::Default, crate::device::DeviceRequirements::NATIVE) // card-check: allow(inside the card test)
        .expect("a device");
    let plan = CreatePlan { flags: 1 | 8, max_render: (1706, 960), max_upscale: (2560, 1440), version: 0x0100_1001 };
    for version in sdk.versions(device.device()) {
        println!("offered {} id={:#x}", version.name, version.id);
    }
    let (context, provider) = sdk.create(device.device(), &plan).expect("an FSR 4 context");
    println!("provider {} id={:#x} dll={:?} version={:?}", provider.name, provider.id, sdk.upscaler, sdk.upscaler_version);
    // SAFETY: never used on a list.
    assert_eq!(unsafe { sdk.destroy(context) }, RETURN_OK);
}
}
