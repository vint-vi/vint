//! Compare actual mesh transformations on a synthetic, bounded meshlet.
//! No game data is embedded. Both programs come from private, validated
//! audit_mesh_variant or native_mesh_constant_inputs exports. All resources
//! are local to the test list.

use super::replay::Surface;
use crate::{
    host::{Host, host, root_param_constants, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, path::PathBuf};
use vint_shader::emit::{self, ConstantView, ResolvedOrigin};
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{Direct3D12::*, Dxgi::Common::*},
    },
    core::Interface,
};

const W: usize = 64;
const PIXELS: usize = W * W;
const WORDS: usize = 2048; // 8192 bytes per raw SRV, including geometry/t252/t253
const SLOTS: usize = 768;
const A: usize = 16;
const B: usize = 256;
const C: usize = 512;
const TABLE: usize = SLOTS;
const SHIFTS: usize = TABLE + 1;
const GEOMETRY: usize = TABLE + 2;
const ZERO: usize = GEOMETRY + 1;
// The two pinned Transform programs take the world transform from B[4].
// The heap limits are those of the indoor SDK audit. The inline case
// leaves B[4]'s original descriptor empty and shifts the matrix by 32 B.
const WORLD: usize = B + 4;
const WORLD_VIEW: ConstantView = ConstantView {
    origin: ResolvedOrigin {
        index: 0,
        inline_slot: 606_783,
        limit: 999_999,
    },
    end: 128,
};
const INLINE: usize = WORLD_VIEW.origin.inline_slot as usize;
const INLINE_OFFSET: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Window {
    Ordinary,
    Single,
    Inline,
    ZeroControl,
}

impl Window {
    fn active(self) -> bool {
        self != Self::Ordinary
    }

    fn stage(self, input: &mut Input) {
        if self == Self::Inline {
            let matrix = input.0.remove(&WORLD).unwrap();
            let start = INLINE_OFFSET / 4;
            let words = WORLD_VIEW.end as usize / 4;
            input.slot(INLINE)[start..start + words].copy_from_slice(&matrix[..words]);
            input.slot(TABLE)[WORLD] = emit::CONSTANTS_IN_HEAP | (INLINE_OFFSET / 16) as u32;
            // The unmodified control can still issue the t253 load at
            // its clamped final index, even though the inline select wins.
            input
                .0
                .get_mut(&SHIFTS)
                .unwrap()
                .resize(emit::SLOT_STRIDES_COUNT as usize, 0);
        }
    }

    fn words(self, slot: usize) -> u32 {
        match (self, slot) {
            (Self::Inline, INLINE) => (WORLD_VIEW.end + INLINE_OFFSET as u32) / 4,
            (Self::Inline, SHIFTS) => emit::SLOT_STRIDES_COUNT,
            (Self::Single | Self::ZeroControl, WORLD) => WORLD_VIEW.end / 4,
            _ => WORDS as u32,
        }
    }
}
const GROUPS: [(usize, usize); 10] = [
    (1, 1),
    (3, 2),
    (31, 33),
    (32, 31),
    (33, 32),
    (63, 65),
    (64, 63),
    (65, 64),
    (127, 128),
    (128, 127),
];
const CAPACITY: usize = 128 * GROUPS.len();

#[derive(Clone, Copy, Debug)]
enum Kind {
    Transform,
    Glass,
    Skin,
    SkinAlt,
    Depth,
    Cascade,
    Weighted,
    WeightedCascade,
    PairedDepth,
    PairedCascade,
    PairedMaterial,
    Wind,
}

impl Kind {
    fn weighted(self) -> bool {
        matches!(self, Self::Weighted | Self::WeightedCascade | Self::Wind)
    }

    fn header(self) -> usize {
        B + match self {
            Self::Depth => 0,
            Self::Transform | Self::Cascade | Self::PairedDepth => 2,
            Self::Glass | Self::SkinAlt | Self::WeightedCascade | Self::PairedCascade => 3,
            Self::Skin | Self::PairedMaterial | Self::Wind => 4,
            Self::Weighted => 5,
        }
    }

    fn geometry_register(self) -> u32 {
        if matches!(self, Self::Depth | Self::PairedDepth | Self::PairedCascade) {
            2
        } else {
            3
        }
    }

    fn paired(self) -> bool {
        matches!(
            self,
            Self::PairedDepth | Self::PairedCascade | Self::PairedMaterial | Self::Wind
        )
    }

    fn records(self) -> usize {
        GROUPS.len() * if self.paired() { 2 } else { 1 }
    }

    fn indices(self) -> usize {
        3 + 4 * self.records()
    }

    fn counts(self, record: usize) -> (usize, usize) {
        if self.paired() {
            (3, 1)
        } else {
            GROUPS[record]
        }
    }

    fn range_slot(self) -> usize {
        A + if self.geometry_register() == 2 || matches!(self, Self::Wind) {
            58
        } else {
            86
        }
    }
}

struct Program {
    ids: &'static [&'static str],
    kind: Kind,
    original: &'static str,
    pins: &'static [(Variant, &'static str)],
    attributes: (u32, &'static str),
}

