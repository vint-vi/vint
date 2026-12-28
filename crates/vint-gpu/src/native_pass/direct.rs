//! Lighting kernels that use the complete original descriptor layout.
//! Only the compute PSO changes. The caller owns all resource tracking.
use super::*;
use crate::pipeline::BindingDigest;

#[path = "hustler.rs"]
pub(super) mod hustler;

// The launcher lighting trial and the wider 16-program selection emit
// different DXIL, with the same root. Pin each complete host translation.
struct Translation {
    digest: &'static str,
    #[cfg(test)]
    dxil: &'static str,
}

// A record shape describes the D3D12 signature. Its active tile count lives
// in the GPU buffer and must never be interpreted as a direct group grid.
enum Work {
    Direct(&'static [[u32; 3]]),
    Classified { shape: [u32; 3], base: (u32, u32) },
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Invocation {
    Direct {
        groups: [u32; 3],
        threads: bool,
    },
    Indirect {
        shape: [u32; 3],
        base: Option<(u32, u32)>,
        bound: Option<crate::indirect::Bound>,
    },
}

impl Work {
    fn accepts(&self, call: Invocation) -> bool {
        match (self, call) {
            (
                Self::Direct(grids),
                Invocation::Direct {
                    groups,
                    threads: false,
                },
            ) => grids.contains(&groups),
            (
                Self::Classified { shape, base },
                Invocation::Indirect {
                    shape: record,
                    base: Some(location),
                    bound: Some(crate::indirect::Bound::Writer),
                },
            ) => record == *shape && location == *base,
            _ => false,
        }
    }
}

pub(super) struct Program {
    source: &'static str,
    root: &'static str,
    translations: &'static [Translation],
    code: &'static [u8],
    switch: &'static str,
    work: Work,
    views: &'static [u32],
    index: usize,
}

pub(super) static TEMPORAL: Program = Program {
    source: "34fb51b8a0312e82127cfd2c2d8ac550b324e493dfacd4fa16514030488175f5",
    root: "b845b006e9791361b056e6144f5eebe8e66aa847767fd590a5817f64c172f5d5",
    translations: &[
        Translation {
            digest: "f60a47c2d8fb462908b09364c2caf7a665a1adb35d96efe377185936693bae14",
            #[cfg(test)]
            dxil: "ef3241643097d546ed8b78064d4b72a7ec413132a4b5ece322cbfdbb6f6e589c",
        },
        Translation {
            digest: "bc5cc76c64c2a27ab49400323ae9135401b9cdbbfe8706a047d83d5965316646",
            #[cfg(test)]
            dxil: "c0f6c0720c35fdcfee1859e45878a00d044be871da540b620d0af46e747cd5c2",
        },
        Translation {
            digest: "7a5b1c44a58e7c60c826543cc07e36abbc8fa5c639fa5e67cad89050570e66bf",
            #[cfg(test)]
            dxil: "b04e5fdbce9706c93eecf0f0354997ec836dfde91407a8acc818485c922e66f6",
        },
    ],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/temporal.dxil")),
    switch: "VINT_NATIVE_TEMPORAL",
    work: Work::Direct(&[[480, 540, 1]]),
    views: &[16, 17, 18],
    index: 0,
};

pub(super) static MASKS: Program = Program {
    source: "f0c91b4d2578f5bfe8247b5574a16c94e8627f2d1d4c1983d8cd46e8d6dde961",
    root: "c7ff84841c807c646e6398c7f25fb5bfb7ff3c8b388aa73243ac9cfb92e97123",
    translations: &[
        Translation {
            digest: "e8cefe2e011a0fde72a41267f9d798b84244e958072a3539abb9f4fdc983ebe8",
            #[cfg(test)]
            dxil: "708156903f1d97e19e1fc636233d977b5c9664334a70f92a207f5f98c9467f62",
        },
        Translation {
            digest: "b2862d83d0297c4b132681972a1defa2566215df59fcd8cf840dd2f81474c59b",
            #[cfg(test)]
            dxil: "b390ec780b658555b0792a6b3e4d515458d6f3d7cca61d6fc4ea4558d8e25c99",
        },
        Translation {
            digest: "672b4469e85725c7f1c84b1f0600ee03c640cf21613270d81c83995920ba37a5",
            #[cfg(test)]
            dxil: "de822aba0cd427b97d793bafe2696dfe23fe08f09be4b275f56fdc1f9af1b1ca",
        },
    ],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/masks.dxil")),
    switch: "VINT_NATIVE_MASKS",
    work: Work::Direct(&[[480, 270, 1]]),
    views: &[1, 2, 6],
    index: 1,
};

pub(super) static LUMINANCE: Program = Program {
    source: "fd46520032208bed9e01dcdb3bda97c092bdd4806ceeda1db1449f3c1a34bd59",
    root: "ee90f39e7b27b13d7c054cd3bb26f0302110c590578a89aa2404b47b50b196b5",
    translations: &[Translation {
        digest: "7f90d5d10a7fa14dc5f369e0d7d2f03474c8068a2bc3bf2bac5602cc95cba5b6",
        #[cfg(test)]
        dxil: "0b0279e6487249951d2c3483ea9b51937b084ce59e53637cff7c27a0db4ff181",
    }],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/luminance.dxil")),
    switch: "VINT_NATIVE_LUMINANCE",
    work: Work::Direct(&[[60, 34, 1]]),
    // Exposure, scene and output grid. The extra layer at 2 is optional.
    views: &[0, 1, 3],
    index: 2,
};

// The two stages share the same five 4K transmission levels. B[0] and
// B[3] may contain inline offsets. Only B[1] and B[2] are texture views.
const BLUR_GRIDS: &[[u32; 3]] = &[
    [240, 135, 1],
    [120, 68, 1],
    [60, 34, 1],
    [30, 17, 1],
    [15, 9, 1],
];
const BLUR_ROOT: &str = "e10aa55440fa1d97d8fe779cf2ff04a5714fe5ef4f80428e2b3a2f4833571588";
pub(super) const WAVE_BLUR: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/blur_wave_x.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/blur_wave_y.dxil")),
];

pub(super) static BLUR_X: Program = Program {
    source: "3d002bca51069e01d319d39f13cd3083ae6323fd7a55bdf87a1dd21076068b23",
    root: BLUR_ROOT,
    translations: &[Translation {
        digest: "ca28b57bc968126b8d7f46fde87d42673826640cb746c8b421c3108b5efdc670",
        #[cfg(test)]
        dxil: "92eb3c2f525931ed5b0228b0b4ff8da7897df903a0f892680cdd5a93075f25a3",
    }],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/blur_x.dxil")),
    switch: "VINT_NATIVE_BLUR",
    work: Work::Direct(BLUR_GRIDS),
    views: &[1, 2],
    index: 3,
};

pub(super) static BLUR_Y: Program = Program {
    source: "f753697c1c03772b2faa8bd92a925ccfe76e0acf784b7963dc3f23cbbc4731a6",
    root: BLUR_ROOT,
    translations: &[Translation {
        digest: "bd803cb702cf2befe139fe44c8df842156f2dad2244e7968b26064d03f9c2da6",
        #[cfg(test)]
        dxil: "465fcf8e4514216a27484df24a8274eca48f25b15d0254865ecd78de04624b17",
    }],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/blur_y.dxil")),
    switch: "VINT_NATIVE_BLUR",
    work: Work::Direct(BLUR_GRIDS),
    views: &[1, 2],
    index: 4,
};

pub(super) static RADIANCE: Program = Program {
    source: "8cb27ccf2d50c6065a1b2a4e8fa7aad2c00128fba90d89688dc501db562c2667",
    root: "ee90f39e7b27b13d7c054cd3bb26f0302110c590578a89aa2404b47b50b196b5",
    translations: &[
        Translation {
            digest: "a0c4893dfe71b1904ea990f6a56bb355ebea5838278619e786e55ffc6d551820",
            #[cfg(test)]
            dxil: "8b09c91661df4017b9cfea8dadcb816ffbe56e79c139b3c4b28ced4a0880b93f",
        },
        Translation {
            digest: "ab14c6cfb051c6d52f435bb608013a06d370fed7725facedd24d5d9ec6d8ea9e",
            #[cfg(test)]
            dxil: "452cbcc332008480516dfe02f2b3fbed4d8e89e0c9ed5a493305d33b049389c0",
        },
    ],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/radiance.dxil")),
    switch: "VINT_NATIVE_RADIANCE",
    work: Work::Direct(&[[32640, 1, 1]]),
    // Distances, incoming radiance and probe state. The output texture
    // switches between two formats under the shader's control.
    views: &[6, 8, 10],
    index: 5,
};

pub(super) static RECONSTRUCTION: Program = Program {
    source: "982f3cccd5c04294d03a80833b3570acfe207d026a9ab4154b31a6b778501217",
    root: "f7bf28d9c0ac7895313020542d490f25c3f70afea0391bf5d03a802c9dae93e4",
    translations: &[Translation {
        digest: "bbcaa199f7f9bd45f8c1f2c182debcc5729ea22d8af70bfe744ec669f3b5eec7",
        #[cfg(test)]
        dxil: "e43ee6a085042814cb97a811ba64e30b1407a47e5f0cf9d4c942c45e85e1d822",
    }],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/reconstruction.dxil")),
    switch: "VINT_NATIVE_RECONSTRUCTION",
    work: Work::Classified {
        shape: [1, 12, 0],
        base: (0, 7),
    },
    // Tile list, material, motion, phase, radiance, depth and the three
    // unconditional UAVs. Alternate formats and history are conditional.
    views: &[1, 3, 9, 10, 12, 15, 17, 20, 25],
    index: 6,
};

pub(super) static BENT_AO: Program = Program {
    source: "117143a278e9a63182ab68b6af57d3e50f3516ffedba915d5019853e88a5e78b",
    root: "b845b006e9791361b056e6144f5eebe8e66aa847767fd590a5817f64c172f5d5",
    translations: &[
        Translation {
            digest: "2da0ffce1b9d5ac807abbca325eebf7c0acc5213a707539457332c456e3974e6",
            #[cfg(test)]
            dxil: "00c42092c79b7e577fee0a4ba21a0b9a45814786d2ee6b9e257642911db23ded",
        },
        Translation {
            digest: "7711008865a5d8a08ec23a355b5a7663a530844a69c32a73d0faf1940ff0991d",
            #[cfg(test)]
            dxil: "7150a2cdb16564abaf20bf4b60c27a868b1e91af16e0145efb4ac3f7c074ba65",
        },
    ],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/bent_ao.dxil")),
    switch: "VINT_NATIVE_BENT_AO",
    work: Work::Direct(&[[240, 270, 1]]),
    // Both output UAVs are used even when the whole tile is invalid.
    views: &[6, 7],
    index: 7,
};

pub(super) static DISOCCLUSION: Program = Program {
    source: "488b12f581b37bfc6ba460e24e1fdb0da859b355daa851ba233cb0642117fcaf",
    root: BLUR_ROOT,
    translations: &[Translation {
        digest: "9d951c9181fc465258026f53720eab8fc71318d253703840961eab0c7ccb89ec",
        #[cfg(test)]
        dxil: "010a31cdef205c9ebf027fecac708f6d021031f363feac3ccc40b193fb84f4b9",
    }],
    code: include_bytes!(concat!(env!("OUT_DIR"), "/disocclusion.dxil")),
    switch: "VINT_NATIVE_DISOCCLUSION",
    work: Work::Direct(&[[480, 270, 1]]),
    // Current depth and material, history mask, motion and depth, both outputs.
    views: &[1, 2, 3, 4, 5, 6, 7],
    index: 8,
};

const MAX_VIEWS: usize = 9;
const PROGRAMS: [&Program; 9] = [
    &TEMPORAL,
    &MASKS,
    &LUMINANCE,
    &BLUR_X,
    &BLUR_Y,
    &RADIANCE,
    &RECONSTRUCTION,
    &BENT_AO,
    &DISOCCLUSION,
];

pub(super) fn candidate(id: &str) -> Option<&'static Program> {
    PROGRAMS.into_iter().find(|p| &p.source[..16] == id)
}

