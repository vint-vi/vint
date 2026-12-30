//! The GPU this binary is built for: constants chosen by cargo features, never
//! at run time (`docs/building.md`, "Build flavours").
//!
//! The vendor extension (AGS, feature `amd`) and the facts of the GPU are
//! two things: a flavour can lack the first on the same GPU. The NVIDIA
//! flavour (feature `nvidia`) is written from what other projects saw on
//! those cards; tried on one, it shows pictures with faults. The Intel
//! flavour (feature `intel`) is written from what Intel and Microsoft publish
//! and what cards of the Arc B series report; nothing of it has run on a card.

/// The flavour's name, as the start line and the stop report print it.
pub const FLAVOUR: &str = if NVIDIA {
    "nvidia (experimental, not tested)"
} else if INTEL {
    "intel (experimental, not tested)"
} else if AGS {
    "amd-ags"
} else {
    "standard"
};

/// The flavour as the panel's corner names it, after the version.
pub(crate) const PANEL_VERSION: &str = if NVIDIA {
    concat!(env!("CARGO_PKG_VERSION"), "  NVIDIA")
} else if INTEL {
    concat!(env!("CARGO_PKG_VERSION"), "  Intel")
} else if AGS {
    concat!(env!("CARGO_PKG_VERSION"), "  AMD")
} else {
    concat!(env!("CARGO_PKG_VERSION"), "  Standard")
};

/// Whether hardware devices are made through AMD GPU Services and the
/// translator uses its driver-extension intrinsics.
pub const AGS: bool = cfg!(feature = "amd");

/// Whether this is the NVIDIA flavour (experimental).
pub const NVIDIA: bool = cfg!(feature = "nvidia");

/// Whether this is the Intel flavour (experimental).
pub const INTEL: bool = cfg!(feature = "intel");

#[cfg(all(feature = "amd", feature = "nvidia"))]
compile_error!("nvidia-with-amd: one binary is for one GPU maker; build with --features nvidia");
#[cfg(all(feature = "intel", any(feature = "amd", feature = "nvidia")))]
compile_error!("intel-with-another-maker: one binary is for one GPU maker; build with --features intel");

/// Intel's PCI vendor id.
const INTEL_VENDOR: u32 = 0x8086;

/// AMD's PCI vendor id: the translator's AMD forms are for it alone.
pub const AMD_VENDOR: u32 = 0x1002;

/// The PCI vendor id of the adapters this build runs on. AMD in the `amd`
/// and the standard flavour: the translator's forms and wave widths, and the
/// fused `f32` multiply-add of vertex and mesh stages, are proven on its
/// compiler only.
pub const VENDOR: u32 = if NVIDIA {
    0x10de
} else if INTEL {
    INTEL_VENDOR
} else {
    AMD_VENDOR
};

/// The most lanes a wave has on the build's GPU, as the translator is told; 0
/// where it has the console's 64 and the driver chooses per program (AMD).
/// Every NVIDIA card runs 32. Intel's compiler gives a program 8, 16 or 32
/// (`WaveLaneCountMax` 32 on every Arc), and 32 to a compute program that
/// names it. The device open checks it (`nvidia-lane-count`,
/// `intel-lane-count`).
pub const LANES: u32 = if NVIDIA || INTEL { 32 } else { 0 };

/// The fewest lanes a wave of the build's GPU may have, where [`LANES`] is not
/// 0: NVIDIA's are all of 32. An Arc A reports 8, an Arc B and the Xe2 and Xe3
/// chips 16; the translator is told the smaller, so what it makes holds for
/// both.
pub const LEAST_LANES: u32 = if INTEL { 8 } else { LANES };

/// The most views the build's shaders reach in the shader-visible heap. The
/// title's own layout asks for 1,245,184 and uses every slot range of it in
/// turn. AMD makes the heap as
/// asked. NVIDIA takes 1,000,000 (`MaxViewDescriptorHeapSize` of an RTX 5070
/// Ti, and D3D12's own promise for tier 3): the heap is made that long, its
/// last slot is the null view the shaders read for any index past it, the
/// title's node arena gets the blocks that fit before it, and a title view
/// there or past it is the stop `view-heap-limit` (`descriptor/identity.rs`).
/// Every Intel card reports the same 1,000,000.
pub const VIEW_SLOTS: u32 = if NVIDIA || INTEL { 1_000_000 } else { u32::MAX };

