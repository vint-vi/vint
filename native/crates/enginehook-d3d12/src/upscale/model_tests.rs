use super::*;

#[test]
fn a_forced_model_declines_the_providers_ahead_of_it() {
    assert_eq!(plan(Model::Auto), None);
    assert_eq!(plan(Model::Int8), Some((1, 0..1)));
    assert_eq!(plan(Model::Int8Lite), Some((3, 0..3)));
}

#[test]
fn a_later_model_gives_the_other_slots_back_to_the_dll() {
    use Answer::{Accept, Decline, Own};
    let slots = |model| [0, 1, 2, 3].map(|index| answer(model, index));
    assert_eq!(slots(Model::Int8Lite), [Decline, Decline, Decline, Accept]);
    assert_eq!(slots(Model::Int8), [Decline, Accept, Own, Own]);
    assert_eq!(slots(Model::Auto), [Own; 4]);
}

/// On the software device a forced model is refused and every slot of the
/// vendored DLL stays the DLL's own.
#[test]
fn a_model_the_device_cannot_run_is_refused_and_writes_nothing() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fidelityfx-sdk-2.4.0/Kits/FidelityFX/signedbin");
    let sdk = super::super::ffx::Sdk::load(&dir).expect("the vendored DLLs load");
    let build = build_of(&sdk.upscaler_blake3).expect("the known build");
    // SAFETY: the module just loaded from that file.
    let providers = unsafe { Providers::bind(sdk.upscaler_base, build) }.expect("the live layout");
    let slot = |row: &ProviderRow| {
        // SAFETY: a vtable slot of the loaded module.
        unsafe { ((sdk.upscaler_base + row.vtable + 8 * CHECK_SLOT) as *const usize).read() }
    };
    let own = || build.providers.iter().all(|row| slot(row) == sdk.upscaler_base + row.check);
    assert!(own());
    for model in [Model::Int8, Model::Int8Lite] {
        assert_eq!(providers.force(model, &device), Err(MODEL_UNSUPPORTED));
        assert!(own());
    }
    assert_eq!(providers.force(Model::Auto, &device), Ok(None));
    assert!(own());
}

#[test]
fn a_model_runs_only_where_the_dll_checks_say_so() {
    // RDNA 3 (7900 XTX): INT8 accepts, FP8 / RDNA 2 / Lite decline.
    let rdna3 = [false, true, false, false];
    assert_eq!(first(rdna3), Some(1), "AMD's own pick is INT8");
    assert!(runs(Model::Int8, rdna3) && runs(Model::Int8Lite, rdna3));
    // RDNA 2: only the RDNA 2 INT8 path.
    let rdna2 = [false, false, true, false];
    assert!(!runs(Model::Int8, rdna2));
    assert!(runs(Model::Int8Lite, rdna2));
    // Not an FSR 4 GPU.
    assert!(!runs(Model::Int8Lite, [false; 4]));
    assert_eq!(first([false; 4]), None);
}

/// A tiny fake effect module: the row's table, provider objects and vtables
/// in host memory at small RVAs.
struct FakeModule {
    memory: Vec<u64>,
}

impl FakeModule {
    const BUILD: Build = Build {
        blake3: "test",
        version: "0",
        table: 0x100,
        providers: [
            ProviderRow { name: "FP8", vtable: 0x200, check: 0x400 },
            ProviderRow { name: "INT8", vtable: 0x240, check: 0x420 },
            ProviderRow { name: "INT8 (RDNA 2)", vtable: 0x280, check: 0x440 },
            ProviderRow { name: "INT8 Lite", vtable: 0x2C0, check: 0x460 },
        ],
    };

    fn new() -> FakeModule {
        let mut memory = vec![0u64; 0x200];
        let base = memory.as_mut_ptr() as usize;
        for (index, row) in Self::BUILD.providers.iter().enumerate() {
            let object = base + 0x600 + 0x20 * index;
            // SAFETY: inside the vector.
            unsafe {
                *((base + Self::BUILD.table + 8 * index) as *mut usize) = object;
                *(object as *mut usize) = base + row.vtable;
                *((base + row.vtable + 8 * CHECK_SLOT) as *mut usize) = base + row.check;
            }
        }
        FakeModule { memory }
    }

    fn base(&self) -> usize {
        self.memory.as_ptr() as usize
    }

    fn set_slot(&mut self, index: usize, value: usize) {
        let base = self.memory.as_ptr() as usize;
        let at = base + Self::BUILD.providers[index].vtable + 8 * CHECK_SLOT;
        // SAFETY: inside the vector.
        unsafe { *(at as *mut usize) = value };
    }
}

