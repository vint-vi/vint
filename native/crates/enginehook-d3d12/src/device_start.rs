//! The start line: what a bug report needs to know about this build and this
//! GPU, once per device open, and the same words in every stop report
//! (`enginehook_contract::sink::add_start_fact`). It names no path, user or
//! machine.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter1, IDXGIDevice};
use windows::core::Interface;

use enginehook_contract::sink;

/// `a.b.c.d` of a packed driver version.
fn version(packed: i64) -> String {
    let part = |shift: u32| packed as u64 >> shift & 0xFFFF;
    format!("{}.{}.{}.{}", part(48), part(32), part(16), part(0))
}

/// Records the adapter before its device is made, so that a refused device
/// open names it too. A query that fails is `unknown`: the line decides
/// nothing.
pub(super) fn adapter(adapter: &IDXGIAdapter1, name: &str) {
    // SAFETY: a live adapter; both calls only read.
    let id = unsafe { adapter.GetDesc1() }.map_or_else(|_| "unknown".to_owned(), |d| format!("{:04x}:{:04x}", d.VendorId, d.DeviceId));
    // SAFETY: as above.
    let driver = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.map_or_else(|_| "unknown".to_owned(), version);
    sink::add_start_fact("gpu", format!("{name:?} id={id} driver version={driver}"));
    crate::wine::record();
}

/// `device`'s answer for `feature`, whose own structure `T` is; `None` when
/// it has none.
fn answer<T: Default>(device: &ID3D12Device, feature: D3D12_FEATURE) -> Option<T> {
    let mut value = T::default();
    // SAFETY: every caller names the feature with its own structure.
    unsafe { device.CheckFeatureSupport(feature, (&raw mut value).cast(), size_of::<T>() as u32) }.ok()?;
    Some(value)
}

/// The least and the most lanes of a wave, as `device` reports them.
pub(super) fn lanes(device: &ID3D12Device) -> Option<(u32, u32)> {
    let waves: D3D12_FEATURE_DATA_D3D12_OPTIONS1 = answer(device, D3D12_FEATURE_D3D12_OPTIONS1)?;
    Some((waves.WaveLaneCountMin, waves.WaveLaneCountMax))
}

/// The name for a card without a shading rate per draw, in the settings and at
/// the list slot.
pub const NO_SHADING_RATE: &str = "shading-rate-unsupported";

/// Whether `device` takes a shading rate per draw (`RSSetShadingRate`, variable
/// rate shading tier 1): all the title's own passes ask for.
pub fn shades_at_rates(device: &ID3D12Device) -> bool {
    let options: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS6> = answer(device, D3D12_FEATURE_D3D12_OPTIONS6);
    options.is_some_and(|o| o.VariableShadingRateTier.0 >= D3D12_VARIABLE_SHADING_RATE_TIER_1.0)
}

