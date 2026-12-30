//! Evidence for candidate compute passes. No replacement is selected by a
//! short shader name or a matching dispatch extent.
//!
//! The hybrid renderer is retired. Its environment switches are confined
//! to isolated replay tests, including in builds with the bench feature.
//! Runtime profiles still use some of the same passes independently.
#[cfg(all(test, windows))]
mod blur_replay;
#[cfg(all(test, windows))]
mod checker_replay;
pub(crate) mod compact;
pub(crate) mod deferred;
#[cfg(all(test, windows))]
mod deferred_replay;
mod direct;
#[cfg(all(test, windows))]
mod disocclusion_replay;
#[cfg(all(test, windows))]
pub(crate) use direct::check_direct;
#[cfg(all(test, windows))]
mod gather_replay;
pub(crate) mod light_records;
mod lighting;
#[cfg(all(test, windows))]
mod luminance_replay;
#[cfg(all(test, windows))]
mod march_replay;
#[cfg(all(test, windows))]
mod masks_replay;
#[cfg(feature = "bench")]
pub(crate) mod material_audit;
#[cfg(all(test, windows))]
mod material_replay;
pub(crate) mod mesh_constants;
#[cfg(all(test, windows))]
mod mesh_replay;
#[cfg(all(test, windows, feature = "bench"))]
mod products_replay;
#[cfg(all(test, windows))]
mod radiance_replay;
#[cfg(all(test, windows))]
mod reconstruction_replay;
pub(crate) mod resolved;
#[cfg(all(test, windows))]
mod temporal_replay;
#[cfg(all(test, windows))]
pub(crate) use lighting::check_pair;
#[cfg(all(test, windows))]
mod probes;
#[cfg(all(test, windows))]
pub(crate) use probes::compare_placement;
#[cfg(all(test, windows))]
mod replay;

use crate::pipeline::host::Stage;
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use windows::Win32::Graphics::Direct3D12::*;

const DEPTH_SHADER: &str = "5c6224a6bc3a4066c241a86ea47e5d2a666792fef8228b50552e8b319b22f356";

const DEPTH_ROOT: &str = "f6134c52305907850cc6ce45b26f0895889b7ab6932618b470a45c4c7a619ca2";
const DEPTH_DXIL: &str = "d5dec7d51b45535833a3e5e55a31d9cae159d2b9d78cdcfa01ed17c61e4fc78b";
const DEPTH_TILE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/depth_tile.dxil"));

/// Pipeline bind attempts for the targeted programs. A rejected command,
/// replaced shader or unchanged expression is not evidence of a speedup.
#[inline]
pub(crate) fn record_v8(p: &crate::pipeline::host::HostPipeline) {
    use crate::runtime_v8 as v8;
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| v8::geometry() || v8::local() || v8::classified() || v8::materials()
        || v8::spatial() || v8::glass() || v8::checker()) || !crate::play_profile::active() {
        return;
    }
    for stage in &p.stages {
        let count = match stage.shader.hash.as_str() {
            "6697dff15287e544" if v8::local() => &v8::LOCAL_HITS,
            "776d835da5ffa646" if v8::classified() => &v8::CLASSIFIED_HITS,
            "48e74d16cbfa45e3" if v8::materials() => &v8::MATERIALS_HITS,
            "ff6fdf23ce0b9048" if v8::spatial() => &v8::SPATIAL_HITS,
            "34992f2b65a789a5" if v8::glass() => &v8::GLASS_HITS,
            "5cf00dc39042edaf" if v8::checker() => &v8::CHECKER_HITS,
            "adc5c689b0552cc2" | "64ea0f3428db6a24" | "89a622617919c92a" |
            "6539386abadf88c7" | "3a087a87f2a2ad3c" | "89069e131eabee03" |
            "8f690b0f5dbbce02" | "271a87c54ac648a5" | "db875f50a166bd91" |
            "0a2ea81ca59d6510" | "19acd330dacc8f32" if v8::geometry() => &v8::GEOMETRY_HITS,
            _ => continue,
        };
        count.fetch_add(1, Relaxed);
        // Count each outdoor draw once even when both stages match.
        break;
    }
}

pub(crate) fn audit() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_AUDIT").is_some_and(|s| s == "1"))
}

fn tiles() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_DEPTH_TILES").is_some_and(|s| s == "1"))
}

/// One optional companion PSO, tied to the lifetime of the original. This
/// kernel has exactly the original argument and resource interface. It does
/// not replace a sequence or redirect the title's history or intermediates.
pub(crate) struct Candidate(Kind, Option<compact::Pass>);

enum Kind {
    Depth(Depth),
    Lighting(lighting::Pass),
    Resolve(lighting::Resolve),
    Spatial(ID3D12PipelineState),
    Direct(direct::Pass),
    Deferred(deferred::Pass),
}

struct Depth {
    pso: Option<ID3D12PipelineState>,
    samples: AtomicU64,
}

fn verified(source: &str, root: &str, code: &str, stage: &[vint_shader::emit::UserData]) -> bool {
    source == DEPTH_SHADER
        && root == DEPTH_ROOT
        && code == DEPTH_DXIL
        && matches!(
            stage,
            [vint_shader::emit::UserData {
                index: 5,
                slot: 1,
                root: vint_shader::RootType::Table,
                dword: 0
            }]
        )
}

