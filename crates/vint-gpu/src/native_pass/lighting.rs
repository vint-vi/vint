//! Exact compute companions for the 4K indoor path. Only code and submission
//! change. All resource preparation, UAV side effects and history belong to
//! the original pass. No assumptions about adjacency or resource identities.
use super::*;
use crate::indirect::GatherBatch;
use vint_shader::emit::{self, LightingKernel};

const PROBE: &str = "39f0e9aeb156a61c22b50533c2ddd2dc3267b1a7a5f9c307e94b5d6bcb799c43";
const SHARED_PROBE: &str = "ed51ba133a6a43d4b71832b1c3b4e5d2830a0f98adf618026d57c0f89a7b2d43";
const PROMOTED_ROOT: &str = "7e20c36c49a7d263d17845d5b3b992b3ae7bb5dde6e682abce5b3424a677cb41";
const GATHER_ROOT: &str = "4ab235d87a27eb6e7ebacad56fec6b013d5fb6069478452946b6c896bc01827f";

struct Program {
    source: &'static str,
    root: &'static str,
    original: &'static str,
    companion: &'static str,
    placed: Option<&'static str>,
    kernel: LightingKernel,
    counter: usize,
}

// The launcher lighting trial promotes additional probe table words.
// These two signatures and shaders must never be mixed.
const PROGRAMS: &[Program] = &[
    Program {
        source: PROBE,
        root: "0680a45c6e3ba05dc5a755e52ca43d97fbb9ae974f57927a27a8b065026cafa5",
        original: "9daa585716dcf65d705f324516bfcc39e8fc6dab43558cc600f6cc07dcaef2e3",
        companion: "58ec3e9b1cdad740614888467415548b1cbf5554f1840f6c0295d8d552caed48",
        kernel: LightingKernel::Probe,
        placed: Some("aeb509e4ce115153a38509d24a927d459a9675b86cc163c2d44f3d9808edb62d"),
        counter: 0,
    },
    Program {
        source: PROBE,
        root: PROMOTED_ROOT,
        original: "5429b5caa00920845b9ff45d8a0129a7ece26a7915967764de949ca36606f9c5",
        companion: "0d886d03ffe96737e43157fcf5823bc0d40e141d1bb0ae4a29405474a0320e08",
        kernel: LightingKernel::Probe,
        placed: Some("4183489a7ae915a89954be75adc53a88233d4329a1061934a871798be07a8cfd"),
        counter: 0,
    },
    Program {
        source: "2dc364df5d3278b8be3e83a0fbf479c65fec1ad08ac12c3e69f20d0ad40d398a",
        root: GATHER_ROOT,
        original: "50cc28bf69d18fb8648abb12d88505d41ce89c893ca7318e1e5434f0666d7fc3",
        companion: "644049e15ecd9e818c3650e0be42f285fde42e87ac4fbbfacb3336001f988536",
        kernel: LightingKernel::Gather,
        placed: None,
        counter: 1,
    },
    Program {
        source: "940c2635dc1312f4cbee9478dd7646069ffa4bdc9cd8bcc904d2e54d97565cc1",
        root: GATHER_ROOT,
        original: "6ddb6de32b49efa536d465c16e8fbf482ac53bcf44b00febc90b774a7e72b77c",
        companion: "eb992936ef0e4c062a1fb341ae2c52ca53899f9d9e81029df4acb0a94923927d",
        kernel: LightingKernel::Gather,
        placed: None,
        counter: 2,
    },
];

impl Program {
    fn supports(&self, original: &str, route: Route) -> bool {
        // The wider lighting trial already generates our specialised gather.
        // Only the handwritten path can replace that exact bytecode. The
        // shared-coordinate probe is likewise eligible only for placement.
        original == self.original
            || (route.handwritten()
                && self.kernel == LightingKernel::Gather
                && original == self.companion)
            || (route == Route::Placed
                && self.source == PROBE
                && self.root == PROMOTED_ROOT
                && original == SHARED_PROBE)
    }
}

fn verified(
    source: &str,
    root: &str,
    original: &str,
    replaced: bool,
    route: Route,
) -> Option<&'static Program> {
    PROGRAMS
        .iter()
        .find(|p| !replaced && source == p.source && root == p.root && p.supports(original, route))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Route {
    Original,
    Both,
    Shader,
    Batch,
    Handwritten,
    Prefetch,
    PrefetchBatch,
    SharedDepth,
    Placed,
    #[cfg(feature = "bench")]
    Cycle,
}

