//! The lamps' shadows are read in the layout they were written in.
//!
//! With the lamps' ray traced shadows on High every pass that writes their
//! picture packs a texel: the low 6 bits are the square root of the light, the 2
//! above them how many frames it was gathered over, which the next frame reads
//! back. The lighting programs read the byte as a plain fraction of 255. So a
//! tile whose count is 3 came out light, the one beside it with 0 dark. The
//! passes that write and these programs get the same word of flags, and High is
//! its third bit; now that says how the byte is read. The tiles of one value
//! for all pixels stay as they were: they are no texels, and never packed.

use enginehook_decompiler::clean::{Body, Clean, Compare, Def, Op, Scalar, Stmt, Ty, Value, What};
use enginehook_decompiler::edit;

/// The word's bits: the picture at half the width, with two shares in a byte,
/// and texels that are packed.
const HALVES: u32 = 1;
const PACKED: u32 = 4;

/// `v` is `op` of the constant `bits` and of the value it gives.
fn with(p: &Clean, v: Value, op: Op, bits: u32) -> Option<Value> {
    let d = p.def(v);
    let [a, b] = [d.args[0], d.args[1]];
    let is = |c: Value| p.constant(c) == Some(bits);
    (d.op == op).then_some(())?;
    [(a, b), (b, a)].into_iter().find_map(|(c, v)| is(c).then_some(v))
}

fn lines(p: &Clean, b: Body) -> impl Iterator<Item = Value> + '_ {
    p.body(b).iter().filter_map(|s| match *s {
        Stmt::Let(v) => Some(v),
        _ => None,
    })
}

fn is_load(p: &Clean, v: Value) -> bool {
    matches!(p.def(v).op, Op::Access(a) if matches!(p.access(a).what, What::Load { .. })) && p.ty(v) == Ty::U32
}

struct Read {
    /// The byte as a fraction of 255.
    light: Value,
    byte: Value,
    flags: Value,
}

/// The two ways of a texel: the whole byte where `HALVES` is not set, else its
/// two halves.
fn read(p: &Clean, when: Value, then: Body, other: Body) -> Option<Read> {
    let flags = with(p, with(p, when, Op::Compare(Compare::IntEq), 0)?, Op::And, HALVES)?;
    let [mut all, one] = [then, other].map(|b| lines(p, b));
    let (light, byte) = all.find_map(|v| {
        let whole = with(p, v, Op::FloatMulZero, (1.0f32 / 255.0).to_bits())?;
        let byte = p.def(whole);
        (byte.op == Op::UnsignedToFloat && is_load(p, byte.args[0])).then_some((v, byte.args[0]))
    })?;
    let mut one = one;
    let halves = one.any(|v| with(p, v, Op::And, 15) == Some(byte));
    halves.then_some(Read { light, byte, flags })
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let mut found = p.bodies.iter().flatten().filter_map(|s| match *s {
        Stmt::If { when, then, other } => read(p, when, then, other),
        _ => None,
    });
    let (Some(Read { light, byte, flags }), None) = (found.next(), found.next()) else { return false };
    drop(found);
    edit::each_line(p, |e, line| {
        let Stmt::Let(v) = *line else { return false };
        if v != light {
            return false;
        }
        let Def { op, ty, args, .. } = *e.p.def(v);
        let plain = e.make(op, ty, &args[..2], v);
        let [low, bit, none] = [63, PACKED, 0].map(|n| e.constant(Scalar::U32, n));
        let step = e.constant(Scalar::F32, (1.0f32 / 63.0).to_bits());
        let root = e.make(Op::And, Ty::U32, &[low, byte], v);
        let root = e.make(Op::UnsignedToFloat, Ty::F32, &[root], v);
        let root = e.make(Op::FloatMul, Ty::F32, &[step, root], v);
        let packed = e.make(Op::FloatMul, Ty::F32, &[root, root], v);
        let bit = e.make(Op::And, Ty::U32, &[bit, flags], v);
        let is_plain = e.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[bit, none], v);
        e.p.values[v.0 as usize] = e.def(Op::Select, ty, &[is_plain, plain, packed], v);
        true
    })
}