// Keep these independent of the phase labels and dispatch counters. An
// invocation in another context still needs to satisfy the complete guard.
static RECORDED: [AtomicU64; PROGRAMS.len()] = [const { AtomicU64::new(0) }; PROGRAMS.len()];
static FALLBACK: [AtomicU64; PROGRAMS.len()] = [const { AtomicU64::new(0) }; PROGRAMS.len()];
static CONTROL: [AtomicU64; PROGRAMS.len()] = [const { AtomicU64::new(0) }; PROGRAMS.len()];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Mode {
    Off,
    Native,
    #[cfg(feature = "bench")]
    Alternate,
}

impl Mode {
    pub(super) fn parse(value: &str) -> Self {
        match value {
            "1" => Self::Native,
            #[cfg(feature = "bench")]
            "2" if matches!(
                std::env::var("VINT_LIGHTING_PROFILE").as_deref(),
                Ok("1" | "2")
            ) =>
            {
                Self::Alternate
            }
            _ => Self::Off,
        }
    }

    pub(super) fn select(self) -> bool {
        match self {
            Self::Native => true,
            Self::Off => false,
            #[cfg(feature = "bench")]
            Self::Alternate => alternate(crate::frame::current()),
        }
    }
}

#[cfg(feature = "bench")]
fn alternate(frame: u64) -> bool {
    matches!(frame % 4, 1 | 2)
}