impl Route {
    fn parse(value: &str) -> Self {
        match value {
            "1" => Self::Both,
            "2" => Self::Shader,
            "3" => Self::Batch,
            "5" => Self::Handwritten,
            "6" => Self::Prefetch,
            #[cfg(feature = "bench")]
            "4" => Self::Cycle,
            _ => Self::Original,
        }
    }

    fn shader(self) -> bool {
        !matches!(self, Self::Batch | Self::Original)
    }

    fn batch(self) -> bool {
        !matches!(
            self,
            Self::Shader | Self::Handwritten | Self::Prefetch | Self::Placed | Self::Original
        )
    }

    fn handwritten(self) -> bool {
        matches!(
            self,
            Self::Handwritten | Self::Prefetch | Self::PrefetchBatch | Self::SharedDepth
        )
    }

    fn compact_gather(self, kernel: LightingKernel, base: (u32, u32)) -> bool {
        self.handwritten() && !self.batch() && kernel == LightingKernel::Gather && base == (0, 6)
    }

    #[cfg(feature = "bench")]
    fn at(self, frame: u64) -> Self {
        use Route::*;
        // Reverse each four-frame block to balance drift through the walk.
        // The two variants may straddle a frame boundary. The reader
        // excludes those pairs instead of assigning them to either route.
        if self == Cycle {
            [Original, Shader, Batch, Both, Both, Batch, Shader, Original][(frame % 8) as usize]
        } else {
            self
        }
    }
}

fn probe_route(amd: bool, placement: bool, lighting: bool) -> Route {
    if amd && placement {
        Route::Placed
    } else if lighting {
        Route::Shader
    } else {
        Route::Original
    }
}

fn route(kernel: LightingKernel) -> Route {
    static PROBES: OnceLock<Route> = OnceLock::new();
    static GATHER: OnceLock<Route> = OnceLock::new();
    match kernel {
        LightingKernel::Probe => *PROBES.get_or_init(|| {
            let placement = std::env::var_os("VINT_NATIVE_PLACEMENT");
            let lighting = std::env::var_os("VINT_NATIVE_LIGHTING");
            let automatic = placement.is_none()
                && lighting.is_none()
                && (crate::runtime_v5::lighting() || crate::runtime_v7::probes() || crate::runtime_v6::probes());
            probe_route(
                emit::host_is_amd_vendor(),
                automatic || placement.is_some_and(|s| s == "1"),
                automatic || lighting.is_some_and(|s| s == "1"),
            )
        }),
        LightingKernel::Gather => {
            *GATHER.get_or_init(|| match std::env::var("VINT_NATIVE_GATHER") {
                Ok(s) => Route::parse(&s),
                Err(std::env::VarError::NotPresent) if crate::runtime_v7::gathers() => Route::SharedDepth,
                Err(std::env::VarError::NotPresent) if crate::runtime_v6::gathers() => {
                    Route::PrefetchBatch
                }
                Err(std::env::VarError::NotPresent) if crate::runtime_v5::lighting() => {
                    Route::Prefetch
                }
                Err(_) => Route::Original,
            })
        }
    }
}

static RECORDED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn report() {
    let gather = route(LightingKernel::Gather);
    if route(LightingKernel::Probe) != Route::Original || gather != Route::Original || audit() {
        tracing::info!(
            probes = RECORDED[0].load(Relaxed),
            gather_0 = RECORDED[1].load(Relaxed),
            gather_1 = RECORDED[2].load(Relaxed),
            ?gather,
            probe_mode = ?route(LightingKernel::Probe),
            "native lighting recorded dispatches (one per logical gather)"
        );
    }
}

pub(super) struct Pass {
    pso: Option<ID3D12PipelineState>,
    base: (u32, u32),
    route: Route,
    program: &'static Program,
    batch: Option<GatherBatch>,
}

pub(super) fn prefetch_gather() -> bool {
    route(LightingKernel::Gather) == Route::Prefetch
}