fn eligible(groups: [u32; 3], threads: bool, pair: [Option<u32>; 2]) -> bool {
    !threads
        && groups == [240, 135, 1]
        && matches!(pair, [Some(src), Some(dst)] if src != dst && src < 999_999 && dst < 999_999)
}

static USED: AtomicU64 = AtomicU64::new(0);
static ORIGINAL: AtomicU64 = AtomicU64::new(0);

/// Observe how the title consumes its classified tile lists. A dispatch
/// signature describes the argument buffer, never the number of active tiles.
#[cfg(feature = "bench")]
pub(crate) fn audit_indirect(
    shader: &str,
    shape: [u32; 3],
    base: Option<(u32, u32)>,
    bound: Option<crate::indirect::Bound>,
    view: impl Fn(u32) -> Option<u32>,
) {
    static SAMPLES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let index = match shader {
        "982f3cccd5c04294" => 0,
        "87df99711607dd60" => 1,
        "915ed81ea580a276" => 2,
        _ => return,
    };
    if SAMPLES[index].fetch_add(1, Relaxed) < 8 {
        let primary = [1, 3, 9, 10, 17, 19, 25].map(view);
        tracing::info!(
            shader,
            ?shape,
            ?base,
            ?bound,
            ?primary,
            "native classified arguments"
        );
    }
}

pub(crate) fn companion(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    dxil: &[u8],
    shader: &str,
) -> Option<ID3D12PipelineState> {
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: as for the control PSO, the descriptor borrows the root for this call.
        pRootSignature: unsafe { std::mem::transmute_copy(root) },
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: dxil.as_ptr().cast(),
            BytecodeLength: dxil.len(),
        },
        ..Default::default()
    };
    // SAFETY: the DXIL and borrowed signature outlive this synchronous call.
    match unsafe { device.CreateComputePipelineState(&desc) } {
        Ok(pso) => Some(pso),
        Err(error) => {
            tracing::warn!(shader,%error,"native compute companion unavailable, retaining original PSO");
            None
        }
    }
}

impl Candidate {
    pub(crate) fn prepare(
        device: &ID3D12Device,
        root: &ID3D12RootSignature,
        signature: &[u8],
        stage: &Stage,
        container: &[u8],
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
    ) -> Option<Box<Self>> {
        let id = stage.shader.hash.as_str();
        if let Some(program) = direct::candidate(id) {
            let pass = direct::Pass::prepare(program, device, root, signature, stage, container)?;
            let compact = if pass.enabled() {
                compact::Pass::prepare(device, stage, samplers)
            } else {
                None
            };
            return Some(Box::new(Self(Kind::Direct(pass), compact)));
        }
        match id {
            "34992f2b65a789a5" | "71883e40620a567a" => {
                let pass = lighting::Resolve::prepare(device, root, stage, container)?;
                return Some(Box::new(Self(Kind::Resolve(pass), None)));
            }
            "ff6fdf23ce0b9048" if crate::runtime_v6::opaque() || crate::runtime_v7::opaque() => {
                let pso = lighting::ray_pso(device, root, stage, container)?;
                return Some(Box::new(Self(Kind::Spatial(pso), None)));
            }
            "577248728544d74b" => {
                let pass =
                    deferred::Pass::prepare(device, root, signature, stage, container, samplers)?;
                return Some(Box::new(Self(Kind::Deferred(pass), None)));
            }
            "5c6224a6bc3a4066" if tiles() || audit() => {}
            "39f0e9aeb156a61c" | "2dc364df5d3278b8" | "940c2635dc1312f4" => {
                let pass = lighting::Pass::prepare(device, root, signature, stage, container)?;
                let compact = if pass.handwritten() {
                    compact::Pass::prepare(device, stage, samplers)
                } else {
                    None
                };
                return Some(Box::new(Self(Kind::Lighting(pass), compact)));
            }
            _ => return None,
        }
        let t = stage.translated();
        let source = blake3::hash(container).to_hex();
        let sig = blake3::hash(signature).to_hex();
        let code = blake3::hash(&t.host.dxil).to_hex();
        let proven = !t.replaced && verified(&source, &sig, &code, &t.host.user_data);
        if audit() || !proven {
            tracing::info!(shader=%source, root=%sig, dxil=%code, ?proven, words=?t.host.user_data,
                "native pass candidate");
        }
        let pso = if proven && tiles() {
            companion(device, root, DEPTH_TILE, &stage.shader.hash)
        } else {
            None
        };
        if pso.is_none() && !audit() {
            return None;
        }
        Some(Box::new(Self(
            Kind::Depth(Depth {
                pso,
                samples: AtomicU64::new(0),
            }),
            None,
        )))
    }

    pub(crate) fn compact(&self) -> Option<&compact::Pass> {
        self.1.as_ref()
    }