// Identical siblings share code. The separate audit compares every short
// ID and binding digest before exporting one instance of each binary.
const PROGRAMS: &[Program] = &[
    Program {
        ids: &["ff2afa5e9a460ff0"],
        kind: Kind::Wind,
        original: "800a6c92f87840321dbdd061df8642329118f3bc7c0d372c04e50bcf67b125f3",
        pins: &[(
            Variant::Wind,
            "fb433edb8019c700c0f77dd8b19f09dac27ab4fe2a6141280d430852d3ea4ffe",
        )],
        attributes: (
            3,
            "81ab4ba8eb6ba329ecac59fa5c8bf8c3f3f2ad58e8e261d1d4bfb0e37d263358",
        ),
    },
    Program {
        ids: &["9b330a4c15bc3e97"],
        kind: Kind::Wind,
        original: "0ac5cd1f93a624f630d71afe405d1b4903228e95780cb637d83df24f0eec0066",
        pins: &[(
            Variant::Wind,
            "2ba031115956eac01671731da1478754d5e5d5c1b029362a035c6bc0da86e3f9",
        )],
        attributes: (
            3,
            "81ab4ba8eb6ba329ecac59fa5c8bf8c3f3f2ad58e8e261d1d4bfb0e37d263358",
        ),
    },
    Program {
        ids: &["cf43bdbfc75c9296", "fd3e058909945af2"],
        kind: Kind::Transform,
        original: "5ba82efd4ca5162d5cfb7157781228ab638ac95e930f25ccc3e91f596093ea7e",
        pins: &[
            (
                Variant::Counts,
                "3364df28f1d329701532c66541a22c7ff05439719d1fb5c718b26aef5ae6a628",
            ),
            (
                Variant::Exports,
                "df79004c3ba09b365401786c1aa246fd2ceabbaf509891a010145a5c310c34c8",
            ),
        ],
        attributes: (
            9,
            "007a635cfd79bb55612a39ba130a715c97883d26a29e7c4c4564f25de780b8fe",
        ),
    },
    Program {
        ids: &["53a2a19cf91c6088"],
        kind: Kind::Transform,
        original: "caa160461e27a69c9a4d57c574f4e8b4696f4aa206a45a3c6f5decc532036955",
        pins: &[
            (
                Variant::Counts,
                "0c3dd48b12082c86919fc8dc9f9c3d3a597f14b6cffe227aff0cc189c00bc1ab",
            ),
            (
                Variant::Exports,
                "dd95ef0e2e7bca34561282d7b9cdad46943c0ddf1f2fe7962a8be95245cae191",
            ),
        ],
        attributes: (
            10,
            "1a63f47fa9a9b362ddb4f222edb545d55a9c065ea5937569d46181c34c313ed9",
        ),
    },
    Program {
        ids: &["b7a81f5b96f4ca93", "b960b305bfb04b24", "ecfe2f8317bda619"],
        kind: Kind::Transform,
        original: "6da0de5b3557f27561623680a17646313e43ff4fd9d5faee58172888256c0e1c",
        pins: &[
            (
                Variant::Counts,
                "0b72ab6dd3886f77c3c6312f40e7e8c33499f9c799ea0a083647cc4041f273f1",
            ),
            (
                Variant::Exports,
                "dd061de84fe7685971a9426de5b1519a0cdb228a337e35f1ac7ff81834278d34",
            ),
        ],
        attributes: (
            8,
            "9651ef53434bfa1f2f36b24a62add5cad517385a591a209df1e10d935054b02f",
        ),
    },
    Program {
        ids: &["ea2eadde55090b27", "3c067b199b10fea2", "bb25605bfaf62070"],
        kind: Kind::Transform,
        original: "4c5bb46bb45e2f1e79440baae9d200527637395d7eeb17e7e6eb24990de87889",
        pins: &[
            (
                Variant::Counts,
                "d4945b0596552818242173339e354245700c76166960f957bb06dc05e4b2693a",
            ),
            (
                Variant::Exports,
                "7711e7e6f1a35bd08497f96afb47547b1324ff47134ae17a6ce8988136f8231c",
            ),
        ],
        attributes: (
            14,
            "45475b01dd25320e71283b82e70e6dbd81e840bffdbe88bfd219394c750eb28e",
        ),
    },
    Program {
        ids: &["649aa1b64998a5f2"],
        kind: Kind::Glass,
        original: "296edd1bf2c781563cd6d42794d8f5fdfb50bfba6b49de884572c05f512d6540",
        pins: &[
            (
                Variant::Counts,
                "d158894f13999176ea9cf5b8779efa84a205f6b1917b00ca4985681c623aac7d",
            ),
            (
                Variant::Exports,
                "eb86fbe895c5aed4e8488eb0f40823a7a38f0ee42a4a0852c15c956759306bd1",
            ),
        ],
        attributes: (
            10,
            "a98e480cf331d4f91077b7e066a30343766c70064bacea382e6aa0a0b757357f",
        ),
    },
    Program {
        ids: &["5bd95fdec765c0d6"],
        kind: Kind::Skin,
        original: "4faa6f362317dfe06b058615e49fa309a55a07cb1bf7905a8241e7e60641884a",
        pins: &[
            (
                Variant::Counts,
                "5ec7f516d4a24bd86d6fab1427ca72ed6c031e717271b56a6f405fdd1e191112",
            ),
            (
                Variant::Exports,
                "0c9c04dd3d9a49ffc38e46301ef74e2350b529b9f5fe5709adf9990c32613d32",
            ),
        ],
        attributes: (
            19,
            "717a5b28051a9878a599b61493f9093fcd1f7bd5f62a3207564eeba55508b5a1",
        ),
    },
    Program {
        ids: &["ef5409053e14aa82", "3595cb5d04957f19"],
        kind: Kind::SkinAlt,
        original: "44b80345aea39578edb21eac37889603b2b0f536495822b4cec4fe63e453b004",
        pins: &[
            (
                Variant::Counts,
                "fdd2a79f8694bddcb396df02e45a57d473a61d99a140960bca358bd8d350c7e9",
            ),
            (
                Variant::Exports,
                "2a0b8a5a40d45b4c9fb6de234c0b6801471ba14a8e478afdd777cde2fd758271",
            ),
        ],
        attributes: (
            20,
            "8ec58ee2b5ff07b7cc63354cd6a86aef49cf2b4fb9a662dde0c08eb6e32bf38f",
        ),
    },
    Program {
        ids: &["02df3d73364d5969"],
        kind: Kind::Transform,
        original: "1e0dd425d5fc2b401e6fd8b2f492b53c7d99ec72f114431c2298e2d218d43bfd",
        pins: &[(
            Variant::Extended,
            "cb7b2326c6d198075d1e856cf5635fc9bad777379ec4eb351c661b79707167c6",
        )],
        attributes: (
            1,
            "f0a16f5ec0d445d612d90f17dfb49f76b95e4a04ba0cea358bd4974bfa707b30",
        ),
    },
    Program {
        ids: &["0a2ea81ca59d6510"],
        kind: Kind::Weighted,
        original: "8848da5e7e4b9c50ed999a95b6e31946d537319c054b913868071392bc495064",
        pins: &[(
            Variant::Extended,
            "72b17fa48b7d921802c999e7889463053c9fee08cfcb2a76df8a80b1f9f6e02f",
        )],
        attributes: (
            16,
            "3022d117ef62dad7e5e46babaceb5e0bcee2de6d0326adf1dfe55996bb0eba6e",
        ),
    },
    Program {
        ids: &["29f7805ffefc2e63"],
        kind: Kind::Weighted,
        original: "ec0a84731c2de962f29bd00db18edef161fd5d399912e2a071de6320bb043863",
        pins: &[(
            Variant::Extended,
            "69d425f3ed23812ad65f560644c8869d53e034fdec5dcfe0b3b542006690daab",
        )],
        attributes: (
            16,
            "3022d117ef62dad7e5e46babaceb5e0bcee2de6d0326adf1dfe55996bb0eba6e",
        ),
    },
    Program {
        ids: &["30332cf87c4e0eae"],
        kind: Kind::Transform,
        original: "0259c74e97f74e542738060adedc2f302e42baa07c8c0d9101b29522f509f01d",
        pins: &[(
            Variant::Extended,
            "ad81b31bbb64bac332496c229a2ee826cfeb7a0f9c1b08621c95719ded054a8f",
        )],
        attributes: (
            1,
            "f0a16f5ec0d445d612d90f17dfb49f76b95e4a04ba0cea358bd4974bfa707b30",
        ),
    },
    Program {
        ids: &["377b1b521f53dee9"],
        kind: Kind::WeightedCascade,
        original: "4bddc5be0d38a6c5eb72058d19c341503065941bc9a86527fa76d559efc603cf",
        pins: &[(
            Variant::Extended,
            "f0c695998a92fddfc29aa35f5e73607c6ad6e6862a6267f465aa800924233a07",
        )],
        attributes: (
            2,
            "2f5e30fb4ae3bc0a190d96c300657b5bd33831e9961b662118315f6fbc97c1b2",
        ),
    },
    Program {
        ids: &["792314eae4f7da77"],
        kind: Kind::Transform,
        original: "f33fbb83cb4e8dc7c1e196c1ce955dbed8e7a38c3aa93379e415288b4ba3a11f",
        pins: &[(
            Variant::Extended,
            "59bf7e19898d001e0892a9412a0e6efcd44b63cb439c37897c95531551318c74",
        )],
        attributes: (
            18,
            "2965bc16dc173522ce7fee1d5c89dc180c9218803d117a4890530f6397315ae3",
        ),
    },
    Program {
        ids: &["db875f50a166bd91"],
        kind: Kind::Depth,
        original: "e33a9bc21b0448979accc5d2d6d9e474f201ceb41fe84329e22428e3cb265b01",
        pins: &[(
            Variant::Extended,
            "557a7adbe0609ba2b7a1b9b1ca2ffb8c0bb5ec3042b1ce75ad3b453b8b695d6f",
        )],
        attributes: (
            1,
            "f0a16f5ec0d445d612d90f17dfb49f76b95e4a04ba0cea358bd4974bfa707b30",
        ),
    },
    Program {
        ids: &["e2bfb4680f41ceec"],
        kind: Kind::Cascade,
        original: "d11d1be485d0bfc364d5be981b93122cf32f3a4e85d4ec17ed51d017bbe998be",
        pins: &[(
            Variant::Extended,
            "0378fa2bf9fa63e866bbf7b22f5b17c2ceb73c05eea1a528421507d942aced37",
        )],
        attributes: (
            3,
            "81ab4ba8eb6ba329ecac59fa5c8bf8c3f3f2ad58e8e261d1d4bfb0e37d263358",
        ),
    },
    Program {
        ids: &["0f50af1be3633c5d"],
        kind: Kind::PairedCascade,
        original: "ead886ff092d9cb020b077034ec7488ea751af655f38f3362970fceac9559443",
        pins: &[(
            Variant::Indices,
            "e108a93bd49e3d81dd93f2b014050427ae1768289c2973b89d33a97ddce56f33",
        )],
        attributes: (
            3,
            "81ab4ba8eb6ba329ecac59fa5c8bf8c3f3f2ad58e8e261d1d4bfb0e37d263358",
        ),
    },
    Program {
        ids: &["3a087a87f2a2ad3c"],
        kind: Kind::PairedMaterial,
        original: "e20d1d4a878627269394ba6a6f13d634cc768977fe57ea5327d4190f41c08a9e",
        pins: &[(
            Variant::Indices,
            "5dde852963deed023f2d4deec5486827d2e8a315b044f9f91ba0c450f87aba9b",
        )],
        attributes: (
            7,
            "92e4f34d72735ef7a10be0c6506da195cbf47fc0d1b4d63d66afff09301ae877",
        ),
    },
    Program {
        ids: &["41746154e1045330"],
        kind: Kind::PairedMaterial,
        original: "6649f5f5a8b01b91984a45d91eae4ac17f23338e650790d0b6aa3ab8496c0423",
        pins: &[(
            Variant::Indices,
            "dc32e7f89c45a4333aee51ac87c9635f9b1e57a73d119489a2f7ec8962af86fe",
        )],
        attributes: (
            6,
            "a5f3d10919f6d28c98ff344200e28773c95b20f1aef63268e761a8000e9289ee",
        ),
    },
    Program {
        ids: &["8ded0d53f8c51e1f"],
        kind: Kind::PairedDepth,
        original: "60dab4fc4be7091f42d7f3dc0a3bf7a288ec5ac6344dad58ff867325e8c513ee",
        pins: &[(
            Variant::Indices,
            "0faee686ff8319fca9829b69ab84623a21b1c9ec66d5bc4513a6a8d9a3a58cee",
        )],
        attributes: (
            3,
            "81ab4ba8eb6ba329ecac59fa5c8bf8c3f3f2ad58e8e261d1d4bfb0e37d263358",
        ),
    },
    Program {
        ids: &["8f690b0f5dbbce02"],
        kind: Kind::PairedMaterial,
        original: "d3d7434d8984e837161a32cfcdc512077a9bccab2e0937cdf8a707bfaf51d4b7",
        pins: &[(
            Variant::Indices,
            "899f3e7ffd4f37d8f56f805babfede33af248177a7fa35b30a7f7d5bfb9db2f1",
        )],
        attributes: (
            8,
            "3a3b1552edbfa9060f23e550a08e9ffa7584c599f49e71edd161333b9d19f41f",
        ),
    },
    Program {
        ids: &["9bfc2a16c35cb95b"],
        kind: Kind::PairedMaterial,
        original: "a8111b6b307e8fd75a9b6a853d0591d6f5d0e925d9225caab2bd433cf00801e9",
        pins: &[(
            Variant::Indices,
            "de4329fc87327e162594397b42b0764b0c094135857e11ba83b836288c662f2f",
        )],
        attributes: (
            10,
            "fd7735e223fc84d35bacb61b15fb5e30e3ab7ba8a3f7396040e30c3bd47ee448",
        ),
    },
    Program {
        ids: &["f2d1a68dd8578797"],
        kind: Kind::PairedDepth,
        original: "bdb197b6fb8f5b3187bc9cf6635677f9dda3e02405227f3e7a928ae50723729b",
        pins: &[(
            Variant::Indices,
            "5494958644e892b00fe31c2c1c959dc5e85e3dcecbf82b60d15995ea70448315",
        )],
        attributes: (
            2,
            "d36c35c52d2afa85be74c4ba0c2db2a5fa57a0905986eeb3ca5a59ce483c67d8",
        ),
    },
];