type Choice = (Mode, Option<&'static [u8]>);

impl Program {
    // Only the two pinned blur programs support a second native kernel.
    // Leave the shared parser and every other setting unchanged.
    fn setting(&self, value: &str) -> Choice {
        if matches!(value, "3" | "4")
            && let Some(axis) = [&BLUR_X, &BLUR_Y]
                .iter()
                .position(|&p| std::ptr::eq(self, p))
        {
            let mode = if value == "3" {
                Mode::Native
            } else {
                Mode::parse("2")
            };
            return (mode, (mode != Mode::Off).then_some(WAVE_BLUR[axis]));
        }
        (Mode::parse(value), None)
    }

    fn choice(&self) -> Choice {
        static MODES: [OnceLock<Choice>; PROGRAMS.len()] =
            [const { OnceLock::new() }; PROGRAMS.len()];
        *MODES[self.index].get_or_init(|| match std::env::var(self.switch) {
            Ok(value) => self.setting(&value),
            Err(std::env::VarError::NotPresent)
                if std::ptr::eq(self, &RECONSTRUCTION)
                    && (crate::runtime_v5::lighting() || crate::runtime_v6::opaque()) =>
            {
                self.setting("1")
            }
            Err(_) => self.setting(""),
        })
    }

    fn verified(&self, source: &str, root: &str, translation: &str, replaced: bool) -> bool {
        !replaced
            && self.source == source
            && self.root == root
            && self.translations.iter().any(|x| x.digest == translation)
    }

    #[cfg(all(test, windows))]
    pub(super) fn read_control(&self, dir: &std::path::Path) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
        vint_core::ensure_outside_repo(dir)?;
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("dxil")
                || !path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with(&self.source[..16]))
            {
                continue;
            }
            vint_core::ensure_outside_repo(&path)?;
            let code = std::fs::read(&path)?;
            let hash = blake3::hash(&code).to_hex();
            if self.translations.iter().any(|x| x.dxil == hash.as_str()) {
                let sig = path.with_extension("rootsig");
                vint_core::ensure_outside_repo(&sig)?;
                let root = std::fs::read(sig)?;
                anyhow::ensure!(
                    blake3::hash(&root).to_hex().as_str() == self.root,
                    "unexpected {} root signature",
                    self.switch
                );
                anyhow::ensure!(code != self.code, "control equals native DXIL");
                return Ok((root, code));
            }
        }
        anyhow::bail!("no matching {} control DXIL", self.switch)
    }

    fn eligible(&self, call: Invocation, views: &[Option<u32>]) -> bool {
        self.work.accepts(call)
            && views.len() == self.views.len()
            && views
                .iter()
                .enumerate()
                .all(|(i, v)| v.is_some_and(|x| x < 999_999) && !views[..i].contains(v))
    }
}

