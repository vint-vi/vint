//! Runtime V9. Group aligned record reads during lowering and reuse
//! exact i32 affine forms for packed geometry and screen-space addresses.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Translation rewrites since process startup. Cached programs bypass translation.
pub fn runtime_v9_counts() -> [u64; 8] {
    std::array::from_fn(|i| COUNTS[i].load(Relaxed))
}
use super::{Bin, DEAD, FIXED, FOLD, FxHashMap, LOADS, Module, Op, REUSE, V};
use crate::emit::{self, by_hash};
use std::sync::OnceLock;

const REQUIRED: u32 = DEAD | REUSE | FOLD;
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
enum Path {
    Geometry,
    Local,
    Classified,
    Materials,
    Spatial,
    Glass,
    Checker,
    Shadows,
}

fn family(hash: u64) -> Option<Path> {
    Some(match hash {
        // Mesh producers, their material partners and the wind foliage pixel stage.
        0xadc5_c689_b055_2cc2
        | 0x64ea_0f34_28db_6a24
        | 0x89a6_2261_7919_c92a
        | 0x6539_386a_badf_88c7
        | 0x3a08_7a87_f2a2_ad3c
        | 0x8906_9e13_1eab_ee03
        | 0x8f69_0b0f_5dbb_ce02
        | 0x271a_87c5_4ac6_48a5
        | 0xdb87_5f50_a166_bd91
        | 0x0a2e_a81c_a59d_6510
        | 0x19ac_d330_dacc_8f32
        | 0xb7a8_1f5b_96f4_ca93
        | 0x43e2_4028_d4a1_faef
        | 0x7923_14ea_e4f7_da77
        | 0x7bde_fdfd_e461_f6e3
        | 0x674e_860f_9713_b8ce
        | 0x3b8e_20bf_bc47_af72
        | 0x8ded_0d53_f8c5_1e1f => Path::Geometry,
        0x6697_dff1_5287_e544 => Path::Local,
        0x776d_835d_a5ff_a646 | 0x915e_d81e_a580_a276 | 0x87df_9971_1607_dd60 => Path::Classified,
        0x48e7_4d16_cbfa_45e3
        | 0x21e7_1a82_55a2_3fba
        | 0xe3bc_c531_6b65_b7b0
        | 0xa944_b2f7_3276_0372
        | 0x1702_071f_810b_ed34
        | 0x1cd9_bc63_4417_a981 => Path::Materials,
        0xff6f_df23_ce0b_9048 => Path::Spatial,
        0x3499_2f2b_65a7_89a5 => Path::Glass,
        0x5cf0_0dc3_9042_edaf => Path::Checker,
        0xd7db57731ada919b | 0xab5455fc6abb804f | 0x191ecaed66eea3b1 | 0x31d703207b51549a
        | 0x56f3bf2d9388e5a7 | 0x804b342cb4b9d1e9 | 0xabd7a22106898c66 | 0x1d44a723bdebbf27
        | 0xb4b0427232707598 | 0x240cb516c1af0bc3 | 0x466ec41d3f9d24c0 | 0x65de113e23fa4fdd => {
            Path::Shadows
        }
        _ => return None,
    })
}

fn selected(hash: u64) -> Option<Path> {
    let path = family(hash)?;
    static FLAGS: OnceLock<[bool; 8]> = OnceLock::new();
    let flags = FLAGS.get_or_init(|| {
        [
            "VINT_V9_GEOMETRY",
            "VINT_V9_LOCAL",
            "VINT_V9_CLASSIFIED",
            "VINT_V9_MATERIALS",
            "VINT_V9_SPATIAL",
            "VINT_V9_GLASS",
            "VINT_V9_CHECKER",
            "VINT_V9_SHADOWS",
        ]
        .map(|key| std::env::var_os(key).is_some_and(|v| v == "1"))
    });
    (flags[path as usize]
        && emit::host_is_amd_vendor()
        && emit::shader_opt() & REQUIRED == REQUIRED)
        .then_some(path)
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let Some(path) = selected(hash) else {
        return false;
    };
    f.u64(22);
    f.u8(path as u8);
    f.list(blake3::hash(include_bytes!("v9.rs")).as_bytes(), |f, &b| {
        f.u8(b)
    });
    true
}

// Each group must fit before guest wrap. The ordinary bounded record
// lowering separately guards each lane against the host raw view cap.
fn aligned(m: &Module, address: V, count: u32) -> Option<u32> {
    if !matches!(count, 2 | 4 | 8 | 16) {
        return None;
    }
    [4, 2]
        .into_iter()
        .find(|&n| n <= count && m.record_aligned(address, n * 4, 8))
}
pub(in crate::emit) fn width(m: &Module, address: V, count: u32) -> Option<u32> {
    let family = selected(by_hash::current_hash())?;
    let width = aligned(m, address, count)?;
    COUNTS[family as usize].fetch_add(u64::from(count - count / width), Relaxed);
    Some(width)
}

fn imm(m: &Module, v: V) -> Option<u32> {
    let (32, n) = m.int_k(v)? else { return None };
    Some(n as u32)
}