#[derive(Default)]
struct Input(BTreeMap<usize, Vec<u32>>);

impl Input {
    fn slot(&mut self, i: usize) -> &mut [u32] {
        self.0.entry(i).or_insert_with(|| vec![0; WORDS])
    }

    fn floats(&mut self, i: usize, values: &[(usize, f32)]) {
        let words = self.slot(i);
        for &(byte, value) in values {
            words[byte / 4] = value.to_bits();
        }
    }

    fn new(kind: Kind) -> Self {
        let mut input = Self::default();
        // No inline addresses, dynamic aliases or shifted views. Every
        // descriptor is initialized. Unused slots share a real zero SRV.
        input.slot(ZERO);
        input.slot(SHIFTS);
        for (slot, word) in input.slot(TABLE)[..SLOTS].iter_mut().enumerate() {
            *word = slot as u32;
        }
        let header = input.slot(kind.header());
        let per_group = kind.records() / GROUPS.len();
        let indices = kind.indices();
        header[0] = kind.records() as u32;
        header[1] = CAPACITY as u32;
        for g in 0..kind.records() {
            let (v, p) = kind.counts(g);
            let base = CAPACITY / kind.records() * g;
            header[3 + g * 4] = ((v - 1) | ((p - 1) << 7)) as u32;
            header[4 + g * 4] = (base | (base << 16)) as u32;
            if g < per_group {
                continue;
            }
            // The last three valid vertex lanes form one triangle. Repeat
            // it p times to expose primitive count drift via occlusion.
            let tri = (v - 3) | ((v - 2) << 7) | ((v - 1) << 14);
            header[indices + base..indices + base + p].fill(tri as u32);
            let corners = if g + per_group >= kind.records() {
                [3, 2, 1]
            } else {
                [0, 1, 2]
            };
            for (i, corner) in corners.into_iter().enumerate() {
                let index = base + v - 3 + i;
                header[indices + CAPACITY + index / 2] |= corner << (16 * (index % 2));
            }
        }
        // Stream 0 is at byte 1024, stride 8. One bit each for x and y
        // suffices. The remaining streams are zero with zero stride.
        let geometry = input.slot(GEOMETRY);
        geometry[0] = (1024 << 7) | (8 << 3);
        for (i, corner) in [0, 1, 256, 257].into_iter().enumerate() {
            geometry[256 + 2 * i] = corner;
        }
        if kind.weighted() {
            // One unit UNORM8 weight and bone zero. The ff2a wind program
            // consumes the same stream as the weighted cascade fixture.
            geometry[1..16].fill(3072 << 7);
            geometry[6] = 2048 << 7;
            geometry[2048 / 4] = 255;
        }
        input.floats(
            GEOMETRY,
            &[(96, -0.75), (100, -0.75), (112, 1.5), (116, 1.5)],
        );
        let projection = [(352, 1.), (372, 1.), (408, 0.5), (412, 1.)];
        match kind {
            Kind::PairedDepth | Kind::PairedCascade | Kind::PairedMaterial | Kind::Wind => {
                // Group two meshlets per 128-thread dispatch. The lower
                // 15 bits select direct lookup, the upper field bounds the
                // group. Six vertices and two triangles include nonzero
                // index bases for the second meshlet.
                input.slot(kind.range_slot())[0] = (kind.records() as u32) << 15 | 32767;
                let world = kind.header() - 1;
                let view = match kind {
                    Kind::PairedMaterial => B + 9,
                    Kind::Wind => {
                        // Explicit zero rows keep all three material-derived
                        // texture indices at the 2D texture in descriptor 0.
                        input.slot(A + 48);
                        input.slot(A + 55);
                        input.floats(A + 2, &[(0, 1.), (20, 1.), (40, 1.)]);
                        B + 10
                    }
                    _ => world + 4,
                };
                input.floats(world, &[(16, 1.), (36, 1.)]);
                input.floats(view, &projection);
            }
            Kind::Transform | Kind::Depth | Kind::Cascade => {
                let world = match kind {
                    Kind::Depth => B + 1,
                    Kind::Cascade => B + 3,
                    _ => B + 4,
                };
                input.floats(world, &[(16, 1.), (36, 1.), (56, 0.5), (60, 1.)]);
                input.floats(world + 1, &[(352, 1.), (372, 1.), (392, 1.), (412, 1.)]);
            }
            Kind::Weighted | Kind::WeightedCascade => {
                input.floats(A + 5, &[(0, 1.), (20, 1.), (40, 1.)]);
                if matches!(kind, Kind::Weighted) {
                    input.floats(B + 7, &[(16, 1.), (36, 1.)]);
                    input.floats(B + 9, &projection);
                } else {
                    input.floats(B + 4, &[(16, 1.), (36, 1.)]);
                    input.floats(B + 5, &[(464, 1.), (484, 1.), (520, 0.5), (524, 1.)]);
                }
            }
            Kind::Glass => {
                input.floats(A + 4, &[(0, 1.), (20, 1.), (40, 1.)]);
                input.floats(B + 5, &[(16, 1.), (36, 1.)]);
                input.floats(B + 7, &projection);
            }
            Kind::Skin | Kind::SkinAlt => {
                // The skin transforms consume packed 24-bit [-3,3] positions.
                input.slot(A + 33)[8..16].copy_from_slice(&[
                    0x6000_0000,
                    0x6000,
                    0xa000_0000,
                    0x6000,
                    0x6000_0000,
                    0xa000,
                    0xa000_0000,
                    0xa000,
                ]);
                let (world, view) = if matches!(kind, Kind::Skin) {
                    (7, 10)
                } else {
                    (5, 6)
                };
                input.floats(B + world, &[(0, 1.), (20, 1.), (40, 1.)]);
                input.floats(B + view, &projection);
            }
        }
        input
    }