pub(super) struct Pass {
    program: &'static Program,
    mode: Mode,
    pso: Option<ID3D12PipelineState>,
    #[cfg(feature = "bench")]
    native_control: Option<ID3D12PipelineState>,
    samples: AtomicU64,
}

impl Pass {
    pub(super) fn prepare(
        program: &'static Program,
        device: &ID3D12Device,
        root: &ID3D12RootSignature,
        signature: &[u8],
        stage: &Stage,
        input: &[u8],
    ) -> Option<Self> {
        let (mode, wave) = program.choice();
        if mode == Mode::Off && !audit() {
            return None;
        }
        let translated = stage.translated();
        let source = blake3::hash(input).to_hex();
        let sig = blake3::hash(signature).to_hex();
        let digest = translated.host.translation_digest().to_hex();
        let proven = program.verified(&source, &sig, &digest, translated.replaced);
        if audit() || !proven {
            tracing::info!(shader=%source, root=%sig, translation=%digest, proven,
                replaced=translated.replaced, ?mode, wave=wave.is_some(), "native direct lighting candidate");
        }
        if !proven {
            return None;
        }
        let pso = if mode != Mode::Off {
            Some(companion(
                device,
                root,
                wave.unwrap_or_else(|| hustler::direct(&stage.shader.hash, program.code)),
                &stage.shader.hash,
            )?)
        } else {
            None
        };
        // Mode 4 alternates the two native kernels. If either cannot be
        // created, leave the entire comparison on the title's pipeline.
        #[cfg(feature = "bench")]
        let native_control = if wave.is_some() && mode == Mode::Alternate {
            Some(companion(device, root, program.code, &stage.shader.hash)?)
        } else {
            None
        };
        Some(Self {
            program,
            mode,
            pso,
            #[cfg(feature = "bench")]
            native_control,
            samples: AtomicU64::new(0),
        })
    }