fn handwritten(program: &Program, words: &[emit::UserData], route: Route) -> Option<&'static [u8]> {
    use vint_shader::RootType;
    if program.kernel != LightingKernel::Gather || words.len() != 3 {
        return None;
    }
    for (index, slot) in [(4, 0), (5, 1)] {
        if !words.iter().any(|w| {
            w.root == RootType::Table && w.slot == slot && w.dword == 0 && w.index == index
        }) {
            return None;
        }
    }
    if !words.iter().any(|w| {
        w.root == RootType::Other(emit::USER_GROUP_BASE)
            && w.index == 6
            && w.slot == 0
            && w.dword == 0
    }) {
        return None;
    }
    match (program.counter, route) {
        (1, Route::SharedDepth) => Some(include_bytes!(concat!(env!("OUT_DIR"), "/shared_gather0.dxil"))),
        (2, Route::SharedDepth) => Some(include_bytes!(concat!(env!("OUT_DIR"), "/shared_gather1.dxil"))),
        (1, Route::Handwritten) => Some(include_bytes!(concat!(env!("OUT_DIR"), "/gather0.dxil"))),
        (2, Route::Handwritten) => Some(include_bytes!(concat!(env!("OUT_DIR"), "/gather1.dxil"))),
        (1, Route::Prefetch | Route::PrefetchBatch) => Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/prefetch_gather0.dxil"
        ))),
        (2, Route::Prefetch | Route::PrefetchBatch) => Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/prefetch_gather1.dxil"
        ))),
        _ => None,
    }
}

fn probe_grid(groups: [u32; 3], threads: bool) -> bool {
    !threads && groups == [8160, 1, 1]
}

// The direct companion removes USER_GROUP_BASE (zero in the unsplit
// direct branch of draw::dispatch). It retains the original group ID
// and viewport reads, so a smaller 1-D dispatch needs no rescaling.
fn probe_dispatch(groups: [u32; 3], threads: bool, v5: bool) -> bool {
    probe_grid(groups, threads) || (v5 && !threads && matches!(groups, [1..=8159, 1, 1]))
}

// The two temporal resolves already split into eight ordered indirect
// records. Batch the base and dispatch together, retaining their own
// PSO and root. SpatialFilter is screen-bounded and never needs a split.
fn resolve_base(
    id: &str,
    replaced: bool,
    user: (u32, u32),
    words: &[emit::UserData],
) -> Option<(u32, u32)> {
    if replaced || !matches!(id, "34992f2b65a789a5" | "71883e40620a567a") {
        return None;
    }
    let mut bases = words
        .iter()
        .filter(|w| w.root == vint_shader::RootType::Other(emit::USER_GROUP_BASE));
    let base = bases.next()?;
    (bases.next().is_none() && base.index < user.1 && base.slot == 0 && base.dword == 0)
        .then_some((user.0, base.index))
}

pub(super) fn ray_pso(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    stage: &Stage,
    input: &[u8],
) -> Option<ID3D12PipelineState> {
    let t = stage.translated();
    let id = stage.shader.hash.as_str();
    if t.replaced || &blake3::hash(input).to_hex().as_str()[..16] != id {
        return None;
    }
    let addresses = ray_enabled(id, crate::runtime_v7::opaque(), crate::runtime_v7::glass())
        || (id == "ff6fdf23ce0b9048" && crate::runtime_v7::opaque());
    let history = crate::runtime_v7::resolve() && matches!(id, "34992f2b65a789a5" | "71883e40620a567a");
    if (addresses || history)
        && let Some(dxil) = t.host.lighting_v7(input, false, addresses, history)
        && let Some(pso) = companion(device, root, &dxil, id)
    {
        return Some(pso);
    }
    let dxil = t.host.ray_companion(input)?;
    companion(device, root, &dxil, id)
}

pub(super) struct Resolve {
    base: (u32, u32),
    batch: Option<GatherBatch>,
    pso: Option<ID3D12PipelineState>,
    glass: bool,
}

fn ray_enabled(id: &str, opaque: bool, glass: bool) -> bool {
    match id {
        "34992f2b65a789a5" => glass,
        "71883e40620a567a" => opaque,
        _ => false,
    }
}