/// The most views the open device says it takes; `u32::MAX` until one did.
static DEVICE_VIEWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Takes the open device's `MaxViewDescriptorHeapSize`.
pub(crate) fn set_device_views(most: u32) {
    DEVICE_VIEWS.store(most, std::sync::atomic::Ordering::Relaxed);
}

/// The most views the title's layout may have: [`VIEW_SLOTS`] or what the
/// open device takes, the smaller. vkd3d-proton takes 1,000,000 where it does
/// not use its descriptor heap path (its descriptor or instruction checks) or
/// the card has no upload heap. The layout then ends before that, so the
/// shaders need no limit of their own. Read when the title's sites are planned, after the device opened.
pub fn view_slots() -> u32 {
    VIEW_SLOTS.min(DEVICE_VIEWS.load(std::sync::atomic::Ordering::Relaxed))
}

/// The sizes a sampler's descriptor may have, the answer of
/// `GetDescriptorHandleIncrementSize(SAMPLER)`: 16 bytes on AMD, 32 on NVIDIA
/// (an RTX 5070 Ti reported it) and on vkd3d-proton with its descriptor or
/// instruction checks on, which leave its descriptor heap path. The host's
/// answer decides, not the flavour; another one is the stop
/// `sampler-increment` (`console/device/heap.rs`). The title's programs do not
/// see it: they name a sampler by its index times the console's 16 bytes, on
/// every host (`descriptor/heaps.rs`, `sampler_word`).
pub const SAMPLER_SIZES: [u32; 2] = [16, 32];

/// (title's format, the format its targets are made in on NVIDIA): the same
/// channels in the same order. Every 4-bit level of `R8G8B8A8_UNORM` is exact
/// and every 5-bit one within 1/510; a 16-bit float holds every `R9G9B9E5`
/// value.
pub const NVIDIA_STAND_INS: [(u32, u32); 3] = [(86, 28), (115, 28), (67, 10)];

/// The same on Intel: `R9G9B9E5` alone, which its cards have no render target of.
pub const INTEL_STAND_INS: [(u32, u32); 1] = [(67, 10)];

/// The formats the build's card refuses as a render target or for unordered
/// access, each with the wider one the title's targets are made in instead
/// (`target_format.rs`). None on AMD, which takes the title's own.
pub const STAND_INS: &[(u32, u32)] = if NVIDIA {
    &NVIDIA_STAND_INS
} else if INTEL {
    &INTEL_STAND_INS
} else {
    &[]
};

/// Whether the build has stand-in formats at all: a view takes its texture's,
/// a refused create names the use the card lacks, and the start line says what
/// the card refuses.
pub const STAND_IN_TARGETS: bool = !STAND_INS.is_empty();

/// Whether an sRGB texture with unordered access is made typeless. No card
/// writes sRGB through unordered access; every project that runs the title on
/// NVIDIA makes such a texture typeless, so that flavour does
/// (`target_format::written`).
pub const SRGB_WRITTEN_TYPELESS: bool = NVIDIA;

/// Whether every graphics stage reads the quad-mask constant, so that the
/// list writes it at each root signature bind: added to the row of a root
/// constant it hides it from a driver that otherwise returns an older draw's
/// value (NVIDIA; `pipeline/variant/mask_param.rs`, `console/list/quad_mask.rs`).
pub(crate) const MASK_IN_EVERY_STAGE: bool = NVIDIA;

/// Whether the host root signatures promise nothing of the data behind a
/// root view, whatever the title promised (NVIDIA;
/// `pipeline/make/derived_root.rs`). With [`MASK_IN_EVERY_STAGE`] it is the form
/// of root signature no other flavour reads back from a recorded list
/// (`pipeline/prepare/precreate/flavour.rs`).
pub(crate) const ROOT_DATA_VOLATILE: bool = NVIDIA;

/// The stack a thread needs before it asks the build's driver to compile a
/// pipeline, in bytes; 0 where any thread's will do. NVIDIA's compiler runs
/// through 2 MB on some of the title's programs
/// (`pipeline/prepare/compile_stack.rs`).
pub(crate) const COMPILE_STACK: usize = if NVIDIA { 64 << 20 } else { 0 };