const fn digests<const N: usize>(of: [u128; N]) -> [[u8; 16]; N] {
    let mut out = [[0; 16]; N];
    let mut n = 0;
    while n < N {
        out[n] = of[n].to_be_bytes();
        n += 1;
    }
    out
}

/// The lighting programs of the G-buffer's materials that read the picture.
pub(super) const PROGRAMS: [[u8; 16]; 240] = digests([
    0xc53b1e12e35d8e1244623ec55513fe37,
    0x0c7c7a5b5a034d321b4eda65675b8869,
    0x56bafea248f3e03c89460c8e3cbc7e6b,
    0xb1f0a875ff27b40014e5206ea80b0c18,
    0xfd6a059ed6da4eb3694d9ad4dfb8ac86,
    0x7003610678a9bdfe8a8c849f71cf2770,
    0xf6d575eebf30a3d5ae89bbb552bf8f65,
    0x29dea09c0840d471bcb1147ca56bcd54,
    0x470e4a4e4fddc2be1f0ee9ab975158a6,
    0x9c9e95993539214484e1e19700e8ec89,
    0x5974ad596ab9f5a24cf1df114a51de71,
    0x3aeff3c042af7cb7037b63a01d440ace,
    0x2060e82f32f8067e4104f3e37a7d9936,
    0x7150b41d95f276b59ee490e067e09893,
    0x125bd030b3dd2e9fd26b4c6efbe94b35,
    0x409a25d37aed11787c93da8e9702dc63,
    0x7531f0e963ce1e9371740cbbe10425e7,
    0x9ccc1ef909fa7baa4ff49ef45594b76c,
    0x24f854ae959622f68f091997a281827f,
    0x807df21a690b661fb73270ab701ebcee,
    0x74deac3f90ec0e4f6251f3f111239e66,
    0x1505a4cdfe0811a7a478a2d8a547d85f,
    0x3745cd0a2d3af561ab46b767253186df,
    0x0bb1d22268e08ea9d12ec87d85cb1d65,
    0x27595bc5c6c12f5eaf9ac090b3ab1432,
    0x108fc90fd3edb51c11f5364e1b133f72,
    0xf7019af7556856d1e6cad7fe79b166c8,
    0xc174ca0bdb20c8a5884597f2337752c4,
    0xa196ed809b343b123bb1ad08c632ae2e,
    0xc9894259116704cb7944df6514d5f0d4,
    0x6f1fa71bc247cf74828834ac936484b6,
    0x75df408e09db5d18aef075f4063352cb,
    0x4d56ef69e5b58b9e84b960acb88290aa,
    0x748b61714653bf6cc8570b0c389b0631,
    0xf3dcd6966a1bd46b95046629262803ca,
    0x58cbd416e97bbda857b85f16f9bf98f7,
    0x3a47082c525d51d1bdd1c1342ee416ab,
    0x5bbd74ecc050ad46490a95e53f86dd3a,
    0x8bd7b57e0a165904d8a46767b98f5c1d,
    0x98fc8ba8cbd0425748df1df786cad2ff,
    0x0f98ee8e7078a69ec698ac4f69187f07,
    0x7806b3ff6fe4b0472ad2431735765dd6,
    0x64006a17eef2928c1a422180e761d180,
    0xee64b40486e49e1f59f7f52075ab6b7e,
    0x38db1adc6ebd03e1436f616e5bc9acac,
    0x242352bace45a22228e9af654bb1cae2,
    0xc1bd803ae14271cd715d21184c45b680,
    0xc23f193ea9b4141f2bd1c357dee48ff9,
    0x169d1a7ac0b33d02a1462e3778babf22,
    0xc03a2d2c4271158ce24e57e18bedb276,
    0x9005693907095b65db423daf750d72fd,
    0xb734709bd24e347f55061adfb53f6669,
    0x775693e575ff371b0caaaa3632ad853f,
    0x0032c6945ca7d1be0c3ca22938d0511f,
    0x82c3f152d467d5d8438cf546fc68868b,
    0x87ab938d2c3b6d1626e156bf2dc29b15,
    0xc0b3a0dbed83f69fb84af86170342de4,
    0xd88a9f6651e75a3534d3e35872a196b6,
    0x5f745a3363100c0a8b5117738b43cf1e,
    0xa72818986181f59f8f3589ef931da7c5,
    0x938580b341c0d5bcd75dbed180b76ba2,
    0xe71f0a281c9ded4434d556e05d22f2c2,
    0xc7db7dd2af70767d14f09b815805e93b,
    0x8331a13a4736c843e5f8b190eef23686,
    0x1c50238100e320863055aca2e9a2e314,
    0x50d2088147c267aac6ec8d219970b21b,
    0xf1d77e446fe641d4800b91e96c7180a0,
    0x7c6ec1476fb5b4871b806a4c99421a65,
    0xfc293992434b71a967a95928e4a7709c,
    0x8a7ac03824fea3eca7a6075a6cc7afd8,
    0xa3c6e3b5a1226f1b3b08afe2ac7b6c3d,
    0xd1aa4787c4a748811991bc749a84e232,
    0x3e306d5d31cecf91769f11b37db23480,
    0x24b8a5c5be5edc944c31552b876c4afb,
    0xf0ed0d8dd9736fac1ef9df38684fb85c,
    0xf743439a8bb9832c4e2001756519ab7c,
    0x38623e7181ccd7fff5c3725afc5e6ebe,
    0x539e21900a946019eb84c0119e58707b,
    0x0934ade38df228212abaf91203784d1a,
    0x4cdfe4d8b7fbfa8763f9ebd254c6045e,
    0x14c6e8867e69ba581f5a55ebf9bffd83,
    0x337fd690c81af912d5e8fcd94e88c5a3,
    0x5a354b41e55dd51a5128c8bf4d208571,
    0xae5454203bba02e74f333f8b309d09d4,
    0x5a3859ceb6f0a446016fc9c06f679bf9,
    0xdc68828bb3181eb002d2e0e75cdf3fef,
    0xfa4e70182a41b8788897cad133f739bf,
    0x5906899f17edd39b4b18545f2abacf9a,
    0x03309d09bfde00349a5066df7cebe541,
    0x59015376e9eaa4376589e7ba41b6c967,
    0x61b1764e40186f4bc672aa27afe2c013,
    0x1e0bd8b3b2f93001e0e9afd28bb975b7,
    0xc61fc18928b28d0239e380af66e7f92a,
    0x60baca015b83b5bd7af48ebbfd1f4f6e,
    0xbd4ac3d898dc88e0c0d0f2522fbe6341,
    0x91f33bbd371778ad173d8050715688c6,
    0xc67f2a2fe1ff17ebf4edd8626f1cb3e7,
    0xf6dfcfd61865091d4334e3116738cbb6,
    0x7c090cfb3bc7201d15dd234551b92360,
    0x5bc8c1cb0bd6a908b7853b48997f7152,
    0x46545633f601b70719765403267442c5,
    0x054b2f9fe93280c64cb2141fd6b3b368,
    0xfbe15c1c5c2f0e0630fcb3297c92303f,
    0x77b0a08a46b8fa7880417f4789c72193,
    0xae99f8a8febbf7cbc129cec16b3ab18f,
    0xee15312d2e5a68c8ca2c32e68c3c1385,
    0x7ebb32af856cb7a0e5340ebe47ca0c4c,
    0xccb40e3aee59e6f7d2d810b6597e32f3,
    0x58805c00e42a19bd9e59f3c11f9672cf,
    0x129ae67153d5212981625840c1c9367d,
    0xd6d6b59a1a4ad7a860d38634591a6456,
    0x1700bda3f973a360d4845622f62679f0,
    0x9bbcd98fbe8cb0f2313765ff037e3b36,
    0x5b4e255d185b3e590f8ce4e38db2a18a,
    0x7ce3524abd22c102b9147ab009f49867,
    0xa610b494fdad092ffeadda2e14f5b722,
    0xd1b5278b156b117e718b22ffe5001875,
    0x805d8e8c479af4a0a8b2e9b4cf285cf7,
    0xb826e5e1d844862e677e13ea80c1460a,
    0x749e4e6a772952a28fa0f1b26c967125,
    0x9cdd8e9ab3bd4032cfadcdb1dbb71eb9,
    0xf8a94ff1e752a31ab265c8f5dd3067b5,
    0x98d6e8d59865370666291f36f7aefb1b,
    0xfc48732ed33b1e17d2ac3a78f4c585dc,
    0x330edaed8da04ea61ce7aca8212f055a,
    0x73adf9e0d4364d0fed95c57114b09db6,
    0xd01dc23c0e62a0d28c78936fd2a18329,
    0x8de297e272e86b4fffe8ad35967b4c73,
    0x5eac089f380b8d2cbc02d3d8115ac6b3,
    0x308f02028ebbb85accb259d738e84a0a,
    0xa59460b53371b2ad98d964aef86f0fc3,
    0x177f8d45c4381a97cfed7125ee55dda5,
    0x29a0d70a1b35a7505403878ec9d5d293,
    0xb4bc56f45bd6f2bd902f4412122fa698,
    0xcb9d74cbb120d94a5b1a81d869123e6f,
    0x65654a44c25c8d8d33344f66607030d3,
    0x9559e0a45114d0fa3a7f2b7e9323e63e,
    0x19c474800baccdeb4a61999c03b73cc9,
    0x6d2e2262179c52620f946a86092e924d,
    0x58795ccc1d3237cf683a8a7aa88391fd,
    0xf74222d6a15bd339dbcbef1fb8549335,
    0xdcfb10527c06860aad76e1c303b61951,
    0xf5f83d20c93bb478ca4f2e00c865fa68,
    0xa8683f8cb7402e3c1bde626e734e8d9f,
    0xfe1c7ab62f9199c7d301ef47e439ce2e,
    0x4dc74394c7070738b2707afc8bd8cdf7,
    0x516ac485343214b4744d1890128e3b4c,
    0x14e08076bb4b891c17819c30f21fd0eb,
    0xdd02d3d618af4f8884b9c36e7ad47a4d,
    0xb5b6f9fc29295a2fafa65ed64214f9a7,
    0xf345c67fefca500735a82c68fdd5fb20,
    0x549b80e79f81a1f0e246ebd7631f2c28,
    0x33f57996f8ec8f59cde730e2f02a2f3a,
    0xf4f800de5f81cd31394238b112dc9d44,
    0x712f23fd63ddf6f87c434d4253c48017,
    0xf034204e4ebfc27362b5d4d6a7ab2ffb,
    0x7ab46d24d6c1280ab1b992e2699e1d7a,
    0xaf4102dcff272418840c651b8fb43a9a,
    0x0052329d6e488711092b139de45c1c1a,
    0xf214ff3b2e3215d062e0e19e33a0bcc5,
    0x8756d7fb9ce4f4f4a4918d442611251a,
    0xd1235d09517eba3acf8ee4de5cf77185,
    0xf9d476ac9bea726e1472f7652917ef1b,
    0x98b3d8f595514cd926c963c77b9551aa,
    0xd5a623c81de8eff66699afc09947a03b,
    0xc27a89cbe1af16d7f0cea8473080241f,
    0x764e4992d3468ca58a8639067444c873,
    0x5872ec17c8450a705aac45daf9d6610f,
    0x7e3bac21dd19b1dd58653a5c886a52bc,
    0x68fa37a9e99992fe082c741c7998c342,
    0x9e17518f3559e55c8a264437c49eb154,
    0xe4d9d3b43c5c1ff8686540d9de917b6f,
    0xbfce374d6cc6e1d112bb7887091c6b54,
    0x8b8fe737a0b80301d05272cccfe41988,
    0x49cbefa1b330e8bceaaf7bd73c7d4ba1,
    0xe4606c99a990b1011db68d1a7d7f310e,
    0x5a72889478ebc18a70ab9e9d1c2e0044,
    0x9c94f39f6807dc2fc60ad8eccfbb2820,
    0xcffb1a98edc1dc1e2227fd6fd99f8e2a,
    0xbdb4f273dac509fe4c0ba9b949bb8d1f,
    0xc0114acf9c08c2daa78c9a08786f574c,
    0xe4d26340fda04a89c19e863e22b270c2,
    0x910dbd5f6f9e25941e7fdb63a497a13f,
    0x923b9e2c896eea798877463f52bd698f,
    0xba5177c1a4edfd2313ff83276481ec7e,
    0x1ecd6e672c67107b451b03f06f7f37dd,
    0xe1842f848efbb407b749b78f902e1c06,
    0x59e6e48c5e96bf17493f5a45bc156c84,
    0x3b2cae6ccf46dd5583d6f837593a2b50,
    0xb719f5e0481a43484894a50a4ef1941c,
    0xd85bd66b281cd13175e2a12503263375,
    0xa131e3edd710069ff691b17048ea6ad0,
    0xfe1a36873ca3a48ff78ede1b11f102fc,
    0x130d7af7869a6d41f02b1149aa823396,
    0x456c9714e9cd0b2101c2e50bdc55bb2f,
    0x610dcd60c6d3811c68248f6ae2c2018d,
    0x27c7eb42776cac0668fccb998450f299,
    0xd79d36b002214ea58699066b9f9893b3,
    0xe02391c30058a834e11886f493b98d03,
    0x1e45a65ecaa5fc00a3ef72d5aa58f39f,
    0x5f5131978170e7794f2e611a013d9d5b,
    0x493ca49167ae6c0a8a844e37e426150b,
    0x110333ca8b2ecd5be6bff51d42ed96e8,
    0xbbdd368fa071840a196c9b07bd0e6236,
    0xb563e16bd1052c92f54f97122157e4de,
    0x402f0178ab34aaa2ab381cb2d1631b5e,
    0xa82cbcb451a48432df658e199be4c48a,
    0x388b5d2e85e0c30c515044cb37b0db0d,
    0x2c0502c8a83da44ab0eb23fa071c09c5,
    0xeb88df9ff98bcde243cfb0eb41b54220,
    0xa7ccfc3893161fe7d771d5ce19842dbf,
    0x9ea3aafdffb0b476710c0909ad2c97d3,
    0x79f5f3dbc496770ffe19960bce935f7d,
    0xdeb352488259e465f00918454c5df04c,
    0x6835cc7b45c7163a7c9a5838915e14d1,
    0xf995c818b3d6bdc1f697782f06246d2a,
    0x0bc9498c890bade8f9b48364b59e3590,
    0x8a4517b4f8de14ec267ce37b75aca0be,
    0x07670a897655c95c21878a8d319d1eaf,
    0xc682c913c1ed8cf1327b3d44f6fd16ec,
    0xce38689b28e9bc8e49bddd815fc645ca,
    0x37d645e0a16e5055480c0883076f2f89,
    0x6561810d0a32f97dfbc234f4d4414785,
    0x4ac5b01ebb7533b95f678a7d37e26bad,
    0x7cce52e0e19143c15632cdb62540e8cf,
    0x56d5f614619f530cf1cf2b9043b580e8,
    0xcbdd03cde35b6d095142d8343c10a36b,
    0x4c60f1c627c1ea5eb3d6ed69178b4a42,
    0x43d80b42d38c2e40e1bc73eed0f1d7eb,
    0xd675e5bdb0377cd69393808da2d43374,
    0x290feea54b3e3d993b3afc6f9449cf04,
    0xf8d21bcb4cc40bd1ff345f25d67e2411,
    0xd131d9754e181688f323d1b45e0882a2,
    0xc958230eef3f84fc263ebe6f9d563788,
    0xb62a775a649bfaad20b2cbe9490cfa0d,
    0x7068d53ac9ca09dbf5ea037bfcebd25c,
    0x6f1cd863148ae606e23f248a196c9c3c,
    0x900a904422cfbb3612cb483637445153,
    0xfeb22335a3ebb765670da3e316bbcd8c,
    0x0b6e628e261f82b548b30ff6f31df9aa,
]);