    fn verify(&self, kind: Kind) -> Result<()> {
        ensure!(self.0.values().all(|v| v.len() == WORDS));
        ensure!(self.0[&SHIFTS].iter().all(|&b| b == 0));
        ensure!(
            self.0[&TABLE][..SLOTS]
                .iter()
                .enumerate()
                .all(|(i, &v)| i == v as usize)
        );
        let h = &self.0[&kind.header()];
        if matches!(kind, Kind::Wind) {
            for i in [A + 48, A + 55, ZERO] {
                ensure!(self.0[&i].iter().all(|&x| x == 0));
            }
            for &i in self.0.keys() {
                ensure!(
                    texture(kind, i).is_none(),
                    "raw and texture alias in slot {i}"
                );
            }
        }
        if kind.weighted() {
            let geo = &self.0[&GEOMETRY];
            for (i, &bits) in geo.iter().enumerate().take(16).skip(1) {
                let bytes = if i == 6 { 2048 } else { 3072 };
                ensure!(bits == bytes << 7);
                let at = bytes as usize / 4;
                ensure!(geo[at] == if i == 6 { 255 } else { 0 });
                ensure!(geo[at + 1..at + 4].iter().all(|&v| v == 0));
            }
        }
        if kind.paired() {
            let range = self.0[&kind.range_slot()][0];
            ensure!(range >> 15 == kind.records() as u32 && range & 32767 == 32767);
        }
        let indices = kind.indices();
        ensure!(h[0] as usize == kind.records() && h[1] as usize == CAPACITY);
        for g in 0..kind.records() {
            let (vertices, primitives) = kind.counts(g);
            let packed = h[3 + 4 * g] as usize;
            let bases = h[4 + 4 * g] as usize;
            let v = 1 + (packed & 127);
            let p = 1 + ((packed >> 7) & 127);
            ensure!((v, p) == (vertices, primitives) && packed >> 14 == 0);
            let (vi, pi) = (bases & 65535, bases >> 16);
            ensure!(vi + v <= CAPACITY && pi + p <= CAPACITY);
            for &triangle in &h[indices + pi..indices + pi + p] {
                for shift in [0, 7, 14] {
                    let index = ((triangle >> shift) & 127) as usize;
                    ensure!(index < v);
                    let pair = h[indices + CAPACITY + (vi + index) / 2];
                    let corner = (pair >> (16 * ((vi + index) % 2))) & 65535;
                    ensure!(corner < 4);
                }
            }
        }
        Ok(())
    }
}

#[test]
fn mesh_world_fixture_has_exact_span_and_live_bytes() {
    for window in [Window::Single, Window::Inline] {
        let mut input = Input::new(Kind::Transform);
        let original = input.0[&WORLD][..WORLD_VIEW.end as usize / 4].to_vec();
        window.stage(&mut input);
        let word = input.0[&TABLE][WORLD];
        let [slot, byte] = WORLD_VIEW.origin.resolve(word).unwrap();
        let slot = slot as usize;
        assert_eq!(window.words(slot) * 4, byte + WORLD_VIEW.end);
        let view = &input.0[&slot][byte as usize / 4..window.words(slot) as usize];
        assert_eq!(view, original);
        assert_eq!(view[56 / 4], 0.5f32.to_bits());
        assert_eq!(input.0[&SHIFTS][slot], 0);
        if window == Window::Inline {
            assert_eq!(slot, INLINE);
            assert_eq!(byte as usize, INLINE_OFFSET);
            assert_eq!(input.0[&SHIFTS].len(), emit::SLOT_STRIDES_COUNT as usize);
            assert!(!input.0.contains_key(&WORLD));
        } else {
            assert_eq!(slot, WORLD);
            assert_eq!(byte, 0);
        }
    }
}

#[test]
fn wind_fixture_binds_each_texture_dimension_without_raw_aliases() -> Result<()> {
    let kind = Kind::Wind;
    let expected = [
        (D3D12_RESOURCE_DIMENSION_TEXTURE1D, &[B + 9][..]),
        (
            D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            &[0, A + 76, A + 94, A + 97, A + 115, A + 117][..],
        ),
        (
            D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            &[A + 71, A + 78, A + 98, A + 105, A + 118][..],
        ),
    ];
    let input = Input::new(kind);
    input.verify(kind)?;
    ensure!(kind.geometry_register() == 3 && kind.header() == B + 4 && kind.range_slot() == A + 58);
    ensure!(input.0[&(B + 3)][4] == 1f32.to_bits());
    ensure!(input.0[&(B + 10)][408 / 4] == 0.5f32.to_bits());
    for (dim, descriptors) in expected {
        let actual: Vec<_> = (0..=ZERO)
            .filter(|&i| texture(kind, i) == Some(dim))
            .collect();
        ensure!(actual == descriptors);
    }
    for i in [A + 48, A + 55, A + 71, B + 9] {
        let mut input = Input::new(kind);
        input.slot(i)[0] = 1;
        ensure!(input.verify(kind).is_err());
    }
    Ok(())
}

#[test]
fn mesh_header_ranges_and_initialized_indices() -> Result<()> {
    for p in PROGRAMS {
        let kind = p.kind;
        let mut input = Input::new(kind);
        input.verify(kind)?;
        input.slot(kind.header())[kind.indices()] = kind.counts(0).0 as u32;
        ensure!(
            input.verify(kind).is_err(),
            "accepted an out-of-range vertex"
        );
        if kind.paired() {
            let mut input = Input::new(kind);
            input.slot(kind.range_slot())[0] = 0;
            ensure!(input.verify(kind).is_err(), "accepted an empty group range");
        }
        if kind.weighted() {
            let mut input = Input::new(kind);
            input.slot(GEOMETRY)[6] = (WORDS as u32 * 4) << 7;
            ensure!(
                input.verify(kind).is_err(),
                "accepted an invalid weight stream"
            );
        }
    }
    Ok(())
}

fn signature(
    d: &ID3D12Device,
    colour: bool,
    kind: Kind,
    constants: bool,
) -> Result<ID3D12RootSignature> {
    let register = kind.geometry_register();
    // Several programs retain the optional t255 declaration in their signed
    // resource metadata. Supply a valid zeroed raw SRV for that slot too.
    let ranges = [252, 253, 255, register].map(|slot| D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: slot,
        RegisterSpace: 1,
        OffsetInDescriptorsFromTableStart: match slot {
            252 => TABLE,
            253 => SHIFTS,
            255 => ZERO,
            _ => GEOMETRY,
        } as u32,
    });
    let mut params = vec![
        root_param_constants(0, 16),
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: ranges.len() as u32,
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    if colour {
        // The synthetic PS selects one complete semantic per draw.
        params.push(root_param_constants(1, 1));
    }
    if constants {
        params.push(D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: emit::CONSTANT_SRV.into(),
                    RegisterSpace: emit::ROOT_CBV_SPACE,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_MESH,
        });
    }
    // In addition to heap samplers 64..67 both wind programs sample
    // one-texel resources through the mesh-only static s0 binding.
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        MaxLOD: f32::MAX,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_MESH,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumStaticSamplers: u32::from(matches!(kind, Kind::Wind)),
        pStaticSamplers: &sampler,
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
            | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
        ..Default::default()
    };
    // SAFETY: parameter storage lives through serialization and the
    // serialized blob through CreateRootSignature.
    unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.context("signature blob")?;
        Ok(d.CreateRootSignature(
            0,
            std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()),
        )?)
    }
}