/// The acceleration-structure build flags the driver is given for the title's
/// `flags`. NVIDIA's can hang (Xid 109) on `ALLOW_COMPACTION` in an update, so
/// an update goes without it there: Vodka's rule (`resolved_build_flags`), which
/// keeps the source's own right to a compact copy. The DXR text wants the flag
/// repeated. Every other flavour passes the title's flags on.
pub(crate) const fn build_flags(flags: u32) -> u32 {
    use enginehook_contract::accel::{ACCEL_FLAG_ALLOW_COMPACTION, ACCEL_FLAG_PERFORM_UPDATE};
    if NVIDIA && flags & ACCEL_FLAG_PERFORM_UPDATE != 0 { flags & !ACCEL_FLAG_ALLOW_COMPACTION } else { flags }
}

/// The refusal name of a hardware adapter this build is not for, before any
/// device call.
pub(crate) const fn refusal(vendor: u32) -> Option<&'static str> {
    if vendor == VENDOR {
        None
    } else if NVIDIA {
        Some("nvidia-device-not-nvidia")
    } else if INTEL {
        Some("intel-device-not-intel")
    } else if AGS {
        Some("ags-device-not-amd")
    } else {
        Some("standard-device-not-amd")
    }
}

/// The refusal name of a device whose waves (`least` to `most` lanes) are not
/// the ones the translated shaders are made for.
#[cfg_attr(feature = "amd", allow(dead_code))]
pub(crate) const fn lane_refusal(least: u32, most: u32) -> Option<&'static str> {
    if LANES == 0 || (most == LANES && LEAST_LANES <= least && least <= most) {
        None
    } else if INTEL {
        Some("intel-lane-count")
    } else {
        Some("nvidia-lane-count")
    }
}

/// The refusal name of an Intel card without atomics of 64 bits on typed
/// views (`AtomicInt64OnTypedResourceSupported`): the Arc A series and the
/// chips before Xe2. The translated programs that use such an atomic say so
/// in their container, and D3D12 refuses their pipelines there; the device
/// open names it instead (`device_standard.rs`).
#[cfg(feature = "intel")]
pub(crate) const fn intel_refusal(long_atomics: bool) -> Option<&'static str> {
    if long_atomics { None } else { Some("intel-card-without-64-bit-atomics-on-typed-views") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_adapter_of_the_builds_vendor_gets_a_device() {
        let name = if NVIDIA {
            "nvidia-device-not-nvidia"
        } else if INTEL {
            "intel-device-not-intel"
        } else if AGS {
            "ags-device-not-amd"
        } else {
            "standard-device-not-amd"
        };
        for (vendor, this_build) in [(0x1002, !NVIDIA && !INTEL), (0x10de, NVIDIA), (0x8086, INTEL)] {
            assert_eq!(refusal(vendor), (!this_build).then_some(name), "{vendor:#x}");
        }
    }

    #[test]
    fn only_an_nvidia_update_goes_without_the_compaction_flag() {
        // ALLOW_UPDATE | ALLOW_COMPACTION, then with PERFORM_UPDATE.
        assert_eq!(build_flags(0x3), 0x3);
        assert_eq!(build_flags(0x23), if NVIDIA { 0x21 } else { 0x23 });
    }

    #[test]
    fn only_a_build_with_a_lane_count_checks_it() {
        assert_eq!(lane_refusal(32, 32), None);
        let name = if INTEL { "intel-lane-count" } else { "nvidia-lane-count" };
        assert_eq!(lane_refusal(32, 64), (NVIDIA || INTEL).then_some(name));
        // An Arc A's answer and an Arc B's; a card of 4 lanes is none of them.
        assert_eq!(lane_refusal(8, 32), NVIDIA.then_some(name));
        assert_eq!(lane_refusal(16, 32), NVIDIA.then_some(name));
        assert_eq!(lane_refusal(4, 32), (NVIDIA || INTEL).then_some(name));
        assert_eq!(lane_refusal(8, 16), (NVIDIA || INTEL).then_some(name));
    }

    #[cfg(feature = "intel")]
    #[test]
    fn a_card_before_the_arc_b_series_is_named_by_what_it_lacks() {
        assert_eq!(intel_refusal(true), None);
        assert_eq!(intel_refusal(false), Some("intel-card-without-64-bit-atomics-on-typed-views"));
    }
}