/// What the title's programs and lists use and no device open checks, for a
/// report from a card this code was not made on: 1 yes, 0 no, `?` no answer.
fn uses(device: &ID3D12Device) -> String {
    let yes = |answer: Option<bool>| answer.map_or("?", |yes| if yes { "1" } else { "0" });
    let options: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS> = answer(device, D3D12_FEATURE_D3D12_OPTIONS);
    let options2: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS2> = answer(device, D3D12_FEATURE_D3D12_OPTIONS2);
    let options3: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS3> = answer(device, D3D12_FEATURE_D3D12_OPTIONS3);
    let options4: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS4> = answer(device, D3D12_FEATURE_D3D12_OPTIONS4);
    let options7: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS7> = answer(device, D3D12_FEATURE_D3D12_OPTIONS7);
    let options9: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS9> = answer(device, D3D12_FEATURE_D3D12_OPTIONS9);
    let options11: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS11> = answer(device, D3D12_FEATURE_D3D12_OPTIONS11);
    let options12: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS12> = answer(device, D3D12_FEATURE_D3D12_OPTIONS12);
    let options16: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS16> = answer(device, D3D12_FEATURE_D3D12_OPTIONS16);
    let options19: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS19> = answer(device, D3D12_FEATURE_D3D12_OPTIONS19);
    [
        ("binding_tier3", options.map(|o| o.ResourceBindingTier.0 >= D3D12_RESOURCE_BINDING_TIER_3.0)),
        ("typed_loads", options.map(|o| o.TypedUAVLoadAdditionalFormats.as_bool())),
        ("rov", options.map(|o| o.ROVsSupported.as_bool())),
        ("depth_bounds", options2.map(|o| o.DepthBoundsTestSupported.as_bool())),
        ("barycentrics", options3.map(|o| o.BarycentricsSupported.as_bool())),
        ("native16", options4.map(|o| o.Native16BitShaderOpsSupported.as_bool())),
        ("mesh", options7.map(|o| o.MeshShaderTier.0 >= D3D12_MESH_SHADER_TIER_1.0)),
        ("atomic64_typed", options9.map(|o| o.AtomicInt64OnTypedResourceSupported.as_bool())),
        ("atomic64_heap", options11.map(|o| o.AtomicInt64OnDescriptorHeapResourceSupported.as_bool())),
        ("barriers", options12.map(|o| o.EnhancedBarriersSupported.as_bool())),
        ("points_cut", options19.map(|o| o.PointSamplingAddressesNeverRoundUp.as_bool())),
        ("depth_bias", options16.map(|o| o.DynamicDepthBiasSupported.as_bool())),
    ]
    .map(|(name, answer)| format!("{name}:{}", yes(answer)))
    .join(",")
}

/// Whether `device` has atomics of 64 bits on typed views, which Intel's cards
/// before the Arc B series lack. No answer is a no.
#[cfg(feature = "intel")]
pub(super) fn long_atomics(device: &ID3D12Device) -> bool {
    let options9: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS9> = answer(device, D3D12_FEATURE_D3D12_OPTIONS9);
    options9.is_some_and(|o| o.AtomicInt64OnTypedResourceSupported.as_bool())
}

/// The tiers and heap sizes `device` answers, `?` for no answer: what differs
/// between the generations of one maker's cards, so that a report from one
/// shows which of them it was. `stencil_ref` is a pixel program's own stencil
/// reference; NVIDIA's cards are said to have none, and a title program that
/// wrote one would be refused at its pipeline. `background` is the driver
/// making pipelines again while the title runs (the "D3D Background Thread"s).
/// `heap` is the resource heap tier, 1 on an Arc A; `doubles` are none there.
#[cfg(any(feature = "nvidia", feature = "intel"))]
fn card(device: &ID3D12Device) -> String {
    let number = |answer: Option<u32>| answer.map_or_else(|| "?".to_owned(), |n| n.to_string());
    let options: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS> = answer(device, D3D12_FEATURE_D3D12_OPTIONS);
    let options5: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS5> = answer(device, D3D12_FEATURE_D3D12_OPTIONS5);
    let options6: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS6> = answer(device, D3D12_FEATURE_D3D12_OPTIONS6);
    let options16: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS16> = answer(device, D3D12_FEATURE_D3D12_OPTIONS16);
    let options19: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS19> = answer(device, D3D12_FEATURE_D3D12_OPTIONS19);
    let tight: Option<crate::heap::FeatureDataTightAlignment> = answer(device, crate::heap::FEATURE_TIGHT_ALIGNMENT);
    [
        ("stencil_ref", options.map(|o| u32::from(o.PSSpecifiedStencilRefSupported.as_bool()))),
        ("rt", options5.map(|o| o.RaytracingTier.0 as u32)),
        ("tiled", options.map(|o| o.TiledResourcesTier.0 as u32)),
        ("gpu_upload", options16.map(|o| u32::from(o.GPUUploadHeapSupported.as_bool()))),
        ("tight", tight.map(|t| t.support_tier as u32)),
        ("views", options19.map(|o| o.MaxViewDescriptorHeapSize)),
        ("samplers", options19.map(|o| o.MaxSamplerDescriptorHeapSize)),
        ("background", options6.map(|o| u32::from(o.BackgroundProcessingSupported.as_bool()))),
        #[cfg(feature = "intel")]
        ("heap", options.map(|o| o.ResourceHeapTier.0 as u32)),
        #[cfg(feature = "intel")]
        ("doubles", options.map(|o| u32::from(o.DoublePrecisionFloatShaderOps.as_bool()))),
    ]
    .map(|(name, answer)| format!("{name}:{}", number(answer)))
    .join(",")
}