impl Resolve {
    pub(super) fn prepare(
        device: &ID3D12Device,
        root: &ID3D12RootSignature,
        stage: &Stage,
        input: &[u8],
    ) -> Option<Self> {
        let id = stage.shader.hash.as_str();
        let shader = ray_enabled(id, crate::runtime_v6::opaque() || crate::runtime_v7::opaque(),
            crate::runtime_v6::glass() || crate::runtime_v7::glass()) || crate::runtime_v7::resolve();
        let batched = crate::runtime_v7::resolve() || crate::runtime_v5::lighting() || crate::runtime_v6::resolve();
        if !shader && !batched {
            return None;
        }
        let t = stage.translated();
        let base = resolve_base(id, t.replaced, stage.user_data?, &t.host.user_data)?;
        let batch = batched
            .then(|| GatherBatch::prepare(device, root, base))
            .flatten();
        let pso = shader
            .then(|| ray_pso(device, root, stage, input))
            .flatten();
        (batch.is_some() || pso.is_some()).then_some(Self {
            base,
            batch,
            pso,
            glass: id == "34992f2b65a789a5",
        })
    }
}

impl Pass {
    pub(super) fn prepare(
        device: &ID3D12Device,
        root: &ID3D12RootSignature,
        signature: &[u8],
        stage: &Stage,
        input: &[u8],
    ) -> Option<Self> {
        let id = stage.shader.hash.as_str();
        let kernel = PROGRAMS
            .iter()
            .find(|p| p.source.get(..16) == Some(id))?
            .kernel;
        let route = route(kernel);
        if route == Route::Original && !audit() {
            return None;
        }
        let t = stage.translated();
        let source = blake3::hash(input).to_hex();
        let sig = blake3::hash(signature).to_hex();
        let code = blake3::hash(&t.host.dxil).to_hex();
        let program = verified(&source, &sig, &code, t.replaced, route);
        if audit() || program.is_none() {
            tracing::info!(shader=%source, root=%sig, dxil=%code, proven=program.is_some(), replaced=t.replaced, "native lighting candidate");
        }
        let program = program.filter(|p| route != Route::Original && p.kernel == kernel)?;
        let (param, size) = stage.user_data?;
        let base = t.host.user_data.iter().find(|w| {
            w.root == vint_shader::RootType::Other(emit::USER_GROUP_BASE) && w.index < size
        })?;
        let base = (param, base.index);
        let batch = if route.batch() {
            Some(GatherBatch::prepare(device, root, base)?)
        } else {
            None
        };
        // A batch-only trial never translates or binds the companion.
        let pso = if route.handwritten() {
            // Both programs address the ordinary heap through t252/t253.
            // No promoted descriptors or extra root parameters are installed.
            let dxil = handwritten(program, &t.host.user_data, route)?;
            Some(companion(device, root, dxil, id)?)
        } else if route.shader() {
            Some(Self::specialize(
                device, root, input, program, &t.host, id, route,
            )?)
        } else {
            None
        };
        Some(Self {
            pso,
            program,
            route,
            batch,
            base,
        })
    }

    fn specialize(
        device: &ID3D12Device,
        root: &ID3D12RootSignature,
        input: &[u8],
        program: &Program,
        original: &emit::HostShader,
        id: &str,
        route: Route,
    ) -> Option<ID3D12PipelineState> {
        let (translated, pin) = if route == Route::Placed {
            (
                emit::lighting_kernel_placed(input, program.kernel),
                program.placed?,
            )
        } else {
            (
                emit::lighting_kernel(input, program.kernel),
                program.companion,
            )
        };
        let mut shader = match translated {
            Ok(shader) => shader,
            Err(error) => {
                tracing::warn!(id, %error, "native lighting translation unavailable");
                return None;
            }
        };
        // Compare the complete binding metadata, including view preparation
        // and static samplers. The helper never enters the shader cache.
        let dxil = std::mem::replace(&mut shader.dxil, original.dxil.clone());
        if &shader != original || blake3::hash(&dxil).to_hex().as_str() != pin {
            tracing::warn!(id, "native lighting companion contract changed");
            return None;
        }
        if route == Route::Placed && crate::runtime_v7::probes()
            && let Some(code) = original.lighting_v7(input, true, true, false)
            && let Some(pso) = companion(device, root, &code, id)
        {
            return Some(pso);
        }
        companion(device, root, &dxil, id)
    }

    pub(super) fn handwritten(&self) -> bool {
        self.route.compact_gather(self.program.kernel, self.base)
            && self.batch.is_none()
            && self.pso.is_some()
    }