// Small canonical sum in Z/(2^32). Do not reassociate floating point,
// vector ops, predicates, loads or any wave-dependent operation.
#[derive(Clone, Default)]
struct Sum {
    terms: Vec<(V, u32)>,
    offset: u32,
}
impl Sum {
    fn collect(&mut self, m: &Module, v: V, k: u32, depth: u8) -> bool {
        if let Some(c) = imm(m, v) {
            self.offset = self.offset.wrapping_add(k.wrapping_mul(c));
            return true;
        }
        if depth > 0
            && let V::Inst(i) = v
            && let Op::Bin(op, x, y) = m.insts[i as usize].op
        {
            match op {
                Bin::Add | Bin::Sub => {
                    let weight = if op == Bin::Sub { k.wrapping_neg() } else { k };
                    return self.collect(m, x, k, depth - 1)
                        && self.collect(m, y, weight, depth - 1);
                }
                Bin::Mul | Bin::Shl => {
                    if let Some(c) = imm(m, y) {
                        let scale = if op == Bin::Mul {
                            c
                        } else if c < 32 {
                            1u32 << c
                        } else {
                            return false;
                        };
                        return self.collect(m, x, k.wrapping_mul(scale), depth - 1);
                    }
                    if op == Bin::Mul
                        && let Some(c) = imm(m, x)
                    {
                        return self.collect(m, y, k.wrapping_mul(c), depth - 1);
                    }
                }
                _ => {}
            }
        }
        if let Some((_, weight)) = self.terms.iter_mut().find(|(a, _)| *a == v) {
            *weight = weight.wrapping_add(k);
        } else if self.terms.len() < 4 {
            self.terms.push((v, k));
        } else {
            return false;
        }
        true
    }
}

impl Module {
    fn v9_addresses(&mut self) -> usize {
        let ty = self.int(32);
        // Earlier dead-code passes compact declarations but leave detached
        // instructions with stale function and table IDs. The legacy merge
        // walks the whole arena. Empty detached operands before that walk,
        // preserving every instruction number and every live reference.
        let mut attached = vec![false; self.insts.len()];
        for block in &self.blocks {
            for &id in block.phis.iter().chain(&block.body) {
                attached[id as usize] = true;
            }
        }
        for (inst, live) in self.insts.iter_mut().zip(attached) {
            if !live {
                inst.op = Op::Phi(Vec::new());
            }
        }
        let kinds = self.heap_index_kinds();
        let mut changed = 0;
        let mut forms = FxHashMap::default();
        for b in 0..self.blocks.len() {
            forms.clear();
            for pos in 0..self.blocks[b].body.len() {
                let id = self.blocks[b].body[pos];
                let i = id as usize;
                if self.insts[i].ty != ty || kinds[i] != 0 {
                    continue;
                }
                let Op::Bin(op, x, y) = self.insts[i].op else {
                    continue;
                };
                let (base, delta) = match op {
                    Bin::And => {
                        let (src, mask) = if let Some(mask) = imm(self, y) {
                            (x, mask)
                        } else if let Some(mask) = imm(self, x) {
                            (y, mask)
                        } else {
                            continue;
                        };
                        if mask & mask.wrapping_add(1) != 0 || !self.fits_unsigned(src, mask, 6) {
                            continue;
                        }
                        (src, 0)
                    }
                    Bin::LShr | Bin::Shl => {
                        let Some(n) = imm(self, y).filter(|n| *n < 32) else {
                            continue;
                        };
                        if let V::Inst(a) = x
                            && let Op::Bin(Bin::And, src, mask) = self.insts[a as usize].op
                            && let Some(mask) = imm(self, mask)
                        {
                            let kept = if op == Bin::LShr {
                                u32::MAX << n
                            } else {
                                u32::MAX >> n
                            };
                            if mask & kept == kept {
                                self.insts[i].op = Op::Bin(op, src, y);
                                changed += 1;
                            }
                        }
                        continue;
                    }
                    Bin::Sub | Bin::Add | Bin::Mul => {
                        let mut sum = Sum::default();
                        if !sum.collect(self, V::Inst(id), 1, 6) {
                            continue;
                        }
                        sum.terms.sort_unstable();
                        if sum.terms.iter().any(|t| t.1 == 0) {
                            continue;
                        }
                        if let [(v, 1)] = sum.terms.as_slice() {
                            (*v, sum.offset)
                        } else {
                            let &mut (v, offset) =
                                forms.entry(sum.terms).or_insert((V::Inst(id), sum.offset));
                            if v == V::Inst(id) {
                                continue;
                            }
                            (v, sum.offset.wrapping_sub(offset))
                        }
                    }
                    _ => continue,
                };
                // A product of two dynamic values is an opaque leaf in
                // collect. Replacing it with itself + 0 creates a cycle.
                if base == V::Inst(id) {
                    continue;
                }
                if op == Bin::Add
                    && ((x == base && imm(self, y) == Some(delta))
                        || (y == base && imm(self, x) == Some(delta)))
                {
                    continue;
                }
                let k = self.i32(delta);
                self.insts[i].op = Op::Bin(Bin::Add, base, k);
                changed += 1;
            }
        }
        changed
    }