    pub(super) fn enabled(&self) -> bool {
        self.pso.is_some()
    }

    pub(super) fn select(
        &self,
        call: Invocation,
        word: impl Fn(u32) -> Option<u32>,
    ) -> Option<&ID3D12PipelineState> {
        let program = self.program;
        let mut slots = [None; MAX_VIEWS];
        let views = &mut slots[..program.views.len()];
        for (value, &index) in views.iter_mut().zip(program.views) {
            *value = word(index);
        }
        let valid = program.eligible(call, views);
        let selected = if !valid {
            FALLBACK[program.index].fetch_add(1, Relaxed);
            None
        } else if self.mode.select() {
            RECORDED[program.index].fetch_add(1, Relaxed);
            if std::ptr::eq(program, &RECONSTRUCTION) && crate::runtime_v6::opaque() {
                crate::runtime_v6::OPAQUE_HITS.fetch_add(1, Relaxed);
            }
            if std::ptr::eq(program, &RECONSTRUCTION) && crate::runtime_v5::lighting() {
                crate::runtime_v5::LIGHTING_HITS.fetch_add(1, Relaxed);
            }
            self.pso.as_ref()
        } else {
            CONTROL[program.index].fetch_add(1, Relaxed);
            #[cfg(feature = "bench")]
            {
                self.native_control.as_ref()
            }
            #[cfg(not(feature = "bench"))]
            {
                None
            }
        };
        if audit() && self.samples.fetch_add(1, Relaxed) < 16 {
            tracing::info!(
                kernel = program.switch,
                shader = &program.source[..16],
                ?call,
                ?views,
                valid,
                native = selected.is_some(),
                "native direct lighting dispatch"
            );
        }
        selected
    }

    // Label the actual PSO. Re-reading the frame counter at mark time can
    // cross a frame boundary or mislabel an ineligible call.
    #[cfg(feature = "bench")]
    pub(super) fn wave_blur(&self, selected: Option<&ID3D12PipelineState>) -> bool {
        self.program.choice().1.is_some()
            && selected
                .zip(self.pso.as_ref())
                .is_some_and(|(got, wave)| std::ptr::eq(got, wave))
    }
}

pub(super) fn report() {
    for p in PROGRAMS {
        let (mode, wave) = p.choice();
        if mode != Mode::Off || audit() {
            tracing::info!(
                shader = &p.source[..16],
                kernel = p.switch,
                ?mode,
                wave = wave.is_some(),
                native = RECORDED[p.index].load(Relaxed),
                control = CONTROL[p.index].load(Relaxed),
                fallback = FALLBACK[p.index].load(Relaxed),
                "native direct lighting dispatches"
            );
        }
    }
}