    pub(super) fn direct(&self, groups: [u32; 3], threads: bool) -> Option<&ID3D12PipelineState> {
        if self.program.kernel != LightingKernel::Probe
            || !probe_dispatch(
                groups,
                threads,
                crate::runtime_v5::lighting() || crate::runtime_v7::probes() || crate::runtime_v6::probes(),
            )
        {
            return None;
        }
        RECORDED[0].fetch_add(1, Relaxed);
        if crate::runtime_v7::probes() && self.pso.is_some() {
            crate::runtime_v7::PROBE_HITS.fetch_add(1, Relaxed);
        }
        if crate::runtime_v6::probes() && self.pso.is_some() {
            crate::runtime_v6::PROBE_HITS.fetch_add(1, Relaxed);
        }
        if crate::runtime_v5::lighting() && self.pso.is_some() {
            crate::runtime_v5::LIGHTING_HITS.fetch_add(1, Relaxed);
        }
        self.pso.as_ref()
    }

    pub(super) fn gather(&self, base: (u32, u32)) -> Option<Gather<'_>> {
        if self.program.kernel != LightingKernel::Gather || self.base != base {
            return None;
        }
        let route = self.route;
        #[cfg(feature = "bench")]
        let route = route.at(crate::frame::current());
        let batch = if route.batch() {
            Some(self.batch.as_ref().filter(|b| b.matches(base))?)
        } else {
            None
        };
        Some(Gather {
            batch,
            pass: Some(self),
            resolve: None,
            route,
        })
    }
}

pub(crate) struct Gather<'a> {
    pub(crate) batch: Option<&'a GatherBatch>,
    pass: Option<&'a Pass>,
    resolve: Option<&'a Resolve>,
    route: Route,
}

impl<'a> Gather<'a> {
    pub(super) fn resolve(pass: &'a Resolve, base: (u32, u32)) -> Option<Self> {
        (pass.base == base).then_some(Self {
            batch: pass.batch.as_ref(),
            pass: None,
            resolve: Some(pass),
            route: Route::Batch,
        })
    }

    pub(crate) fn record(&self) -> Option<&ID3D12PipelineState> {
        let Some(pass) = self.pass else {
            let resolve = self.resolve?;
            if self.batch.is_some() {
                if crate::runtime_v5::lighting() {
                    crate::runtime_v5::RESOLVE_BATCHES.fetch_add(1, Relaxed);
                }
                if crate::runtime_v7::resolve() {
                    crate::runtime_v7::RESOLVE_HITS.fetch_add(1, Relaxed);
                }
                if crate::runtime_v6::resolve() {
                    crate::runtime_v6::RESOLVE_HITS.fetch_add(1, Relaxed);
                }
            }
            let pso = resolve.pso.as_ref()?;
            if resolve.glass {
                if crate::runtime_v7::glass() {
                    crate::runtime_v7::GLASS_HITS.fetch_add(1, Relaxed);
                } else if crate::runtime_v6::glass() {
                    crate::runtime_v6::GLASS_HITS.fetch_add(1, Relaxed);
                }
            } else if crate::runtime_v7::opaque() {
                crate::runtime_v7::OPAQUE_HITS.fetch_add(1, Relaxed);
            } else if crate::runtime_v6::opaque() {
                crate::runtime_v6::OPAQUE_HITS.fetch_add(1, Relaxed);
            }
            return Some(pso);
        };
        if self.route != Route::Original {
            RECORDED[pass.program.counter].fetch_add(1, Relaxed);
        }
        let pso = pass.pso.as_ref().filter(|_| self.route.shader());
        if self.route == Route::SharedDepth && pso.is_some() {
            crate::runtime_v7::GATHER_HITS.fetch_add(1, Relaxed);
        }
        if crate::runtime_v6::gathers() && pso.is_some() {
            crate::runtime_v6::GATHER_HITS.fetch_add(1, Relaxed);
        }
        if crate::runtime_v5::lighting() && pso.is_some() {
            crate::runtime_v5::LIGHTING_HITS.fetch_add(1, Relaxed);
        }
        pso
    }

    #[cfg(feature = "bench")]
    pub(crate) fn comparison(&self) -> Option<[u32; 3]> {
        (self.pass?.route == Route::Cycle).then(|| {
            [
                u32::from(self.route.shader()),
                u32::from(self.route.batch()),
                crate::indirect::SPLIT,
            ]
        })
    }
}

