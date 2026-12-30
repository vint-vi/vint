use super::*;

/// The audio mixer's word (DSP buffer and ring, `mov edx, 0F0814000h`).
const AUDIO: u64 = 0xF081_4000;
/// Bink2Scarlett's own heap (`mov edx, 5E50000h`).
const BINK: u64 = 0x05E5_0000;

#[test]
fn attribute_fields_decode_as_xmem_h_declares() {
    let a = Attributes::decode(AUDIO);
    assert_eq!(
        (a.object_type, a.page_size, a.allocator_id, a.alignment, a.memory_type),
        (0, 1, 129, 0x10, 7)
    );
    assert!(!a.address_32bit);
    let b = Attributes::decode(BINK);
    assert_eq!((b.page_size, b.allocator_id, b.alignment, b.memory_type), (0, 0xE5, 5, 0));
    assert!(Attributes::decode(1 << 33).address_32bit);
    assert_eq!(Attributes::decode(1 << 34).reserved, 1);
}

#[test]
fn the_callers_shapes_are_cpu_blocks_with_their_alignment() {
    let audio = decode(0x60000, AUDIO).unwrap();
    assert_eq!((audio.layout.size(), audio.layout.align()), (0x60000, 64 * 1024));
    let bink = decode(0x1040, BINK).unwrap();
    assert_eq!(bink.layout.align(), 32);
    // Attributes 0 (the audio flag off, diagnostics default): any alignment.
    assert_eq!(decode(0x80, 0).unwrap().layout.align(), ALIGNMENT_ANY);
    // XALLOC_ALIGNMENT_4 still gets the heap's 16-byte minimum.
    assert_eq!(decode(8, 2 << 24).unwrap().layout.align(), ALIGNMENT_ANY);
    assert_eq!(decode(8, 0x13 << 24).unwrap().layout.align(), 512 * 1024);
}

#[test]
fn device_read_shapes_are_refused_by_name() {
    let memtype = |t: u64, id: u64| (t << 29) | (id << 16);
    for t in [1, 2, 3, 4, 5, 6, 8, 9, 0xA, 0xB, 0xC] {
        assert_eq!(decode(64, memtype(t, 129)).unwrap_err().name(), "cpu-alloc-gpu-shape", "type {t}");
    }
    // Physical-cacheable is CPU memory only for the audio allocator.
    assert_eq!(decode(64, memtype(7, 0)).unwrap_err().name(), "cpu-alloc-gpu-shape");
    assert_eq!(decode(64, memtype(7, 128)).unwrap_err().name(), "cpu-alloc-gpu-shape");
    assert_eq!(decode(64, memtype(0xD, 0)).unwrap_err().name(), "cpu-alloc-memory-type");
    assert_eq!(decode(64, 1 << 33).unwrap_err().name(), "cpu-alloc-32bit-mapping");
    assert_eq!(decode(64, 1 << 40).unwrap_err().name(), "cpu-alloc-reserved-bits");
    assert_eq!(decode(64, 1 << 24).unwrap_err().name(), "cpu-alloc-alignment");
    assert_eq!(decode(64, 0x14 << 24).unwrap_err().name(), "cpu-alloc-alignment");
    assert_eq!(decode(0, 0).unwrap_err().name(), "cpu-alloc-zero-size");
}

#[test]
fn a_block_lives_until_its_one_matching_free() {
    let shape = decode(0x60000, AUDIO).unwrap();
    let base = allocate(shape).unwrap();
    assert_eq!(base as usize % (64 * 1024), 0);
    // SAFETY: the block is 0x60000 writable bytes.
    unsafe {
        base.write(1);
        base.add(0x5ffff).write(2);
    }
    let base = base as usize;
    // Other attributes, or a base never handed out: refused, block kept.
    assert_eq!(release(base, BINK).unwrap_err().name(), "cpu-free-attributes-mismatch");
    assert_eq!(release(base + 16, AUDIO).unwrap_err().name(), "cpu-free-unknown-base");
    release(base, AUDIO).unwrap();
    assert_eq!(release(base, AUDIO).unwrap_err().name(), "cpu-free-unknown-base");
}

#[test]
fn only_the_general_purpose_pair_is_served() {
    assert!(export("XMEM.dll", "XMemAlloc").is_some());
    assert!(export("xmem.dll", "XMemFree").is_some());
    for other in ["XMemVirtualAlloc", "XMemAllocatePhysicalPages", "XMemAllocDefault", "XMemFreeDefault"] {
        assert!(export("xmem.dll", other).is_none(), "{other}");
    }
    assert!(export("kernel32.dll", "XMemAlloc").is_none());
}
