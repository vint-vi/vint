//! Device-free checks of the open's requirement decisions.

use super::*;
use windows::Win32::Graphics::Direct3D12::D3D_SHADER_MODEL_6_6;

const WITHOUT_CASTING: DeviceRequirements = DeviceRequirements { typed_format_casting: false, ..DeviceRequirements::NATIVE };

/// The product requires typed format casting: a device without it is refused
/// at open by name, before any view of the title can remove it.
#[test]
fn a_device_without_typed_casting_is_refused_by_name() {
    match typed_casting(DeviceRequirements::NATIVE, false) {
        Err(Error::Unsupported { step: Step::DeviceOptions, shape }) => assert_eq!(shape, "casting-fully-typed-format"),
        other => panic!("expected the named refusal, got {other:?}"),
    }
}

#[test]
fn a_device_with_typed_casting_passes() {
    assert!(typed_casting(DeviceRequirements::NATIVE, true).is_ok());
}

#[test]
fn a_caller_that_does_not_require_it_is_not_refused() {
    assert!(typed_casting(WITHOUT_CASTING, false).is_ok());
}

#[test]
fn a_device_below_shader_model_6_7_is_refused_by_name() {
    match shader_model(D3D_SHADER_MODEL_6_6) {
        Err(Error::Unsupported { shape, .. }) => assert_eq!(shape, "shader-model-6.7"),
        other => panic!("{other:?}"),
    }
    assert!(shader_model(D3D_SHADER_MODEL_6_7).is_ok());
}

/// The mark is in the name Linux gives an AMD adapter, never in Windows's,
/// and means nothing on another vendor's adapter or the software one.
#[test]
fn radv_is_told_by_the_adapters_name() {
    let adapter = |name: &str, vendor, software| AdapterInfo { luid: 0, name: name.into(), dedicated_video_memory: 0, software, vendor };
    let radv = "AMD Radeon RX 7900 XTX (RADV NAVI31)";
    assert!(adapter(radv, 0x1002, false).radv());
    assert!(!adapter("AMD Radeon RX 7900 XTX", 0x1002, false).radv());
    assert!(!adapter(radv, 0x10de, false).radv());
    assert!(!adapter(radv, 0x1002, true).radv());
}

/// Two adapters whose LUIDs differ only in the high part are two adapters.
#[test]
fn a_luid_keeps_both_halves() {
    use windows::Win32::Foundation::LUID;
    assert_eq!(luid_bits(LUID { LowPart: 0x1_42AB, HighPart: 0 }), 0x1_42AB);
    assert_eq!(luid_bits(LUID { LowPart: 0x1_42AB, HighPart: 1 }), 0x1_0001_42AB);
    assert_eq!(luid_bits(LUID { LowPart: u32::MAX, HighPart: -1 }), u64::MAX);
}