#[cfg(all(test, windows))]
pub(crate) fn check_pair(source: &str, original: &[u8], native: &[u8], placed: Option<&[u8]>) {
    let code = blake3::hash(original).to_hex();
    let route = if placed.is_some() {
        Route::Placed
    } else {
        Route::Handwritten
    };
    let pin = PROGRAMS
        .iter()
        .find(|p| p.source == source && p.supports(code.as_str(), route))
        .expect("run with the launcher shader options and a supported probe layout");
    assert_eq!(
        pin.placed.map(str::to_owned),
        placed.map(|v| blake3::hash(v).to_hex().to_string())
    );
    assert_eq!(pin.companion, blake3::hash(native).to_hex().as_str());
    if code.as_str() == pin.original || pin.kernel == LightingKernel::Probe {
        assert_ne!(original, native);
    } else {
        assert_eq!(original, native);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_v6_ray_routes_are_independent() {
        for opaque in [false, true] {
            for glass in [false, true] {
                assert_eq!(ray_enabled("34992f2b65a789a5", opaque, glass), glass);
                assert_eq!(ray_enabled("71883e40620a567a", opaque, glass), opaque);
                assert!(!ray_enabled("ff6fdf23ce0b9048", opaque, glass));
            }
        }
        let route = Route::PrefetchBatch;
        assert!(route.batch() && route.shader() && route.handwritten());
        assert!(!route.compact_gather(LightingKernel::Gather, (0, 6)));
        for p in &PROGRAMS[2..] {
            assert!(verified(p.source, p.root, p.original, false, route).is_some());
            assert!(verified(p.source, p.root, p.original, true, route).is_none());
        }
    }

    #[test]
    fn runtime_v5_probe_only_extends_unsplit_direct_dispatches() {
        assert!(probe_dispatch([1605, 1, 1], false, true));
        assert!(!probe_dispatch([1605, 1, 1], false, false));
        assert!(!probe_dispatch([1605, 1, 1], true, true));
        for bad in [[0, 1, 1], [1605, 2, 1], [1605, 1, 2], [8161, 1, 1]] {
            assert!(!probe_dispatch(bad, false, true));
        }
    }

    #[test]
    fn runtime_v5_resolves_preserve_exact_root_and_reject_unknown_or_replaced() {
        let words = [emit::UserData {
            root: vint_shader::RootType::Other(emit::USER_GROUP_BASE),
            slot: 0,
            dword: 0,
            index: 7,
        }];
        for id in ["34992f2b65a789a5", "71883e40620a567a"] {
            assert_eq!(resolve_base(id, false, (1, 8), &words), Some((1, 7)));
            assert!(resolve_base(id, false, (1, 7), &words).is_none());
            assert!(resolve_base(id, true, (1, 8), &words).is_none());
            assert!(resolve_base(id, false, (1, 8), &[]).is_none());
        }
        assert!(resolve_base("ff6fdf23ce0b9048", false, (1, 8), &words).is_none());
    }

    #[test]
    fn native_compact_requires_the_unbatched_handwritten_layout() {
        for value in ["0", "1", "2", "3", "4", "5", "6", "unknown"] {
            let route = Route::parse(value);
            assert_eq!(
                route.compact_gather(LightingKernel::Gather, (0, 6)),
                matches!(value, "5" | "6")
            );
            assert!(!route.compact_gather(LightingKernel::Probe, (0, 6)));
            assert!(!route.compact_gather(LightingKernel::Gather, (0, 5)));
            assert!(!route.compact_gather(LightingKernel::Gather, (1, 6)));
        }
        assert!(!Route::Handwritten.batch());
    }

    #[test]
    fn native_gather_routes_are_orthogonal() {
        for (value, shader, batch) in [
            ("", false, false),
            ("0", false, false),
            ("true", false, false),
            ("1", true, true),
            ("2", true, false),
            ("3", false, true),
            ("5", true, false),
            ("6", true, false),
            ("7", false, false),
        ] {
            let route = Route::parse(value);
            assert_eq!((route.shader(), route.batch()), (shader, batch));
        }
        #[cfg(feature = "bench")]
        for i in 0..4 {
            let cycle = Route::parse("4");
            assert_eq!(cycle.at(i), cycle.at(7 - i));
            assert_eq!(
                (cycle.at(i).shader(), cycle.at(i).batch()),
                (i % 2 == 1, i >= 2)
            );
        }
        #[cfg(not(feature = "bench"))]
        assert_eq!(Route::parse("4"), Route::Original);
    }

    #[test]
    fn native_probe_placement_is_independent_and_amd_only() {
        assert_eq!(probe_route(true, true, false), Route::Placed);
        assert_eq!(probe_route(true, true, true), Route::Placed);
        assert_eq!(probe_route(false, true, false), Route::Original);
        assert_eq!(probe_route(false, true, true), Route::Shader);
        assert_eq!(probe_route(true, false, false), Route::Original);
        assert!(!Route::Placed.batch());
    }

    #[test]
    fn native_handwritten_requires_exact_tables_and_base() {
        use vint_shader::RootType;
        let mut words = [
            emit::UserData {
                root: RootType::Table,
                slot: 0,
                dword: 0,
                index: 4,
            },
            emit::UserData {
                root: RootType::Table,
                slot: 1,
                dword: 0,
                index: 5,
            },
            emit::UserData {
                root: RootType::Other(emit::USER_GROUP_BASE),
                slot: 0,
                dword: 0,
                index: 6,
            },
        ];
        let a = handwritten(&PROGRAMS[2], &words, Route::Handwritten).unwrap();
        let b = handwritten(&PROGRAMS[3], &words, Route::Handwritten).unwrap();
        let ap = handwritten(&PROGRAMS[2], &words, Route::Prefetch).unwrap();
        let bp = handwritten(&PROGRAMS[3], &words, Route::Prefetch).unwrap();
        assert!(a != ap && b != bp && ap != bp);
        assert_eq!(
            handwritten(&PROGRAMS[2], &words, Route::PrefetchBatch),
            Some(ap)
        );
        assert_eq!(
            handwritten(&PROGRAMS[3], &words, Route::PrefetchBatch),
            Some(bp)
        );
        let handwritten = |p: &Program, words: &[emit::UserData]| {
            assert_eq!(
                handwritten(p, words, Route::Prefetch).is_some(),
                handwritten(p, words, Route::Handwritten).is_some()
            );
            handwritten(p, words, Route::Handwritten)
        };
        assert_ne!(a, b);
        assert!(handwritten(&PROGRAMS[0], &words).is_none());
        assert!(handwritten(&PROGRAMS[2], &words[..2]).is_none());
        words[1].slot = 0;
        assert!(handwritten(&PROGRAMS[2], &words).is_none());
        words[1].slot = 1;
        words[2].index = 7;
        assert!(handwritten(&PROGRAMS[3], &words).is_none());
    }

    #[test]
    fn native_wider_selection_only_allows_the_checked_route() {
        for p in &PROGRAMS[2..] {
            let check = |route| verified(p.source, p.root, p.companion, false, route);
            assert!(check(Route::Handwritten).is_some());
            assert!(check(Route::Prefetch).is_some());
            assert!(check(Route::Both).is_none());
            assert!(check(Route::Batch).is_none());
            assert!(verified(p.source, p.root, p.companion, true, Route::Handwritten).is_none());
        }
        assert!(verified(PROBE, PROMOTED_ROOT, SHARED_PROBE, false, Route::Placed).is_some());
        assert!(verified(PROBE, PROGRAMS[0].root, SHARED_PROBE, false, Route::Placed).is_none());
        assert!(verified(PROBE, PROMOTED_ROOT, SHARED_PROBE, false, Route::Shader).is_none());
        assert!(verified(PROBE, PROMOTED_ROOT, SHARED_PROBE, true, Route::Placed).is_none());
    }

    #[test]
    fn native_lighting_rejects_crossed_signatures_and_replacements() {
        for p in PROGRAMS {
            assert!(verified(p.source, p.root, p.original, false, Route::Shader).is_some());
            assert!(verified(&p.source[..16], p.root, p.original, false, Route::Shader).is_none());
            assert!(verified(p.source, p.root, p.original, true, Route::Shader).is_none());
            assert!(verified(p.source, "other", p.original, false, Route::Shader).is_none());
            assert!(verified(p.source, p.root, p.companion, false, Route::Shader).is_none());
        }
        assert!(
            verified(
                PROBE,
                PROGRAMS[1].root,
                PROGRAMS[0].original,
                false,
                Route::Shader
            )
            .is_none()
        );
        assert!(
            verified(
                PROGRAMS[2].source,
                GATHER_ROOT,
                PROGRAMS[3].original,
                false,
                Route::Shader
            )
            .is_none()
        );
        assert!(probe_grid([8160, 1, 1], false));
        assert!(!probe_grid([8160, 1, 1], true));
        assert!(!probe_grid([8160, 2, 1], false));
        assert!(!probe_grid([8159, 1, 1], false));
    }
}
