use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

#[test]
fn exactly_the_seven_imports_resolve() {
    for name in [CTOR, DTOR, BUILD, COPY, PREBUILD, REHYDRATE, MORTON] {
        assert!(export("xboxbvhbuilder.dll", name).is_some(), "{name}");
    }
    assert!(export(DLL, "?BuildRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXXZ").is_none());
    assert!(export("xg_xs.dll", CTOR).is_none());
    assert_eq!(export(DLL, CTOR), Some(ctor as *const () as usize));
}

#[repr(C)]
struct FakeUnknown {
    vtable: &'static [unsafe extern "system" fn(*mut c_void) -> u32; 3],
    refs: AtomicU32,
}

unsafe extern "system" fn qi(_: *mut c_void) -> u32 {
    unreachable!()
}
unsafe extern "system" fn add(o: *mut c_void) -> u32 {
    unsafe { (*(o as *const FakeUnknown)).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}
unsafe extern "system" fn rel(o: *mut c_void) -> u32 {
    unsafe { (*(o as *const FakeUnknown)).refs.fetch_sub(1, Ordering::Relaxed) - 1 }
}
static VTABLE: [unsafe extern "system" fn(*mut c_void) -> u32; 3] = [qi, add, rel];

#[test]
fn ctor_holds_one_device_reference_and_dtor_drops_it() {
    let mut device = FakeUnknown { vtable: &VTABLE, refs: AtomicU32::new(1) };
    let raw = (&mut device as *mut FakeUnknown).cast::<c_void>();
    let mut storage = [0xAAu8; 0x18];
    let this = storage.as_mut_ptr().cast::<Builder>();
    let made = unsafe { ctor(this, raw, 0) };
    assert_eq!(made, this);
    assert_eq!(device.refs.load(Ordering::Relaxed), 2);
    unsafe { set_64bit_morton_codes(this, 1) };
    unsafe { dtor(this) };
    assert_eq!(device.refs.load(Ordering::Relaxed), 1);
}

/// The refusals are `extern "system"` stops (they abort, so they are tested
/// through the shape they decide on).
#[test]
fn ctor_refuses_null_arguments_and_an_unproved_flag() {
    assert_eq!(ctor_shape(false, 0), Ok(()));
    assert_eq!(ctor_shape(true, 0), Err("xdxr-ctor-null-argument"));
    assert_eq!(ctor_shape(false, 1), Err("xdxr-ctor-flag-unported"));
}