    pub(crate) fn gather(&self, base: (u32, u32)) -> Option<lighting::Gather<'_>> {
        match &self.0 {
            Kind::Lighting(pass) => pass.gather(base),
            Kind::Resolve(batch) => lighting::Gather::resolve(batch, base),
            Kind::Depth(_) | Kind::Spatial(_) | Kind::Direct(_) | Kind::Deferred(_) => None,
        }
    }

    #[cfg(feature = "bench")]
    pub(crate) fn direct_lighting(&self) -> bool {
        matches!(self.0, Kind::Direct(_) | Kind::Deferred(_))
    }

    #[cfg(feature = "bench")]
    pub(crate) fn wave_blur(&self, selected: Option<&ID3D12PipelineState>) -> bool {
        matches!(&self.0, Kind::Direct(pass) if pass.wave_blur(selected))
    }

    /// Called for a single unsplit dispatch after the regular bind. The
    /// shader consumes the same GPU-written record, group base and tile list.
    pub(crate) fn classified(
        &self,
        shape: [u32; 3],
        base: Option<(u32, u32)>,
        bound: Option<crate::indirect::Bound>,
        word: impl Fn(u32) -> Option<u32>,
    ) -> Option<&ID3D12PipelineState> {
        if let Kind::Spatial(pso) = &self.0 {
            if shape == [1, 12, 0] && matches!(bound, Some(crate::indirect::Bound::Screen)) {
                if crate::runtime_v7::opaque() {
                    crate::runtime_v7::OPAQUE_HITS.fetch_add(1, Relaxed);
                } else {
                    crate::runtime_v6::OPAQUE_HITS.fetch_add(1, Relaxed);
                }
                return Some(pso);
            }
            return None;
        }
        let Kind::Direct(pass) = &self.0 else {
            return None;
        };
        pass.select(direct::Invocation::Indirect { shape, base, bound }, word)
    }

    /// Called only on direct commands after the regular bind has resolved
    /// the current descriptors and reconciled all scratch chunks.
    pub(crate) fn select(
        &self,
        shader: &str,
        list: u64,
        groups: [u32; 3],
        threads: bool,
        word: impl Fn(u32) -> Option<u32>,
        levels: impl FnOnce() -> Option<[bool; 3]>,
    ) -> Option<&ID3D12PipelineState> {
        let depth = match &self.0 {
            Kind::Lighting(pass) => return pass.direct(groups, threads),
            Kind::Resolve(_) | Kind::Spatial(_) => return None,
            Kind::Deferred(pass) => return pass.select(groups, threads, levels),
            Kind::Direct(pass) => {
                return pass.select(direct::Invocation::Direct { groups, threads }, word);
            }
            Kind::Depth(depth) => depth,
        };
        let pair = [word(0), word(1)];
        let selected = depth
            .pso
            .as_ref()
            .filter(|_| eligible(groups, threads, pair));
        if selected.is_some() { &USED } else { &ORIGINAL }.fetch_add(1, Relaxed);
        // These are resolved heap indices, not stable resource identities.
        if audit() && depth.samples.fetch_add(1, Relaxed) < 64 {
            tracing::info!(
                shader,
                frame = crate::frame::current(),
                list,
                ?groups,
                threads,
                ?pair,
                native = selected.is_some(),
                "native direct dispatch"
            );
        }
        selected
    }
}

pub(crate) fn report() {
    lighting::report();
    direct::report();
    deferred::report();
    #[cfg(feature = "bench")]
    material_audit::report();
    light_records::report();
    mesh_constants::report();
    resolved::report();
    compact::report();
    if tiles() || audit() {
        tracing::info!(
            native = USED.load(Relaxed),
            original = ORIGINAL.load(Relaxed),
            "native depth tile direct dispatches"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vint_shader::{RootType, emit::UserData};
    #[test]
    fn depth_tile_requires_verified_program_and_direct_grid() {
        let mut binding = [UserData {
            index: 5,
            slot: 1,
            root: RootType::Table,
            dword: 0,
        }];
        assert!(verified(DEPTH_SHADER, DEPTH_ROOT, DEPTH_DXIL, &binding));
        assert!(!verified(
            &DEPTH_SHADER[..16],
            DEPTH_ROOT,
            DEPTH_DXIL,
            &binding
        ));
        assert!(!verified(DEPTH_SHADER, "other", DEPTH_DXIL, &binding));
        assert!(!verified(DEPTH_SHADER, DEPTH_ROOT, "other", &binding));
        binding[0].slot = 0;
        assert!(!verified(DEPTH_SHADER, DEPTH_ROOT, DEPTH_DXIL, &binding));
        let valid = [Some(2), Some(4)];
        assert!(eligible([240, 135, 1], false, valid));
        assert!(!eligible([240, 135, 1], true, valid));
        for shape in [[0, 135, 1], [240, 135, 2], [120, 68, 1], [65536, 1, 1]] {
            assert!(!eligible(shape, false, valid));
        }
        for invalid in [
            [None, Some(4)],
            [Some(2), None],
            [Some(2), Some(2)],
            [Some(999_999), Some(2)],
            [Some(0x8000_0000), Some(3)],
        ] {
            assert!(!eligible([240, 135, 1], false, invalid));
        }
    }
}