fn pipeline(
    d: &ID3D12Device,
    root: &ID3D12RootSignature,
    bytes: &[u8],
    pixel: Option<&[u8]>,
) -> Result<ID3D12PipelineState> {
    #[repr(C, align(8))]
    struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);
    #[repr(C)]
    struct State {
        root: Sub<*mut std::ffi::c_void>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        rt: Sub<D3D12_RT_FORMAT_ARRAY>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC>,
        format: Sub<DXGI_FORMAT>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    }
    let face = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
    };
    let mut rt = D3D12_RT_FORMAT_ARRAY::default();
    let mut ps = D3D12_SHADER_BYTECODE::default();
    if let Some(bytes) = pixel {
        ps.pShaderBytecode = bytes.as_ptr().cast();
        ps.BytecodeLength = bytes.len();
        rt.NumRenderTargets = 1;
        rt.RTFormats[0] = DXGI_FORMAT_R32G32B32A32_UINT;
    }
    let mut stream = State {
        root: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
            root.as_raw(),
        ),
        ms: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,
            D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
        ),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
        rt: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            rt,
        ),
        raster: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
        ),
        depth: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
            D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
                FrontFace: face,
                BackFace: face,
                ..Default::default()
            },
        ),
        format: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
            DXGI_FORMAT_D32_FLOAT,
        ),
        topology: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        ),
    };
    // SAFETY: all subobjects and borrowed pointers remain live through PSO creation.
    unsafe {
        Ok(d.cast::<ID3D12Device2>()?
            .CreatePipelineState(&D3D12_PIPELINE_STATE_STREAM_DESC {
                SizeInBytes: size_of::<State>(),
                pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
            })?)
    }
}

// Wind reads all three dimensions in one mesh. Keep the guest descriptor
// addresses identical and the zero material index bound to a valid 2D SRV.
fn texture(kind: Kind, slot: usize) -> Option<D3D12_RESOURCE_DIMENSION> {
    if matches!(kind, Kind::Wind) {
        if slot == B + 9 {
            return Some(D3D12_RESOURCE_DIMENSION_TEXTURE1D);
        }
        if matches!(slot.checked_sub(A), Some(71 | 78 | 98 | 105 | 118)) {
            return Some(D3D12_RESOURCE_DIMENSION_TEXTURE3D);
        }
        if slot == 0 || matches!(slot.checked_sub(A), Some(76 | 94 | 97 | 115 | 117)) {
            return Some(D3D12_RESOURCE_DIMENSION_TEXTURE2D);
        }
        return None;
    }
    (slot == 0).then_some(if matches!(kind, Kind::Glass) {
        D3D12_RESOURCE_DIMENSION_TEXTURE2D
    } else {
        D3D12_RESOURCE_DIMENSION_TEXTURE1D
    })
}

// Actual one-texel resources keep GetDimensions and explicit-LOD reads defined.
fn black(d: &ID3D12Device, dimension: D3D12_RESOURCE_DIMENSION) -> Result<Surface> {
    let mut texture = None;
    let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    // SAFETY: single mip, slice, plane and texel.
    unsafe {
        d.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: dimension,
                Format: format,
                Width: 1,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut texture,
        )?;
    }
    Ok(Surface {
        texture: texture.context("black texture")?,
        footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: format,
            Width: 1,
            Height: 1,
            Depth: 1,
            RowPitch: 256,
        },
    })
}

struct Bindings {
    upload: ID3D12Resource,
    images: Vec<(D3D12_RESOURCE_DIMENSION, Surface)>,
    zero_offset: usize,
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    constant: Option<u64>,
    indirect: Option<(ID3D12CommandSignature, u64)>,
}

fn bindings(h: &Host, kind: Kind, window: Window) -> Result<Bindings> {
    let mut input = Input::new(kind);
    input.verify(kind)?;
    if window.active() {
        ensure!(matches!(kind, Kind::Transform));
        window.stage(&mut input);
    }
    let d = &h.device;
    let mut images = Vec::new();
    let mut offsets = BTreeMap::new();
    let mut data = Vec::new();
    for (i, words) in input.0 {
        offsets.insert(i, data.len());
        data.extend(words);
    }
    let zero = offsets[&ZERO];
    // Exercise the same single-argument indirect signature as the game.
    // Its records cannot alter the b0, t252, t253 or t225 bindings.
    let indirect = if window == Window::Inline {
        let signature = crate::draw::mesh_replay_signature().context("mesh indirect signature")?;
        let offset = data.len() as u64 * 4;
        for groups in 1..=GROUPS.len() {
            data.extend([groups as u32, 1, 1]);
        }
        Some((signature, offset))
    } else {
        None
    };
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (4 * data.len()) as u64)
        .context("mesh inputs")?;
    // SAFETY: initialized, disjoint upload ranges. The world SRV ends
    // exactly at the final vector, and the inline shift table includes
    // its final clamped entry. Each range fits in the upload allocation.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let constant = if window.active() {
            let base = upload.GetGPUVirtualAddress();
            let word = data[offsets[&TABLE] + WORLD];
            let address = super::mesh_constants::address(WORLD_VIEW, word, |index| {
                let slot = index as usize;
                let offset = offsets.get(&slot)?;
                let shift = *data.get(offsets[&SHIFTS] + slot)?;
                Some((
                    base + *offset as u64 * 4,
                    u64::from(window.words(slot)) * 4,
                    shift,
                ))
            })
            .context("mesh fixture rejected the complete world window")?;
            let at = if window == Window::Inline {
                offsets[&INLINE] * 4 + INLINE_OFFSET
            } else {
                offsets[&WORLD] * 4
            };
            ensure!(address == base + at as u64);
            // An in-bounds, deliberately wrong root must change the image.
            Some(if window == Window::ZeroControl {
                base + zero as u64 * 4
            } else {
                address
            })
        } else {
            None
        };
        let heap = |ty, count| {
            d.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: ty,
                NumDescriptors: count,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        };
        let view_kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let inline = (window == Window::Inline).then_some(INLINE);
        let views = heap(view_kind, (inline.unwrap_or(ZERO) + 1) as u32)?;
        let start = views.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = d.GetDescriptorHandleIncrementSize(view_kind) as usize;
        for i in (0..=ZERO).chain(inline) {
            let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start + stride * i,
            };
            if let Some(dimension) = texture(kind, i) {
                if !images.iter().any(|(dim, _)| *dim == dimension) {
                    images.push((dimension, black(d, dimension)?));
                }
                let (_, image) = images.iter().find(|(dim, _)| *dim == dimension).unwrap();
                d.CreateShaderResourceView(&image.texture, None, at);
                continue;
            }
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: offsets.get(&i).copied().unwrap_or(zero) as u64,
                        NumElements: window.words(i),
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            d.CreateShaderResourceView(&upload, Some(&desc), at);
        }
        let sampler_kind = D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER;
        let samplers = heap(sampler_kind, 128)?;
        let start = samplers.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = d.GetDescriptorHandleIncrementSize(sampler_kind) as usize;
        let sampler = D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        for i in 0..128 {
            d.CreateSampler(
                &sampler,
                D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: start + stride * i,
                },
            );
        }
        Ok(Bindings {
            upload,
            images,
            zero_offset: zero * 4,
            views,
            samplers,
            constant,
            indirect,
        })
    }
}

type Statistics = D3D12_QUERY_DATA_PIPELINE_STATISTICS1;
const DRAWS: usize = 2 * GROUPS.len();
const STATS: usize = DRAWS * PIXELS * 4;
const SAMPLES: usize = STATS + DRAWS * size_of::<Statistics>();
const BYTES: usize = SAMPLES + DRAWS * 8;
const RGBA: usize = PIXELS * 16;
const CLEAR: [u32; 4] = [13, 17, 19, 23];

fn queries(device: &ID3D12Device, kind: D3D12_QUERY_HEAP_TYPE) -> Result<ID3D12QueryHeap> {
    let mut result = None;
    // SAFETY: one matching query slot for every bracketed draw.
    unsafe {
        device.CreateQueryHeap(
            &D3D12_QUERY_HEAP_DESC {
                Type: kind,
                Count: DRAWS as u32,
                NodeMask: 0,
            },
            &mut result,
        )?;
    }
    result.context("query heap")
}

