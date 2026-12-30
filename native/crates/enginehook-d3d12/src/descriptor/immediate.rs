//! The immediate sampler range of the shader-visible sampler heap: the
//! samplers translated programs build as literals, written once per distinct
//! description at `IMMEDIATE_SAMPLER_BASE + slot`, above the title's own
//! descriptors (`console/device/native.rs` sizes the native heap to hold both;
//! the title's handles and table words are unchanged).
//!
//! The PC bindless form of a program's own samplers: the translated stage
//! names the heap index as a constant, so a draw binds nothing for them. The
//! writes happen at the pipeline create that booked a new slot and at the heap
//! create (slots booked before the heap existed), never per draw. A slot is
//! written before any pipeline naming it is returned, and never rewritten
//! (one description per slot for the process), so no GPU work can read it
//! while it changes.

use std::sync::{Mutex, PoisonError};

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_SAMPLER_DESC, ID3D12Device};

use self::slots::{IMMEDIATE_SAMPLER_BASE, ImmediateSampler};

pub(crate) mod slots;

counters! {
    pub IMMEDIATE_WRITTEN = "descriptor/immediate-sampler-written";
}

/// The desktop sampler of one immediate description, already in D3D12's
/// numbers, on a device
/// that does (`aniso_point_mip`) or does not take the anisotropic point-mip
/// filter: the same desc, or the table's named refusal.
pub(crate) fn sampler_desc(s: &ImmediateSampler, aniso_point_mip: bool) -> Result<D3D12_SAMPLER_DESC, &'static str> {
    let filter = enginehook_contract::sampler::HostFilter {
        word: enginehook_contract::sampler::device_filter(s.filter, aniso_point_mip)?,
        // The description already has the base-level LODs.
        base_level_only: false,
    };
    let border = match s.border {
        0 => [0.0; 4],
        1 => [0.0, 0.0, 0.0, 1.0],
        _ => [1.0; 4],
    };
    Ok(super::sampler::native(
        filter,
        s.address,
        s.mip_lod_bias,
        s.max_anisotropy,
        s.comparison,
        border,
        (s.min_lod, s.max_lod),
    ))
}

/// Serialises [`sync`]: a caller whose slot another thread took from the
/// booked list returns only once that thread has written it.
static WRITING: Mutex<()> = Mutex::new(());

/// Writes every slot booked since the last call into the visible sampler
/// heap. Nothing to do (two uncontended locks, an empty list) on almost every
/// call; slots stay booked until the heap exists. Nothing pins pipeline
/// creates to one thread, so the take and the writes are one critical
/// section: no caller returns its pipeline while another thread still holds
/// its slot unwritten.
pub fn sync() {
    let Some((range, heap)) = super::heaps::visible_sampler() else {
        return;
    };
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let pending = slots::take_pending();
    if pending.is_empty() {
        return;
    }
    // SAFETY: a live heap; its device is the one the title's device wraps.
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: as above; `device` receives an owned reference.
    let got = unsafe { heap.GetDevice(&mut device) };
    let (Ok(()), Some(device)) = (got, device) else {
        enginehook_contract::refusal::stop_with(
            "descriptor/immediate",
            enginehook_contract::refusal::Refusal::new("immediate-sampler-device"),
            &[],
        )
    };
    let device = &device;
    let point_mip = super::sampler::aniso_point_mip(device);
    for (slot, s) in pending {
        let at = range.cpu_start + (IMMEDIATE_SAMPLER_BASE + slot) as usize * range.increment as usize;
        let desc = sampler_desc(&s, point_mip).unwrap_or_else(|name| {
            enginehook_contract::refusal::stop_with(
                "descriptor/immediate",
                enginehook_contract::refusal::Refusal::new(name),
                &[("slot", enginehook_contract::refusal::Value::U(u64::from(slot)))],
            )
        });
        // SAFETY: a live device; `at` lies inside the native heap, which
        // `native.rs` creates with `IMMEDIATE_SAMPLER_BASE +
        // IMMEDIATE_SAMPLER_SLOTS` descriptors.
        unsafe { device.CreateSampler(&desc, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at }) };
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_sampler(at, &desc);
        count!(IMMEDIATE_WRITTEN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_immediate_sampler_becomes_the_desktop_desc() {
        let s = ImmediateSampler {
            filter: 0x55,
            address: [1, 5, 3],
            mip_lod_bias: -2.0,
            max_anisotropy: 8,
            comparison: 4,
            border: 2,
            min_lod: 0.0,
            max_lod: 4095.0 / 256.0,
        };
        let d = sampler_desc(&s, true).unwrap();
        assert_eq!(d.Filter.0, 0x55);
        assert_eq!((d.AddressU.0, d.AddressV.0, d.AddressW.0), (1, 5, 3));
        assert_eq!((d.MipLODBias, d.MaxAnisotropy, d.ComparisonFunc.0), (-2.0, 8, 4));
        assert_eq!(d.BorderColor, [1.0; 4]);
        assert_eq!(d.MaxLOD, 4095.0 / 256.0);
        // Anisotropic with a point mip: the filter itself, or the named
        // refusal on a device without OPTIONS19 (never a linear mip).
        let point_mip = ImmediateSampler { filter: 0x54, ..s };
        assert_eq!(sampler_desc(&point_mip, true).unwrap().Filter.0, 0x54);
        assert_eq!(sampler_desc(&point_mip, false), Err(enginehook_contract::sampler::ANISO_MIP_POINT_UNSUPPORTED));
    }
}
