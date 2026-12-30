//! The console allocator: the header's table layout, the two slots the engine
//! calls, and the named refusals.

use super::*;

/// A host device; a machine with none fails the test, never skips it.
fn device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

/// The memory the allocators' data blocks come from.
fn memory(device: &ID3D12Device) -> Arc<Memory> {
    let info = crate::device::DeviceInfo::from_device(device).expect("the device facts");
    Arc::new(Memory::new(device.clone(), &info, Default::default()).expect("the memory"))
}

/// The table entry at byte `offset`.
fn entry(offset: usize) -> *const () {
    TABLE.0[offset / 8]
}

#[test]
fn the_table_has_the_expected_layout() {
    // GraphicsUnknown 3 + D3D12Object 4 + DeviceChild 1 + Pageable 0 = 8
    // inherited entries, then Reset at +0x40 and SetAllocatorCallbackX at
    // +0x48: ten slots.
    assert_eq!(TABLE.0.len(), 10);
    assert_eq!(entry(slot::RESET), reset as *const ());
    assert_eq!(entry(slot::SET_CALLBACK_X), set_allocator_callback_x as *const ());
    assert_eq!(entry(slot::RELEASE), release as *const ());
    // The inherited private-data, name and device slots stay named stops.
    let stops = [
        object::unported_entry::<3>(),
        object::unported_entry::<4>(),
        object::unported_entry::<5>(),
        object::unported_entry::<6>(),
        object::unported_entry::<7>(),
    ];
    for (offset, stop) in [0x18, 0x20, 0x28, 0x30, 0x38].into_iter().zip(stops) {
        assert_eq!(entry(offset), stop, "{offset:#x}");
    }
}

#[test]
fn reset_and_set_callback_answer_on_the_native_allocator() {
    let device = device();
    let memory = memory(&device);
    let natives = Natives::new(&device, &Arc::default());
    for list_type in [0, 2] {
        let created = create(&natives, &memory, &Arc::default(), list_type).expect("a console allocator");
        let this: This = created.cast_const().cast();
        let console = console_allocator(this).expect("our table");
        assert_eq!(console.list_type(), list_type);
        let mut lease = console.lease().expect("a native allocator");
        assert!(lease.native().raw().is_some());
        assert_eq!(lease.recording(), 1, "the first recording on it");
        // A list still open on it: the title's reset is a named stop.
        assert_eq!(reset_body(this), Err("allocator-reset"));
        lease.closed(1, 0);
        lease.submitted(0, 1);
        // The engine's `+0x48` call: the provider is accepted, nothing kept.
        set_allocator_callback_x(this, 0x1455_5DF10usize as *const c_void, 0x1234);
        // The engine's `+0x40` call on an idle allocator.
        assert_eq!(reset(this), S_OK);
        assert_eq!(object::release_boxed::<ConsoleAllocator>(this), 0);
    }
}

#[test]
fn an_unknown_type_and_a_foreign_object_are_named() {
    let device = device();
    match create(&Natives::new(&device, &Arc::default()), &memory(&device), &Arc::default(), 1) {
        Err(Error::Unsupported { shape, .. }) => assert_eq!(shape, "allocator-type"),
        _ => panic!("type 1 is not the title's"),
    }
    assert_eq!(reset_body(std::ptr::null()), Err("console-allocator"));
    let foreign = Object::new(&crate::console::queue::TABLE);
    assert!(console_allocator(&foreign).is_none());
    assert_eq!(reset_body(&foreign), Err("console-allocator"));
}