fn draw(
    h: &Host,
    root: &ID3D12RootSignature,
    states: &[ID3D12PipelineState; 2],
    kind: Kind,
    attribute: Option<u32>,
    window: Window,
) -> Result<Vec<u8>> {
    let d = &h.device;
    let list = h.new_list()?;
    let l = &list.list;
    let source = bindings(h, kind, window)?;
    let mut depth = Surface::with_format(
        d,
        W as u32,
        W as u32,
        DXGI_FORMAT_D32_FLOAT,
        4,
        D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    )?;
    let stats = queries(d, D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1)?;
    let samples = queries(d, D3D12_QUERY_HEAP_TYPE_OCCLUSION)?;
    let colour = if attribute.is_some() {
        let target = Surface::with_format(
            d,
            W as u32,
            W as u32,
            DXGI_FORMAT_R32G32B32A32_UINT,
            16,
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        )?;
        ensure!(target.bytes() == RGBA);
        Some(target)
    } else {
        None
    };
    let first = if colour.is_some() { DRAWS * RGBA } else { 0 };
    let size = first + BYTES;
    let back = h
        .read_back_buffer(Pool::ReadBack, size as u64)
        .context("mesh readback")?;
    let stats_kind = D3D12_QUERY_TYPE_PIPELINE_STATISTICS1;
    let samples_kind = D3D12_QUERY_TYPE_OCCLUSION;
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let write = D3D12_RESOURCE_STATE_DEPTH_WRITE;
    let mut constants = [0u32; 16];
    constants[8..11].copy_from_slice(&[A, B, C].map(|slot| (slot * 32) as u32));
    if kind.paired() {
        let slot = if kind.geometry_register() == 2 {
            12
        } else {
            13
        };
        constants[slot] = 0x3800_0000;
    }
    // SAFETY: all root data, descriptors, input resources, queries and PSOs
    // stay live through the queue fence. The D32 copy covers an entire
    // plane and has a hardware-verified extent and pitch.
    unsafe {
        let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0;
        d.GetCopyableFootprints(
            &depth.texture.GetDesc(),
            0,
            1,
            0,
            Some(&mut layout),
            None,
            None,
            Some(&mut total),
        );
        ensure!(
            layout.Offset == 0
                && layout.Footprint.RowPitch == (W * 4) as u32
                && total == (4 * PIXELS) as u64
        );
        depth.footprint = layout.Footprint;
        for (_, image) in &source.images {
            l.CopyTextureRegion(
                &image.location(),
                0,
                0,
                0,
                &image.buffer(&source.upload, source.zero_offset),
                None,
            );
            l.ResourceBarrier(&[transition(
                &image.texture,
                dst,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        l.SetDescriptorHeaps(&[Some(source.views.clone()), Some(source.samplers.clone())]);
        l.SetGraphicsRootSignature(root);
        l.SetGraphicsRoot32BitConstants(0, 16, constants.as_ptr().cast(), 0);
        l.SetGraphicsRootDescriptorTable(1, source.views.GetGPUDescriptorHandleForHeapStart());
        if let Some(attr) = attribute {
            l.SetGraphicsRoot32BitConstant(2, attr, 0);
        }
        l.RSSetViewports(&[D3D12_VIEWPORT {
            Width: W as f32,
            Height: W as f32,
            MaxDepth: 1.,
            ..Default::default()
        }]);
        l.RSSetScissorRects(&[RECT {
            left: 0,
            top: 0,
            right: W as i32,
            bottom: W as i32,
        }]);
        let dsv = h.dsv(&depth.texture, None);
        let rtv = colour.as_ref().map(|c| h.rtv(0, Some(&c.texture), None));
        let render = D3D12_RESOURCE_STATE_RENDER_TARGET;
        // Issue A B B A with a different number of groups per pair.
        // Each query, result and copy still belongs to its own original
        // index. Reissue the raw address even on the second B.
        let retain = source.constant.is_some() && super::mesh_constants::retain();
        let mut bound = 0;
        let mut switches = 0;
        for step in 0..DRAWS {
            let i = if retain { step ^ ((step >> 1) & 1) } else { step };
            l.ResourceBarrier(&[transition(
                &depth.texture,
                if i == 0 { dst } else { src },
                write,
            )]);
            l.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 1., 0, None);
            if let (Some(c), Some(view)) = (&colour, rtv) {
                l.ResourceBarrier(&[transition(
                    &c.texture,
                    if i == 0 { dst } else { src },
                    render,
                )]);
                l.ClearRenderTargetView(view, &CLEAR.map(|v| v as f32), None);
                l.OMSetRenderTargets(1, Some(&view), false, Some(&dsv));
            } else {
                l.OMSetRenderTargets(0, None, false, Some(&dsv));
            }
            let selected = states[i % 2].as_raw() as usize;
            if crate::draw::program_updates(bound, selected, None, None).0 {
                l.SetPipelineState(&states[i % 2]);
                bound = selected;
                switches += 1;
            }
            if let Some(root) = source.constant
                && i % 2 == 1
            {
                l.SetGraphicsRootShaderResourceView(2 + u32::from(attribute.is_some()), root);
            }
            l.BeginQuery(&stats, stats_kind, i as u32);
            l.BeginQuery(&samples, samples_kind, i as u32);
            if let Some((signature, at)) = &source.indirect {
                l.ExecuteIndirect(
                    signature,
                    1,
                    &source.upload,
                    *at + (i / 2) as u64 * 12,
                    None::<&ID3D12Resource>,
                    0,
                );
            } else {
                list.list7.DispatchMesh((i / 2 + 1) as u32, 1, 1);
            }
            l.EndQuery(&samples, samples_kind, i as u32);
            l.EndQuery(&stats, stats_kind, i as u32);
            l.OMSetRenderTargets(0, None, false, None);
            if let Some(c) = &colour {
                l.ResourceBarrier(&[transition(&c.texture, render, src)]);
                l.CopyTextureRegion(&c.buffer(&back, i * RGBA), 0, 0, 0, &c.location(), None);
            }
            l.ResourceBarrier(&[transition(&depth.texture, write, src)]);
            l.CopyTextureRegion(
                &depth.buffer(&back, first + i * PIXELS * 4),
                0,
                0,
                0,
                &depth.location(),
                None,
            );
        }
        if retain {
            ensure!(switches == 1 + DRAWS / 2, "expected retained PSO, got {switches} switches");
        }
        l.ResolveQueryData(
            &stats,
            stats_kind,
            0,
            DRAWS as u32,
            &back,
            (first + STATS) as u64,
        );
        l.ResolveQueryData(
            &samples,
            samples_kind,
            0,
            DRAWS as u32,
            &back,
            (first + SAMPLES) as u64,
        );
        list.close();
        h.execute(&[&list]);
        d.GetDeviceRemovedReason()?;
        let mut p = std::ptr::null_mut();
        back.Map(0, None, Some(&mut p))?;
        let bytes = std::slice::from_raw_parts(p.cast::<u8>(), size).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Counts {
    mesh_threads: u64,
    mesh_primitives: u64,
    clip_in: u64,
    clip_out: u64,
    samples: u64,
}

fn counts(data: &[u8], i: usize) -> Counts {
    let at = STATS + i * size_of::<Statistics>();
    let q = &data[at..at + size_of::<Statistics>()];
    // SAFETY: one complete STATISTICS1 result with u64 counters. The
    // copied readback can be byte aligned.
    let s = unsafe { q.as_ptr().cast::<Statistics>().read_unaligned() };
    let start = SAMPLES + 8 * i;
    Counts {
        mesh_threads: s.MSInvocations,
        mesh_primitives: s.MSPrimitives,
        clip_in: s.CInvocations,
        clip_out: s.CPrimitives,
        samples: u64::from_le_bytes(data[start..start + 8].try_into().unwrap()),
    }
}

fn verify(data: &[u8], kind: Kind) -> Result<Counts> {
    ensure!(data.len() == BYTES);
    let image = |i: usize| &data[i * PIXELS * 4..(i + 1) * PIXELS * 4];
    let mut primitives = 0;
    let mut samples = 0;
    let mut lower = 0;
    for (g, &(_, count)) in GROUPS.iter().enumerate() {
        let count = if kind.paired() { 2 } else { count };
        let i = g * 2;
        let (a, b) = (counts(data, i), counts(data, i + 1));
        ensure!(a == b, "group {g} query mismatch {a:?} vs {b:?}");
        ensure!(image(i) == image(i + 1), "group {g} D32 bits differ");
        primitives += count as u64;
        // MSPrimitives measures output before clipping. The deliberately
        // degenerate first triangle emits no depth or occlusion samples.
        ensure!(
            a.mesh_threads == 128 * (g + 1) as u64 && a.mesh_primitives == primitives,
            "group {g} expected {primitives} emitted primitives, got {a:?}"
        );
        let mut filled = 0;
        for (pixel, bits) in image(i).chunks_exact(4).enumerate() {
            let (x, y) = (pixel % W, pixel / W);
            let depth = u32::from_le_bytes(bits.try_into().unwrap());
            let written = depth == 0.5f32.to_bits();
            ensure!(
                written || depth == 1f32.to_bits(),
                "unexpected depth {depth:08x}"
            );
            filled += u64::from(written);
            let inside = (8..56).contains(&x) && (8..56).contains(&y);
            // The D3D top-left convention assigns the shared diagonal to
            // exactly one half. Check all other pixels independently.
            if !inside || x != y || g == 0 || g + 1 == GROUPS.len() {
                let expected = inside && g > 0 && (g + 1 == GROUPS.len() || x < y);
                ensure!(
                    written == expected,
                    "group {g} coverage at {x},{y}: {written}"
                );
            }
        }
        let area = if g == 0 {
            ensure!(filled == 0);
            0
        } else if g + 1 == GROUPS.len() {
            ensure!(filled == 48 * 48, "incomplete square: {filled} pixels");
            48 * 48 - lower
        } else {
            if g == 1 {
                lower = filled;
                ensure!(matches!(lower, 1128 | 1176), "triangle area {lower}");
            }
            ensure!(
                filled == lower && image(i) == image(2),
                "group {g} changed the first half"
            );
            lower
        };
        samples += area * count as u64;
        ensure!(
            a.samples == samples,
            "group {g} expected {samples} passing samples, got {a:?}"
        );
    }
    Ok(counts(data, DRAWS - 1))
}

// Each pinned pixel shader takes exactly the matching vertex signature.
// Its b1 switch writes one selected semantic as uint4, bitcasting float
// components and padding shorter fields with zeros. Comparing one target
// per semantic retains every component, including NaN bits and zero signs.
fn verify_attribute(bytes: &[u8], attribute: u32, kind: Kind) -> Result<Counts> {
    ensure!(bytes.len() == DRAWS * RGBA + BYTES);
    let (rgba, data) = bytes.split_at(DRAWS * RGBA);
    let totals = verify(data, kind)?;
    for group in 0..GROUPS.len() {
        let i = 2 * group;
        let image = &rgba[i * RGBA..(i + 1) * RGBA];
        let trial = &rgba[(i + 1) * RGBA..(i + 2) * RGBA];
        for (p, (a, b)) in image
            .chunks_exact(16)
            .zip(trial.chunks_exact(16))
            .enumerate()
        {
            let (x, y) = (p % W, p / W);
            ensure!(
                a == b,
                "group {group} colour at {x},{y}: {a:02x?} vs {b:02x?}"
            );
            let value = std::array::from_fn(|j| {
                u32::from_le_bytes(a[j * 4..j * 4 + 4].try_into().unwrap())
            });
            let offset = (i * PIXELS + p) * 4;
            let covered = data[offset..offset + 4] == 0.5f32.to_le_bytes();
            ensure!(
                covered == (value != CLEAR),
                "group {group} colour mask at {x},{y}"
            );
            if covered && attribute == 0 {
                let expected = [x as f32 + 0.5, y as f32 + 0.5, 0.5, 1.0];
                ensure!(
                    value == expected.map(f32::to_bits),
                    "group {group} position {x},{y}: {value:08x?}"
                );
            }
        }
    }
    Ok(totals)
}

type Pair = (&'static Program, Vec<u8>, Vec<u8>);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Variant {
    Counts = 1,
    Exports = 2,
    Extended = 3,
    Indices = 4,
    Constants = 5,
    Grouped = 6,
    Wind = 7,
}

// Pin *pairs*, so that an ungrouped control can never pass against an
// allocation + grouped rows companion or vice versa.
const CONSTANT_PAIRS: &[(&str, &str, &str)] = &[
    (
        "cf43bdbfc75c9296",
        "0d195dc4a5dc5a9638d56640e243b834a5e1f63a6109f3877b1af0456ac5e036",
        "fb157f631d8348d5b4c151b5f1b0617cd1cd7c1c85d8d917c564b2c72ff66ec6",
    ),
    (
        "ea2eadde55090b27",
        "a192cdc88fa6880d5189494b549faf6e5e8f806e5bd8396dc8a56e60039d05c2",
        "8421e1b8bad27d65777600374d0b2f34a2ac002df432562d89aaa3aac30f77cb",
    ),
    (
        "cf43bdbfc75c9296",
        "df79004c3ba09b365401786c1aa246fd2ceabbaf509891a010145a5c310c34c8",
        "4ddf271d34df1b3885a8e577c965d7a0474a1540556a02d397017cce285e5139",
    ),
    (
        "ea2eadde55090b27",
        "7711e7e6f1a35bd08497f96afb47547b1324ff47134ae17a6ce8988136f8231c",
        "6ce6c61d43b241b1181eb54b942e46e82da2a9825077048ce15579103bc68862",
    ),
];

// Compare the earlier allocation directly with the mode 4 index join.
// Its original controls, joined binaries and consumers keep their pins.
fn grouped_files() -> Result<Vec<Pair>> {
    const ADVANCED: &[(&str, &str)] = &[
        (
            "0f50af1be3633c5d",
            "14e8ce9fa787eaaf154330f043703221d00f7c70edddee502e8bc8cfbda9a830",
        ),
        (
            "3a087a87f2a2ad3c",
            "26c5e0e64f5a894287dba7663d7a5bbabe4665e263edae822385ca0496e8cd97",
        ),
        (
            "41746154e1045330",
            "3d2b70934e26c2d566a91474560dea898b03646b9f2259c0fb712dac7e1d9032",
        ),
        (
            "8ded0d53f8c51e1f",
            "f4b4d0b177f8232a16a925ad9ba83ee8a6719ce42bc08b788e5adac92d8e967a",
        ),
        (
            "8f690b0f5dbbce02",
            "6942a7ac121b34df25bfecdf1d42594c1305d4c0fee2c4b5e2dbd6d6d61d6ab4",
        ),
        (
            "9bfc2a16c35cb95b",
            "7103db554bef54f8c064861c08f8c0873faebe11eed17def06a58553223b3517",
        ),
        (
            "f2d1a68dd8578797",
            "c83d6bb7a839b7bbbb66a8652750738c3eb38f85797e007ff6efa96b576f62ca",
        ),
    ];
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_MESH_GROUPED_DIR").context("private grouped exports")?,
    );
    let controls = files(Variant::Indices)?;
    ensure!(controls.len() == ADVANCED.len());
    let mut stages = Vec::new();
    for (p, _, old) in controls {
        let id = p.ids[0];
        let path = dir.join(format!("{id}.5.dxil")).canonicalize()?;
        vint_core::ensure_outside_repo(&path)?;
        let new = fs::read(path)?;
        let digest = blake3::hash(&new).to_hex();
        ensure!(
            ADVANCED.contains(&(id, digest.as_str())),
            "unexpected grouped MS {id}"
        );
        ensure!(old != new, "unchanged grouped MS {id}");
        stages.push((p, old, new));
    }
    Ok(stages)
}

fn files(variant: Variant) -> Result<Vec<Pair>> {
    if variant == Variant::Grouped {
        return grouped_files();
    }
    let env = match variant {
        Variant::Constants => "VINT_NATIVE_MESH_CONSTANT_DIR",
        Variant::Wind => "VINT_NATIVE_MESH_WIND_DIR",
        _ => "VINT_NATIVE_MESH_DIR",
    };
    let dir = PathBuf::from(std::env::var_os(env).context("private mesh exports")?);
    let mut stages = Vec::new();
    for p in PROGRAMS {
        let id = p.ids[0];
        let read = |mode| -> Result<Vec<u8>> {
            let path = dir.join(format!("{id}.{mode}.dxil")).canonicalize()?;
            vint_core::ensure_outside_repo(&path)?;
            Ok(fs::read(path)?)
        };
        let pins: Vec<_> = if variant == Variant::Constants {
            CONSTANT_PAIRS
                .iter()
                .filter(|&&(name, _, _)| id == name)
                .map(|&(_, a, b)| (a, b))
                .collect()
        } else {
            p.pins
                .iter()
                .filter(|&&(mode, _)| mode == variant)
                .map(|&(_, b)| (p.original, b))
                .collect()
        };
        if pins.is_empty() {
            continue;
        }
        let (control, trial) = if variant == Variant::Wind {
            (4, 5)
        } else {
            (0, variant as u8)
        };
        let original = read(control)?;
        let candidate = read(trial)?;
        let old = blake3::hash(&original).to_hex();
        let new = blake3::hash(&candidate).to_hex();
        ensure!(
            pins.contains(&(old.as_str(), new.as_str())),
            "unexpected MS pair {id} mode {}",
            variant as u8
        );
        ensure!(original != candidate, "unchanged MS {id}");
        stages.push((p, original, candidate));
    }
    let expected = match variant {
        Variant::Extended => (8, 8),
        Variant::Indices => (7, 7),
        Variant::Constants | Variant::Wind => (2, 2),
        _ => (7, 13),
    };
    let ids = stages
        .iter()
        .map(|(p, _, _)| variant.ids(p).len())
        .sum::<usize>();
    ensure!((stages.len(), ids) == expected);
    Ok(stages)
}

impl Variant {
    fn ids(self, p: &Program) -> &'static [&'static str] {
        if self == Self::Constants {
            // The SDK audit pins the first input only for this variant.
            &p.ids[..1]
        } else {
            p.ids
        }
    }
}

#[test]
#[ignore = "requires private VINT_NATIVE_MESH_DIR paired signed exports, CPU only"]
fn mesh_program_pins() -> Result<()> {
    for (p, a, b) in files(Variant::Counts)? {
        Input::new(p.kind).verify(p.kind)?;
        println!("mesh {:?} {} -> {} bytes", p.ids, a.len(), b.len());
    }
    Ok(())
}

#[test]
#[ignore = "requires D3D12 mesh statistics and private VINT_NATIVE_MESH_DIR paired signed exports"]
fn mesh_allocation_reference() -> Result<()> {
    compare(Variant::Counts, false)
}

#[test]
#[ignore = "requires D3D12 mesh statistics and private VINT_NATIVE_MESH_DIR paired signed exports"]
fn mesh_exports_reference() -> Result<()> {
    compare(Variant::Exports, false)
}

#[test]
#[ignore = "requires private VINT_NATIVE_MESH_DIR signed pairs and <id>.colour.ps.dxil consumers"]
fn mesh_attributes_reference() -> Result<()> {
    compare(Variant::Counts, true).context("count-only attributes")?;
    compare(Variant::Exports, true).context("early export attributes")
}

#[test]
#[ignore = "requires private VINT_NATIVE_MESH_DIR extended exports and <id>.colour.ps.dxil consumers"]
fn mesh_extended_reference() -> Result<()> {
    compare(Variant::Extended, false).context("additional depth producers")?;
    compare(Variant::Extended, true).context("additional attributes")
}

#[test]
#[ignore = "requires private VINT_NATIVE_MESH_DIR mode 4 exports and <id>.colour.ps.dxil consumers"]
fn mesh_indices_reference() -> Result<()> {
    compare(Variant::Indices, false).context("grouped depth")?;
    compare(Variant::Indices, true).context("grouped attributes")
}

#[test]
#[ignore = "requires VINT_NATIVE_MESH_DIR mode 4 controls and VINT_NATIVE_MESH_GROUPED_DIR mode 5 exports"]
fn mesh_grouped_reference() -> Result<()> {
    compare(Variant::Grouped, false).context("earlier grouped depth")?;
    compare(Variant::Grouped, true).context("earlier grouped attributes")
}

#[test]
#[ignore = "requires VINT_NATIVE_MESH_WIND_DIR modes 4 and 5 and VINT_NATIVE_MESH_DIR pixel consumers"]
fn mesh_wind_reference() -> Result<()> {
    compare(Variant::Wind, false).context("wind depth")?;
    compare(Variant::Wind, true).context("wind attributes")
}

#[test]
#[ignore = "requires private VINT_NATIVE_MESH_CONSTANT_DIR paired exports and VINT_NATIVE_MESH_DIR pixel consumers"]
fn mesh_constants_reference() -> Result<()> {
    for window in [Window::Single, Window::Inline, Window::ZeroControl] {
        compare_window(Variant::Constants, false, window)?;
        if window != Window::ZeroControl {
            compare_window(Variant::Constants, true, window)?;
        }
    }
    Ok(())
}

fn compare(variant: Variant, colour: bool) -> Result<()> {
    compare_window(variant, colour, Window::Ordinary)
}

fn compare_window(variant: Variant, colour: bool, window: Window) -> Result<()> {
    ensure!(window.active() == (variant == Variant::Constants));
    let programs = files(variant)?;
    let h = host().context("D3D12 hardware")?;
    ensure!(h.mesh_shaders(), "mesh shaders required");
    let mut caps = D3D12_FEATURE_DATA_D3D12_OPTIONS9::default();
    // SAFETY: feature query writes its matching structure.
    unsafe {
        h.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS9,
            (&raw mut caps).cast(),
            size_of_val(&caps) as u32,
        )?;
    }
    ensure!(
        caps.MeshShaderPipelineStatsSupported.as_bool(),
        "mesh statistics required"
    );
    let details = || {
        h.log_messages()
            .unwrap_or_else(|| "no D3D12 debug error".to_string())
    };
    for (p, a, b) in programs {
        let ids = variant.ids(p);
        let root = signature(&h.device, colour, p.kind, window.active())
            .with_context(|| format!("mesh {:?} root ({})", p.ids, details()))?;
        let (attributes, pin) = p.attributes;
        let pixel = if colour {
            // Wind has exactly the same SV_Position/TEXCOORD0/COLOR0 as
            // the pinned cascade consumer, including the two-component UV.
            let id = if matches!(p.kind, Kind::Wind) {
                "0f50af1be3633c5d"
            } else {
                p.ids[0]
            };
            let dir = PathBuf::from(
                std::env::var_os("VINT_NATIVE_MESH_DIR").context("private mesh exports")?,
            );
            let path = dir.join(format!("{id}.colour.ps.dxil")).canonicalize()?;
            vint_core::ensure_outside_repo(&path)?;
            let bytes = fs::read(path)?;
            ensure!(
                blake3::hash(&bytes).to_hex().as_str() == pin,
                "unexpected pixel consumer {id}"
            );
            Some(bytes)
        } else {
            None
        };
        let states = [
            pipeline(&h.device, &root, &a, pixel.as_deref())
                .with_context(|| format!("mesh {:?} control PSO ({})", p.ids, details()))?,
            pipeline(&h.device, &root, &b, pixel.as_deref())
                .with_context(|| format!("mesh {:?} candidate PSO ({})", p.ids, details()))?,
        ];
        let repeats = if colour { attributes } else { 1 };
        for semantic in 0..repeats {
            let attr = colour.then_some(semantic);
            let bytes = draw(h, &root, &states, p.kind, attr, window).with_context(|| {
                format!("mesh {ids:?} {window:?} {attr:?} list ({})", details())
            })?;
            if let Some(error) = h.log_messages() {
                anyhow::bail!("mesh {:?} {attr:?} D3D12 error {error}", p.ids);
            }
            if window == Window::ZeroControl {
                let last = (DRAWS - 2) * PIXELS * 4;
                let (control, zero) = bytes[last..STATS].split_at(PIXELS * 4);
                ensure!(
                    control != zero && zero.chunks_exact(4).all(|d| d == 1.0f32.to_le_bytes()),
                    "mesh {ids:?} insensitive to t225"
                );
                println!("mesh {ids:?} zeroed t225 removed coverage as expected");
                continue;
            }
            let totals = if colour {
                verify_attribute(&bytes, semantic, p.kind)
            } else {
                verify(&bytes, p.kind)
            }
            .with_context(|| format!("mesh {ids:?} {window:?} {attr:?}"))?;
            if semantic + 1 == repeats {
                println!(
                    "mesh {ids:?} {window:?} matched ten prefixes, D32, {} semantics, 2304 covered pixels, {totals:?}",
                    if colour { attributes } else { 0 }
                );
            }
        }
    }
    Ok(())
}
