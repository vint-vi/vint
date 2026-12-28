//! Runtime V8 native DXIL. Canonicalise word offsets and simplify packed
//! integer fields only on selected producers. Keep wave masks, derivatives,
//! visibility and floating-point arithmetic as emitted.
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
        | 0x19ac_d330_dacc_8f32 => Path::Geometry,
        0x6697_dff1_5287_e544 => Path::Local,
        0x776d_835d_a5ff_a646 => Path::Classified,
        0x48e7_4d16_cbfa_45e3 => Path::Materials,
        0xff6f_df23_ce0b_9048 => Path::Spatial,
        0x3499_2f2b_65a7_89a5 => Path::Glass,
        0x5cf0_0dc3_9042_edaf => Path::Checker,
        _ => return None,
    })
}

fn selected(hash: u64) -> Option<Path> {
    let path = family(hash)?;
    static FLAGS: OnceLock<[bool; 7]> = OnceLock::new();
    let flags = FLAGS.get_or_init(|| {
        [
            "VINT_V8_GEOMETRY",
            "VINT_V8_LOCAL",
            "VINT_V8_CLASSIFIED",
            "VINT_V8_MATERIALS",
            "VINT_V8_SPATIAL",
            "VINT_V8_GLASS",
            "VINT_V8_CHECKER",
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
    f.u64(21);
    f.u8(path as u8);
    f.list(blake3::hash(include_bytes!("v8.rs")).as_bytes(), |f, &b| {
        f.u8(b)
    });
    true
}

fn literal(m: &Module, v: V) -> Option<u32> {
    let (32, k) = m.int_k(v)? else { return None };
    Some(k as u32)
}

// Canonical spelling for x - k, k + x and x + k. No signed overflow flags.
fn offset(m: &Module, v: V) -> (V, u32) {
    if let V::Inst(i) = v {
        match m.insts[i as usize].op {
            Op::Bin(Bin::Add, x, y) => {
                if let Some(k) = literal(m, y) {
                    return (x, k);
                }
                if let Some(k) = literal(m, x) {
                    return (y, k);
                }
            }
            Op::Bin(Bin::Sub, x, y) => {
                if let Some(k) = literal(m, y) {
                    return (x, k.wrapping_neg());
                }
            }
            _ => {}
        }
    }
    (v, 0)
}

fn packed(inner: Bin, a: u32, outer: Bin, b: u32) -> Option<(Bin, u32)> {
    use Bin::*;
    // Keep only proven low fields. Shifts by the entire word are undefined.
    match (inner, outer) {
        (Add | Sub, And) if b & b.wrapping_add(1) == 0 && a & b == 0 => Some((And, b)),
        (Or | Xor, And) if a & b == 0 => Some((And, b)),
        (And, Or) if a | b == u32::MAX => Some((Or, b)),
        (And, And) => Some((And, a & b)),
        (Shl, LShr) if a == b && a < 32 => Some((And, u32::MAX >> b)),
        (LShr, Shl) if a == b && a < 32 => Some((And, u32::MAX << b)),
        (LShr, And) if a < 32 && b & (u32::MAX >> a) == u32::MAX >> a => Some((LShr, a)),
        (Shl, And) if a < 32 && b & (u32::MAX << a) == u32::MAX << a => Some((Shl, a)),
        (Mul, Mul) => Some((Mul, a.wrapping_mul(b))),
        _ => None,
    }
}

impl Module {
    // When the centre address x+y already dominates its neighbours in
    // this block, form (x+dx)+(y+dy) from the centre and a displacement.
    // No speculation across predicates, no extra instructions and no
    // edits to a shared intermediate used by a second texture coordinate.
    fn v8_fields(&mut self) -> usize {
        let ty = self.int(32);
        let kinds = self.heap_index_kinds();
        let mut centres = FxHashMap::default();
        let mut changed = 0;
        for b in 0..self.blocks.len() {
            centres.clear();
            for n in 0..self.blocks[b].body.len() {
                let id = self.blocks[b].body[n];
                let i = id as usize;
                if self.insts[i].ty != ty || kinds[i] != 0 {
                    continue;
                }
                let Op::Bin(op, x, y) = self.insts[i].op else {
                    continue;
                };
                if op == Bin::Add {
                    let (a, dx) = offset(self, x);
                    let (c, dy) = offset(self, y);
                    if a == x && c == y {
                        centres.entry((x.min(y), x.max(y))).or_insert(V::Inst(id));
                    } else if let Some(&base) = centres.get(&(a.min(c), a.max(c))) {
                        let disp = self.i32(dx.wrapping_add(dy));
                        self.insts[i].op = Op::Bin(Bin::Add, base, disp);
                        changed += 1;
                        continue;
                    }
                }
                let (mut x, mut y) = (x, y);
                if matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor) && x < y {
                    std::mem::swap(&mut x, &mut y);
                    self.insts[i].op = Op::Bin(op, x, y);
                    changed += 1;
                }
                if let Some(b) = literal(self, y) {
                    let folded = if op == Bin::Mul && b.is_power_of_two() {
                        Some((Bin::Shl, x, b.trailing_zeros()))
                    } else if let V::Inst(j) = x
                        && let Op::Bin(inner, base, a) = self.insts[j as usize].op
                        && let Some(a) = literal(self, a)
                    {
                        packed(inner, a, op, b).map(|(op, k)| (op, base, k))
                    } else {
                        None
                    };
                    if let Some((new_op, base, k)) = folded {
                        let imm = self.i32(k);
                        self.insts[i].op = Op::Bin(new_op, base, imm);
                        changed += 1;
                    }
                }
            }
        }
        changed
    }

    pub(in crate::emit) fn runtime_v8(&mut self, passes: u32) {
        let Some(path) = selected(by_hash::current_hash()) else {
            return;
        };
        if passes & REQUIRED != REQUIRED {
            return;
        }
        let changed = self.v8_fields();
        // Cross-branch sharing is confined to wrapping arithmetic in
        // compute. No motion of pixel derivatives or mesh exports.
        let share = !matches!(path, Path::Geometry | Path::Materials);
        if share {
            self.share_offsets();
        }
        if share || changed != 0 {
            // The existing effect analysis forbids reusing mutable reads
            // across intervening writes. Retain all active pass opt-outs.
            let mask = passes & (FOLD | REUSE | FIXED | LOADS);
            self.merge(mask);
            self.drop_dead();
        }
    }
}

#[test]
fn runtime_v8_neighbour_coordinates_and_shared_uses() {
    let mut m = Module::default();
    let b = m.new_block();
    let ty = m.int(32);
    let xptr = m.global("x", ty, 3);
    let yptr = m.global("y", ty, 3);
    let x = m.load(b, xptr);
    let y = m.load(b, yptr);
    let two = m.i32(2);
    let five = m.i32(5);
    let centre = m.bin(b, Bin::Add, x, y);
    let plus = m.bin(b, Bin::Add, x, two);
    let minus = m.bin(b, Bin::Sub, y, five);
    let V::Inst(neighbour) = m.bin(b, Bin::Add, minus, plus) else {
        panic!()
    };
    let other = m.new_block();
    let V::Inst(next) = m.bin(other, Bin::Add, minus, plus) else {
        panic!()
    };
    assert!(m.v8_fields() > 0);
    let Op::Bin(Bin::Add, base, k) = m.insts[neighbour as usize].op else {
        panic!()
    };
    assert_eq!(base, centre);
    assert_eq!(literal(&m, k), Some(2u32.wrapping_sub(5)));
    assert!(matches!(m.insts[next as usize].op,Op::Bin(Bin::Add,a,b) if a==minus&&b==plus));
    let V::Inst(i) = plus else { panic!() };
    assert!(matches!(m.insts[i as usize].op,Op::Bin(Bin::Add,a,b) if a==x&&b==two));
}

#[test]
fn runtime_v8_masks_and_independent_routes() {
    use Bin::*;
    for n in 0..32 {
        let mask = u32::MAX >> n;
        assert_eq!(packed(LShr, n, And, mask), Some((LShr, n)));
        assert_eq!(packed(LShr, n, And, mask ^ 1), None);
        assert_eq!(
            packed(Add, mask.wrapping_add(1), And, mask),
            Some((And, mask))
        );
        for x in [0, 1, 0x7fffffff, 0x80008001, u32::MAX] {
            assert_eq!((x >> n) & mask, x >> n);
            assert_eq!(x.wrapping_add(mask.wrapping_add(1)) & mask, x & mask);
        }
    }
    assert_eq!(packed(AShr, 8, And, 0x00ffffff), None);
    assert_eq!(packed(LShr, 32, And, u32::MAX), None);
    assert_eq!(packed(Sub, 16, And, 0x23), None);
    assert_eq!(family(0x6697_dff1_5287_e544), Some(Path::Local));
    assert_eq!(family(0x776d_835d_a5ff_a646), Some(Path::Classified));
    assert_eq!(family(0x64ea_0f34_28db_6a24), Some(Path::Geometry));
    assert_eq!(family(0xa53a_7977_fe76_2268), None);
}
