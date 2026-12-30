//! One-mip deferred water application. Keep the original PSO for any
//! unproven descriptor. All UAV work, lane masks and history reads are
//! still issued by the original translated program.

use super::{audit, companion, direct::Mode};
use crate::pipeline::{BindingDigest, host::Stage};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use vint_shader::emit;
use windows::Win32::Graphics::Direct3D12::*;

const SOURCE: &str = "577248728544d74b143b0f81c4e2e4142ecbf93f3b0ed25185aecfa3e65d571b";
pub(super) const ROOT: &str = "16b985e48f0a2a196270b0897e0b9fc0ae94086cb570fd7eab45436d0a193321";
const TRANSLATION: &str = "2814f74f17219f78508f2fb39143e28c00b091ebd7731d1b7721200bb41bbec3";
// This companion is transient, outside the shader cache. Require the exact
// binary paired with the control in the offscreen comparison.
pub(super) const COMPANION: &str =
    "93625227a06a4f1390464cfba8565694c33fd45f3c868fc1dea5c6eba0fb96c5";
static NATIVE: AtomicU64 = AtomicU64::new(0);
static CONTROL: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

fn mode() -> Mode {
    if !cfg!(test) {
        return Mode::Off;
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| Mode::parse(&std::env::var("VINT_NATIVE_DEFERRED").unwrap_or_default()))
}
pub(crate) fn enabled() -> bool {
    mode() != Mode::Off
}

// Called once per newly staged texture view, never on an ordinary draw.
// Require an actual non-array 2D texture as well as the final SRV range.
pub(crate) fn single_level(
    desc: Option<&D3D12_SHADER_RESOURCE_VIEW_DESC>,
    resource: impl FnOnce() -> D3D12_RESOURCE_DESC,
) -> bool {
    let (first, count) = if let Some(d) = desc {
        if d.ViewDimension != D3D12_SRV_DIMENSION_TEXTURE2D {
            return false;
        }
        // SAFETY: discriminant selects Texture2D.
        let t = unsafe { d.Anonymous.Texture2D };
        if t.ResourceMinLODClamp != 0.0 || !matches!(t.MipLevels, 1 | u32::MAX) {
            return false;
        }
        (t.MostDetailedMip, t.MipLevels)
    } else {
        (0, u32::MAX)
    };
    let d = resource();
    let mips = u32::from(d.MipLevels);
    d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && d.DepthOrArraySize == 1
        && d.SampleDesc.Count == 1
        && first < mips
        && (count == 1 || first + 1 == mips)
}

pub(crate) fn variant(input: &[u8], host: &emit::HostShader) -> Option<Vec<u8>> {
    if blake3::hash(input).to_hex().as_str() != SOURCE
        || host.translation_digest().to_hex().as_str() != TRANSLATION
    {
        return None;
    }
    let mut trial = emit::with_deferred_level(|| emit::translate(input))?.ok()?;
    let code = std::mem::replace(&mut trial.dxil, host.dxil.clone());
    (trial == *host && blake3::hash(&code).to_hex().as_str() == COMPANION).then_some(code)
}

fn sampler(s: &D3D12_STATIC_SAMPLER_DESC) -> bool {
    s.ShaderRegister == 1
        && s.RegisterSpace == 0
        && s.ShaderVisibility == D3D12_SHADER_VISIBILITY_ALL
        && s.Filter == D3D12_FILTER_MIN_MAG_MIP_POINT
        && s.MipLODBias == 0.0
        && s.MinLOD == 0.0
        && s.MaxLOD == 12.0
        && s.MaxAnisotropy == 1
        && [s.AddressU, s.AddressV, s.AddressW] == [D3D12_TEXTURE_ADDRESS_MODE_CLAMP; 3]
}

// State::deferred_levels reads these exact three root arguments. Word 5
// of the first parameter carries the base used by every matched B load.
fn layout(user: Option<(u32, u32)>, srvs: &[(u8, u32)]) -> bool {
    user == Some((0, 8)) && srvs == [(emit::SLOT_TABLES, 1), (emit::SLOT_SHIFTS, 2)]
}

fn eligible(groups: [u32; 3], threads: bool, levels: Option<[bool; 3]>) -> bool {
    !threads && groups == [480, 270, 1] && levels == Some([true; 3])
}