#[test]
fn a_foreign_check_slot_is_refused_for_a_forced_model_and_left_alone_for_auto() {
    let mut module = FakeModule::new();
    let base = module.base();
    // SAFETY: the module's data is the row's.
    assert!(unsafe { Providers::bind(base, &FakeModule::BUILD) }.is_ok());
    module.set_slot(0, base + 0x800);
    // SAFETY: the slot holds another tool's function, the rest is the row's.
    assert_eq!(unsafe { Providers::bind(base, &FakeModule::BUILD) }.err(), Some(MODEL_LAYOUT));
    // The provider objects still identify the row: the first start's read of
    // the DLL's own checks does not depend on the changed slot.
    assert!(unsafe { objects(base, &FakeModule::BUILD) }.is_ok());
    assert_eq!(unidentified(Model::Auto, AUTO_FOREIGN_LAYOUT, MODEL_LAYOUT), Ok(AUTO_FOREIGN_LAYOUT));
    assert_eq!(unidentified(Model::Int8Lite, AUTO_FOREIGN_LAYOUT, MODEL_LAYOUT), Err(MODEL_LAYOUT));
    assert_eq!(unidentified(Model::Auto, AUTO_UNKNOWN_BUILD, MODEL_DLL_UNKNOWN), Ok(AUTO_UNKNOWN_BUILD));
    assert_eq!(unidentified(Model::Int8, AUTO_UNKNOWN_BUILD, MODEL_DLL_UNKNOWN), Err(MODEL_DLL_UNKNOWN));
    assert_eq!(unidentified(Model::Int8Lite, AUTO_OWN_UPSCALER, MODEL_OWN_UPSCALER), Err(MODEL_OWN_UPSCALER));
}

#[test]
fn only_the_known_build_is_named() {
    let known = build_of("E4E6C7B867B8F8767EBF710FD97187D21432542458CA55E816B7B2803FE97834").expect("the 2.4.0 row");
    assert_eq!(known.version, "4.1.2.4555");
    assert!(build_of(&"0".repeat(64)).is_none());
}

enginehook_contract::test_card::card_test! {
because "FSR 4 runs on RDNA 3 and later";
/// The vendored signed DLL is the known row, and on the real adapter the
/// DLL's own checks and a forced Lite create.
fn the_vendored_dll_is_the_known_build_and_lite_can_be_forced() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../vendor/fidelityfx-sdk-2.4.0/Kits/FidelityFX/signedbin");
    let hash = file_blake3(&dir.join(super::super::ffx::UPSCALER_DLL)).expect("the file");
    let build = build_of(&hash).expect("the known build");
    let sdk = super::super::ffx::Sdk::load(&dir).expect("loads");
    let device = crate::device::open(crate::device::AdapterRequest::Default, crate::device::DeviceRequirements::NATIVE) // card-check: allow(inside the card test)
        .expect("a device");
    // SAFETY: the module just loaded from that file.
    let providers = unsafe { Providers::bind(sdk.upscaler_base, build) }.expect("the live layout");
    let supported = providers.supported(device.device());
    println!("checks {supported:?}, AMD picks {:?}", first(supported).map(|i| providers.name(i)));
    let chosen = providers.force(Model::Int8Lite, device.device()).expect("Lite runs here");
    println!("forced {}", providers.name(chosen.expect("an index")));
    let plan = super::super::ffx::CreatePlan { flags: 1 | 8, max_render: (1706, 960), max_upscale: (2560, 1440), version: 0x0100_1001 };
    let (context, provider) = sdk.create(device.device(), &plan).expect("a context");
    println!("provider {} {:#x}", provider.name, provider.id);
    // SAFETY: never used on a list.
    unsafe { sdk.destroy(context) };
}
}

/// The first start's question, asked of the vendored signed DLL on the software
/// device: it answers (whichever way) and forces nothing; a folder without the
/// DLL is a refusal, never "not available".
#[test]
fn the_first_start_asks_the_dll_and_a_missing_dll_is_a_refusal() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fidelityfx-sdk-2.4.0/Kits/FidelityFX/signedbin");
    let answer = offer(&dir, &device);
    println!("software device: {answer:?}");
    assert!(matches!(answer, Ok(Offer::Shipped { .. })), "{answer:?}");
    assert_eq!(offer(&dir, &device), answer);
    assert_eq!(offer(&dir.join("absent"), &device), Err(super::super::ffx::UPSCALER_MISSING));
}
