//! The title's cable mesh program (`MSNC_VS_Cable`, power lines) is made
//! without conservative rasterization on RDNA 3 cards. AMD's Windows driver
//! hangs in the draws of the one G-buffer pipeline that asks for it: other
//! projects' device-removal reports from an RX 7900 XT end there, and with
//! this one flag off, their sessions that hung within minutes ran for hours.
//! Distant lines come out slightly thinner. Every other pipeline and card
//! keeps the title's state.
//!
//! The change is made in the decoded plan, before the pipeline is named: the
//! stored pipelines of the two states never mix, and the quad-mask and
//! mesh-limited variants follow. The finding is other projects' (`NOTICE`).

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF, D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON, D3D12_RASTERIZER_DESC, ID3D12Device,
};

use super::pipeline_probe::stage_name;
use crate::pipeline::{ShaderBytecode, ShaderStage};

/// [`stage_name`] of the cable mesh program's container.
const CABLE_MESH: u64 = 0xff1b_ddd6_2344_27e0;

/// Turns the title's conservative rasterization off for the cable mesh
/// program on an RDNA 3 card. The program and the card are read only for a
/// pipeline that asks for the state (a few hundred of the title's).
pub(super) fn settle(rasterizer: &mut D3D12_RASTERIZER_DESC, stages: &[ShaderBytecode<'_>], device: &ID3D12Device) {
    let mesh = |stage: &ShaderBytecode<'_>| matches!(stage.stage, ShaderStage::Mesh).then(|| stage_name(stage.bytes));
    if left_out(rasterizer, || stages.iter().find_map(mesh), || on_rdna3(device)) {
        rasterizer.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF;
    }
}

fn left_out(rasterizer: &D3D12_RASTERIZER_DESC, mesh: impl FnOnce() -> Option<u64>, rdna3: impl FnOnce() -> bool) -> bool {
    rasterizer.ConservativeRaster == D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON && mesh() == Some(CABLE_MESH) && rdna3()
}

/// Whether the title's device runs on an RDNA 3 card, asked once.
fn on_rdna3(device: &ID3D12Device) -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        let (vendor, id) = crate::pipeline::adapter_ids(device).unwrap_or_default();
        let answer = rdna3(vendor, id);
        tracing::info!("cable pipelines: conservative rasterization {}", if answer { "off (RDNA 3 driver hang)" } else { "as the title asks" });
        answer
    })
}

/// AMD's PCI device ids of the RDNA 3 generation: Navi 31, 32 and 33, and the
/// processors' graphics of the same generation (Phoenix, Hawk Point).
fn rdna3(vendor: u32, device: u32) -> bool {
    vendor == crate::gpu_build::AMD_VENDOR && matches!(device, 0x7440..=0x749F | 0x15BF | 0x15C8 | 0x1900 | 0x1901)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_cables_on_rdna_3_lose_the_state() {
        let on = D3D12_RASTERIZER_DESC { ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON, ..Default::default() };
        assert!(left_out(&on, || Some(CABLE_MESH), || true));
        assert!(!left_out(&on, || Some(CABLE_MESH), || false));
        assert!(!left_out(&on, || Some(CABLE_MESH ^ 1), || true));
        assert!(!left_out(&on, || None, || true));
        // A pipeline that does not ask for it reads neither program nor card.
        let off = D3D12_RASTERIZER_DESC::default();
        assert!(!left_out(&off, || unreachable!(), || unreachable!()));
    }

    #[test]
    fn the_generation_is_read_from_the_card() {
        for id in [0x744C, 0x7448, 0x747E, 0x7480, 0x15BF, 0x1900] {
            assert!(rdna3(0x1002, id), "{id:#x}");
        }
        // RX 6950 XT, RX 6600, RX 9070 XT, Strix Point; the id under another vendor.
        for id in [0x73A5, 0x73FF, 0x7550, 0x150E] {
            assert!(!rdna3(0x1002, id), "{id:#x}");
        }
        assert!(!rdna3(0x10DE, 0x744C));
    }
}
