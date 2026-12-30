use super::*;

fn pad_bytes(pad: &PadState) -> [u8; PAD_BYTES] {
    let mut bytes = [0u8; PAD_BYTES];
    // SAFETY: `PadState` is `PAD_BYTES` of plain data.
    unsafe {
        std::ptr::copy_nonoverlapping(
            (pad as *const PadState).cast::<u8>(),
            bytes.as_mut_ptr(),
            PAD_BYTES,
        )
    };
    bytes
}

#[test]
fn a_pad_slot_device_is_owned_by_its_slot() {
    for slot in 0..PADS {
        assert_eq!(device_owner(slot, true), PadDevice::Slot(slot));
        assert_eq!(PadDevice::Slot(slot).name(), "slot");
    }
}

#[test]
fn the_one_pad_device_is_the_merged_stand_in() {
    assert_eq!(device_owner(FALLBACK, true), PadDevice::Merged);
    assert_eq!(PadDevice::Merged.name(), "merged");
    assert_eq!(
        FALLBACK, PADS,
        "the merged device is the one past the slots"
    );
}

#[test]
fn the_keyboard_and_mouse_devices_are_named_but_not_pads() {
    assert_eq!(device_owner(KEYBOARD, true), PadDevice::Keyboard);
    assert_eq!(device_owner(MOUSE, true), PadDevice::Mouse);
    assert_eq!(PadDevice::Keyboard.name(), "keyboard");
    assert_eq!(PadDevice::Mouse.name(), "mouse");
}

#[test]
fn a_device_past_the_block_or_from_another_hub_is_stale() {
    assert_eq!(device_owner(DEVICES, true), PadDevice::Stale);
    assert_eq!(device_owner(usize::MAX, true), PadDevice::Stale);
    assert_eq!(
        device_owner(0, false),
        PadDevice::Stale,
        "another hub generation"
    );
    assert_eq!(PadDevice::Stale.name(), "stale");
}

#[test]
fn a_pointer_outside_the_block_is_foreign_and_a_mid_device_pointer_is_too() {
    let stride = size_of::<Device>();
    let base = 0x1000usize;
    assert_eq!(block_index(base, base, stride, DEVICES), Some(0));
    assert_eq!(block_index(base + stride, base, stride, DEVICES), Some(1));
    assert_eq!(
        block_index(base + stride * FALLBACK, base, stride, DEVICES),
        Some(FALLBACK)
    );
    assert_eq!(
        block_index(base - 8, base, stride, DEVICES),
        None,
        "below the block"
    );
    assert_eq!(
        block_index(base + stride * DEVICES, base, stride, DEVICES),
        None,
        "past the block"
    );
    assert_eq!(
        block_index(base + 8, base, stride, DEVICES),
        None,
        "mid-device"
    );
    assert_eq!(block_index(base, 0, stride, DEVICES), None, "no block yet");
    assert_eq!(PadDevice::Foreign.name(), "foreign");
}

#[test]
fn a_holder_with_no_device_is_missing() {
    assert_eq!(classify_pad_device(std::ptr::null()), PadDevice::Missing);
    assert_eq!(PadDevice::Missing.name(), "missing");
}

#[test]
fn a_device_in_the_live_block_classifies_as_its_slot() {
    // The hub is the block every title pointer comes from; this proves the
    // published base/stride/back-pointer match the real `Device` layout.
    let hub: &'static Hub = *HUB;
    for slot in 0..PADS {
        let pointer = &hub.devices[slot] as *const Device as *const c_void;
        assert_eq!(hub.classify(pointer), PadDevice::Slot(slot));
    }
    let merged = &hub.devices[FALLBACK] as *const Device as *const c_void;
    assert_eq!(hub.classify(merged), PadDevice::Merged);
    // A second hub (the tests build them) must not be mistaken for this
    // one's devices, even though its block has the same shape.
    let (other, _) = fake();
    let foreign = &other.devices[0] as *const Device as *const c_void;
    assert_eq!(hub.classify(foreign), PadDevice::Foreign);
}

#[test]
fn the_merged_sample_reads_back_the_published_pad() {
    let snapshot = MergedSnapshot::new();
    let mut out = [0u8; PAD_BYTES];
    assert!(!snapshot.read(out.as_mut_ptr()), "nothing published yet");
    let pad = PadState {
        buttons: 0x1004,
        left_trigger: 0.5,
        right_trigger: 1.0,
        left_x: -0.25,
        ..PadState::default()
    };
    snapshot.publish(Some(&pad));
    assert!(snapshot.read(out.as_mut_ptr()));
    assert_eq!(out, pad_bytes(&pad));
    snapshot.publish(None);
    assert!(
        !snapshot.read(out.as_mut_ptr()),
        "a cleared device answers nothing"
    );
}

#[test]
fn a_half_written_sample_is_refused_not_returned() {
    let snapshot = MergedSnapshot::new();
    let pad = PadState {
        buttons: 3,
        ..PadState::default()
    };
    snapshot.publish(Some(&pad));
    // Hold the seqlock in its odd (writing) state, as a writer does
    // between its two bumps. The reader must refuse, not copy.
    snapshot.seq.fetch_add(1, Ordering::AcqRel);
    let mut out = [0u8; PAD_BYTES];
    assert!(!snapshot.read(out.as_mut_ptr()));
    assert_eq!(out, [0u8; PAD_BYTES], "nothing was written");
    snapshot.seq.fetch_add(1, Ordering::Release);
    assert!(snapshot.read(out.as_mut_ptr()));
    assert_eq!(out, pad_bytes(&pad));
}