    pub(in crate::emit) fn runtime_v9(&mut self, passes: u32) {
        let Some(path) = selected(by_hash::current_hash()) else {
            return;
        };
        if passes & REQUIRED != REQUIRED {
            return;
        }
        let changed = self.v9_addresses();
        if changed > 0 {
            self.merge(passes & (FOLD | REUSE | FIXED | LOADS));
            self.drop_dead();
            COUNTS[path as usize].fetch_add(changed as u64, Relaxed);
        }
    }
}

#[test]
fn runtime_v9_reuse_affine_address_preserves_wrap_and_block_scope() {
    let mut m = Module::default();
    let b = m.new_block();
    let ty = m.int(32);
    let p = m.global("x", ty, 3);
    let q = m.global("y", ty, 3);
    let x = m.load(b, p);
    let y = m.load(b, q);
    let stride = m.i32(12);
    let one = m.i32(1);
    let scaled = m.bin(b, Bin::Mul, x, stride);
    let centre = m.bin(b, Bin::Add, scaled, y);
    let left = m.bin(b, Bin::Sub, x, one);
    let other = m.bin(b, Bin::Mul, left, stride);
    let V::Inst(id) = m.bin(b, Bin::Add, y, other) else {
        panic!()
    };
    let b2 = m.new_block();
    let V::Inst(next) = m.bin(b2, Bin::Add, y, other) else {
        panic!()
    };
    assert!(m.v9_addresses() > 0);
    assert!(
        matches!(m.insts[id as usize].op,Op::Bin(Bin::Add,v,k)if v==centre && imm(&m,k)==Some(0u32.wrapping_sub(12)))
    );
    assert!(matches!(m.insts[next as usize].op,Op::Bin(Bin::Add,v,k)if v==y && k==other));
}

#[test]
fn runtime_v9_read_width_and_routes() {
    let mut m = Module::default();
    let a = m.i32(u32::MAX - 7);
    let b = m.i32(u32::MAX - 3);
    assert_eq!(aligned(&m, a, 4), Some(2));
    assert_eq!(aligned(&m, b, 4), None);
    assert_eq!(aligned(&m, a, 3), None);
    assert_eq!(family(0x191ecaed66eea3b1), Some(Path::Shadows));
    assert_eq!(family(0x915ed81ea580a276), Some(Path::Classified));
    assert_eq!(family(0), None);
}

#[test]
#[ignore = "requires VINT_TEST_SHADER_FILE pointing to a private created-shaders.bin"]
fn runtime_v9_catalog_replay() {
    emit::set_host_max_wave(64);
    emit::set_host_amd(true);
    let file = std::fs::read(std::env::var_os("VINT_TEST_SHADER_FILE").unwrap()).unwrap();
    let mut data = file.strip_prefix(b"VICPSHD1").unwrap();
    let mut total = 0;
    let mut failed = Vec::new();
    while let Some(n) = data.get(..4) {
        let len = u32::from_le_bytes(n.try_into().unwrap()) as usize;
        let Some(shader) = data[4..].get(..len) else { break };
        data = &data[4 + len..];
        let hash = u64::from_be_bytes(blake3::hash(shader).as_bytes()[..8].try_into().unwrap());
        if family(hash).is_none() { continue; }
        total += 1;
        eprintln!("translating {hash:016x}");
        match std::panic::catch_unwind(|| emit::translate(shader)) {
            Ok(Ok(s)) => eprintln!("{hash:016x} {}", s.dxil.len()),
            Ok(Err(e)) => { eprintln!("{hash:016x} {e}"); failed.push(hash); }
            Err(_) => { eprintln!("panic {hash:016x}"); failed.push(hash); }
        }
    }
    eprintln!("translated {total} candidates, rewrites {:?}", runtime_v9_counts());
    assert!(total != 0 && failed.is_empty(), "{failed:x?}");
}

#[test]
fn runtime_v9_dynamic_product_keeps_both_operands() {
    let mut m = Module::default();
    let b = m.new_block();
    let ty = m.int(32);
    let p = m.global("x", ty, 3);
    let q = m.global("y", ty, 3);
    let x = m.load(b, p);
    let y = m.load(b, q);
    let V::Inst(id) = m.bin(b, Bin::Mul, x, y) else { panic!() };
    assert_eq!(m.v9_addresses(), 0);
    assert!(matches!(m.insts[id as usize].op, Op::Bin(Bin::Mul,a,b) if a == x && b == y));
}

#[test]
fn runtime_v9_post_dce_removed_declaration() {
    let mut m = Module::default();
    let b = m.new_block();
    let ty = m.int(32);
    let fty = m.func_ty(ty, vec![]);
    let f = m.function("unused", fty, None, false);
    m.call(b, f, vec![]);
    m.blocks[b].body.clear();
    m.drop_unused_functions();
    assert!(m.funcs.is_empty());
    assert_eq!(m.v9_addresses(), 0);
}