#[cfg(all(test, windows))]
pub(crate) fn check_direct(source: &str, shader: &vint_shader::emit::HostShader) -> &'static [u8] {
    let program = PROGRAMS
        .into_iter()
        .find(|p| p.source == source)
        .expect("unrecognised source");
    let digest = shader.translation_digest().to_hex();
    let pin = program
        .translations
        .iter()
        .find(|t| t.digest == digest.as_str())
        .expect("unrecognised host translation");
    assert_eq!(blake3::hash(&shader.dxil).to_hex().as_str(), pin.dxil);
    assert_ne!(program.code, &shader.dxil);
    program.code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_blur_is_confined_to_the_two_native_axes() {
        assert_ne!(WAVE_BLUR[0], WAVE_BLUR[1]);
        for p in PROGRAMS {
            for old in ["", "0", "1", "2", "03", "true", "native"] {
                assert_eq!(p.setting(old), (Mode::parse(old), None));
            }
            let axis = [&BLUR_X, &BLUR_Y]
                .iter()
                .position(|&blur| std::ptr::eq(p, blur));
            if let Some(axis) = axis {
                let fast = WAVE_BLUR[axis];
                assert_ne!(p.code, fast);
                assert_eq!(p.setting("3"), (Mode::Native, Some(fast)));
                let alternate = Mode::parse("2");
                assert_eq!(
                    p.setting("4"),
                    (alternate, (alternate != Mode::Off).then_some(fast))
                );
            } else {
                assert_eq!(p.setting("3"), (Mode::Off, None));
                assert_eq!(p.setting("4"), (Mode::Off, None));
            }
        }
    }

    #[test]
    fn native_tile_order_grids_are_whole() {
        // The compact alternatives exchange group-coordinate bits. Any
        // future extension of the direct grids must recheck this mapping.
        for (program, expected) in [(&TEMPORAL, [480, 540, 1]), (&MASKS, [480, 270, 1])] {
            let Work::Direct(grids) = &program.work else {
                panic!("tile order is valid only for direct launches");
            };
            assert_eq!(*grids, &[expected]);
        }
    }

    #[test]
    fn native_direct_guards_identity_and_work() {
        assert_eq!(Mode::parse("1"), Mode::Native);
        for bad in ["", "0", "true", "3", "native"] {
            assert_eq!(Mode::parse(bad), Mode::Off);
        }
        for (index, p) in PROGRAMS.iter().enumerate() {
            assert_eq!(p.index, index);
            for pin in p.translations {
                assert!(p.verified(p.source, p.root, pin.digest, false));
                assert!(!p.verified(&p.source[..16], p.root, pin.digest, false));
                assert!(!p.verified(p.source, "another", pin.digest, false));
                assert!(!p.verified(p.source, p.root, "another", false));
                assert!(!p.verified(p.source, p.root, pin.digest, true));
                assert_ne!(blake3::hash(p.code).to_hex().as_str(), pin.dxil);
            }
            let short = &p.source[..16];
            assert_eq!(candidate(short).unwrap().index, index);
            assert!(candidate(&short[..15]).is_none());
            assert!((2..=MAX_VIEWS).contains(&p.views.len()));
            let mut views = std::array::from_fn::<_, MAX_VIEWS, _>(|i| Some(i as u32 + 1));
            let views = &mut views[..p.views.len()];
            let work = match &p.work {
                Work::Direct(grids) => {
                    assert!(!grids.is_empty());
                    grids
                        .iter()
                        .map(|&groups| Invocation::Direct {
                            groups,
                            threads: false,
                        })
                        .collect::<Vec<_>>()
                }
                Work::Classified { shape, base } => {
                    use crate::indirect::Bound;
                    let record = |shape, base, bound| Invocation::Indirect { shape, base, bound };
                    let writer = Some(Bound::Writer);
                    assert!(!p.eligible(
                        Invocation::Direct {
                            groups: *shape,
                            threads: false
                        },
                        views
                    ));
                    assert!(!p.eligible(record(*shape, None, writer), views));
                    assert!(!p.eligible(record(*shape, Some((1, base.1)), writer), views));
                    assert!(!p.eligible(record(*shape, Some((0, base.1 + 1)), writer), views));
                    for other in [None, Some(Bound::Cpu), Some(Bound::Screen)] {
                        assert!(!p.eligible(record(*shape, Some(*base), other), views));
                    }
                    vec![record(*shape, Some(*base), writer)]
                }
            };
            for call in work {
                assert!(p.eligible(call, views));
                if let Invocation::Direct { groups, .. } = call {
                    assert!(!p.eligible(
                        Invocation::Direct {
                            groups,
                            threads: true
                        },
                        views
                    ));
                    assert!(!p.eligible(
                        Invocation::Indirect {
                            shape: groups,
                            base: Some((0, 7)),
                            bound: Some(crate::indirect::Bound::Writer)
                        },
                        views
                    ));
                }
                assert!(!p.eligible(call, &views[1..]));
                for i in 0..3 {
                    let mut wrong = call;
                    match &mut wrong {
                        Invocation::Direct { groups, .. } => groups[i] += 1,
                        Invocation::Indirect { shape, .. } => shape[i] += 1,
                    }
                    assert!(!p.eligible(wrong, views));
                }
                for i in 0..views.len() {
                    let original = views[i];
                    for bad in [
                        None,
                        Some(999_999),
                        Some(u32::MAX),
                        views[(i + 1) % views.len()],
                    ] {
                        views[i] = bad;
                        assert!(!p.eligible(call, views));
                    }
                    views[i] = original;
                }
            }
        }
        #[cfg(feature = "bench")]
        assert_eq!(
            [0, 1, 2, 3, 4].map(alternate),
            [false, true, true, false, false]
        );
    }
}