pub(super) struct Pass {
    pso: ID3D12PipelineState,
    samples: AtomicU64,
}
impl Pass {
    pub(super) fn prepare(
        device: &ID3D12Device,
        root: &ID3D12RootSignature,
        signature: &[u8],
        stage: &Stage,
        input: &[u8],
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
    ) -> Option<Self> {
        if !enabled()
            || stage.shader.stage != "compute"
            || stage.quad
            || stage.translated().replaced
            || !layout(stage.user_data, &stage.root_srvs)
            || blake3::hash(signature).to_hex().as_str() != ROOT
            || !samplers.iter().any(sampler)
        {
            return None;
        }
        let bytes = variant(input, &stage.translated().host)?;
        let pso = companion(device, root, &bytes, "deferred level")?;
        if audit() {
            tracing::info!(shader=SOURCE, companion=%blake3::hash(&bytes), "native deferred level ready");
        }
        Some(Self {
            pso,
            samples: AtomicU64::new(0),
        })
    }
    pub(super) fn select(
        &self,
        groups: [u32; 3],
        threads: bool,
        proof: impl FnOnce() -> Option<[bool; 3]>,
    ) -> Option<&ID3D12PipelineState> {
        let levels = proof();
        let valid = eligible(groups, threads, levels);
        let selected = valid && mode().select();
        if !valid {
            &SKIPPED
        } else if selected {
            &NATIVE
        } else {
            &CONTROL
        }
        .fetch_add(1, Relaxed);
        if audit() && self.samples.fetch_add(1, Relaxed) < 16 {
            tracing::info!(
                ?groups,
                threads,
                ?levels,
                selected,
                "native deferred staged levels"
            );
        }
        selected.then_some(&self.pso)
    }
}

pub(super) fn report() {
    if enabled() {
        tracing::info!(
            native = NATIVE.load(Relaxed),
            control = CONTROL.load(Relaxed),
            fallback = SKIPPED.load(Relaxed),
            "native deferred level dispatches"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_requires_the_static_point_sampler_and_pinned_root_order() {
        let srvs = [(emit::SLOT_TABLES, 1), (emit::SLOT_SHIFTS, 2)];
        assert!(layout(Some((0, 8)), &srvs));
        assert!(!layout(None, &srvs));
        assert!(!layout(Some((0, 6)), &srvs));
        assert!(!layout(Some((0, 8)), &srvs[..1]));
        assert!(!layout(
            Some((0, 8)),
            &[(emit::SLOT_TABLES, 2), (emit::SLOT_SHIFTS, 1)]
        ));

        let point = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            MaxAnisotropy: 1,
            MaxLOD: 12.0,
            ShaderRegister: 1,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            ..Default::default()
        };
        assert!(sampler(&point));
        for changed in [
            D3D12_STATIC_SAMPLER_DESC {
                ShaderRegister: 0,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                RegisterSpace: 1,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                AddressV: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                MipLODBias: 0.5,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                MaxAnisotropy: 2,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                MinLOD: 1.0,
                ..point
            },
            D3D12_STATIC_SAMPLER_DESC {
                MaxLOD: 0.0,
                ..point
            },
        ] {
            assert!(!sampler(&changed));
        }
    }

    #[test]
    fn deferred_requires_all_three_levels_and_the_original_grid() {
        let grid = [480, 270, 1];
        let one = Some([true; 3]);
        assert!(eligible(grid, false, one));
        assert!(!eligible(grid, true, one));
        assert!(!eligible([240, 135, 1], false, one));
        assert!(!eligible(grid, false, None));
        for i in 0..3 {
            let mut flags = [true; 3];
            flags[i] = false;
            assert!(!eligible(grid, false, Some(flags)));
        }
    }

    #[test]
    fn deferred_srv_exposes_one_2d_level_without_min_lod() {
        let mut texture = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            MipLevels: 1,
            DepthOrArraySize: 1,
            ..Default::default()
        };
        texture.SampleDesc.Count = 1;
        assert!(single_level(None, || texture));
        texture.MipLevels = 3;
        assert!(!single_level(None, || texture));
        for (first, n, min, ok) in [
            (0, 1, 0.0, true),
            (1, 1, 0.0, true),
            (3, 1, 0.0, false),
            (0, 0, 0.0, false),
            (1, 1, 0.125, false),
            (1, 1, f32::NAN, false),
            (1, 2, 0.0, false),
            (1, u32::MAX, 0.0, false),
            (2, u32::MAX, 0.0, true),
            (u32::MAX, u32::MAX, 0.0, false),
        ] {
            let mut d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            d.Anonymous.Texture2D = D3D12_TEX2D_SRV {
                MostDetailedMip: first,
                MipLevels: n,
                ResourceMinLODClamp: min,
                PlaneSlice: 0,
            };
            assert_eq!(single_level(Some(&d), || texture), ok);
            let mut array = texture;
            array.DepthOrArraySize = 2;
            assert!(!single_level(Some(&d), || array));
            let mut ms = texture;
            ms.SampleDesc.Count = 4;
            assert!(!single_level(Some(&d), || ms));
            let mut volume = texture;
            volume.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE3D;
            assert!(!single_level(Some(&d), || volume));
            d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
            assert!(!single_level(Some(&d), || texture));
        }
    }
}