/// The descriptor sizes `device` reports: views, samplers, RTV, DSV.
fn descriptors(device: &ID3D12Device) -> String {
    [0, 1, 2, 3]
        // SAFETY: a live device and the four heap types D3D12 defines.
        .map(|kind| unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE(kind)) }.to_string())
        .join("/")
}

/// What `device` takes for a tight buffer of a few widths, as
/// `width>size/alignment`: a buffer view of a chunk is placed by these answers
/// ([`crate::resource::buffer_view`]), and the makers' differ. `none` without
/// the tight tier, where D3D12 fixes both at 64 KiB.
fn tight_buffers(device: &ID3D12Device) -> String {
    let tier: Option<crate::heap::FeatureDataTightAlignment> = answer(device, crate::heap::FEATURE_TIGHT_ALIGNMENT);
    if tier.is_none_or(|t| t.support_tier < crate::heap::TIGHT_ALIGNMENT_TIER_1) {
        return "none".to_owned();
    }
    [0x40u64, 0x1230, 0x1_0000, 0x1_0010, 0x1_3000]
        .map(|width| {
            let desc = crate::resource::buffer::buffer_desc(width, crate::heap::RESOURCE_FLAG_USE_TIGHT_ALIGNMENT);
            // SAFETY: one initialised desc, read by value.
            let info = unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&desc)) };
            format!("{width:#x}>{:#x}/{}", info.SizeInBytes, info.Alignment)
        })
        .join(",")
}

/// Records what `device` reports and writes the line.
pub(super) fn device(device: &ID3D12Device) {
    let lanes = lanes(device).map_or_else(|| "unknown".to_owned(), |(least, most)| format!("{least}..{most}"));
    sink::add_start_fact("lanes", lanes);
    sink::add_start_fact("descriptors", descriptors(device));
    sink::add_start_fact("uses", uses(device));
    sink::add_start_fact("tight_buffers", tight_buffers(device));
    #[cfg(any(feature = "nvidia", feature = "intel"))]
    sink::add_start_fact("card", card(device));
    if crate::gpu_build::STAND_IN_TARGETS {
        sink::add_start_fact("formats_refused", crate::target_format::start_fact(device));
    }
    crate::wine::record();
    tracing::info!("start: {}", sink::start_facts());
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_packed_driver_version_is_read_as_windows_shows_it() {
        assert_eq!(super::version(32 << 48 | 21013 << 16 | 1000), "32.0.21013.1000");
    }

    #[test]
    fn a_device_without_the_tight_tier_has_no_tight_buffer_answers() {
        let device = crate::texture::gpu_detile::tests::warp_device();
        let tight = crate::device::DeviceInfo::from_device(&device).unwrap().heap_facts.tight_buffers;
        assert_eq!(super::tight_buffers(&device) == "none", !tight);
    }

    /// The structure of each question is the one Windows expects.
    #[cfg(any(feature = "nvidia", feature = "intel"))]
    #[test]
    fn the_card_facts_are_all_answered_on_warp() {
        let facts = super::card(&crate::texture::gpu_detile::tests::warp_device());
        let names: Vec<&str> = facts.split(',').map(|f| f.split(':').next().unwrap()).collect();
        let all = ["stencil_ref", "rt", "tiled", "gpu_upload", "tight", "views", "samplers", "background", "heap", "doubles"];
        assert_eq!(names, all[..if cfg!(feature = "intel") { 10 } else { 8 }]);
        assert!(!facts.contains('?'), "{facts}");
    }

    /// The same answer as the start line's, which every flavour asks for.
    #[cfg(feature = "intel")]
    #[test]
    fn the_atomics_an_older_intel_card_lacks_are_asked_as_the_start_line_asks() {
        let device = crate::texture::gpu_detile::tests::warp_device();
        let uses = super::uses(&device);
        assert_eq!(uses.contains("atomic64_typed:1"), super::long_atomics(&device), "{uses}");
    }
}
