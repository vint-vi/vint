//! The measured outdoor producers have different, already validated lowering
//! paths. Select those paths independently of the broad mesh experiments.
//! The resulting mode, keyed by mesh_allocation::feed, still requires all of
//! the ordinary host, tuning and control-flow proofs.
use super::{Bin, Check, Mode, Module, Op, V, by_hash};
use std::sync::OnceLock;

fn producer(hash: u64) -> Option<Mode> {
    match hash {
        // Wind foliage and material pairs with group-wide count exchange.
        0xadc5_c689_b055_2cc2
        | 0x89a6_2261_7919_c92a
        | 0x3a08_7a87_f2a2_ad3c
        | 0x8f69_0b0f_5dbb_ce02 => Some(Mode::Grouped),
        // Depth-only producers can export attributes before the count barrier.
        0xdb87_5f50_a166_bd91 | 0x0a2e_a81c_a59d_6510 => Some(Mode::Extended),
        _ => None,
    }
}

pub(super) fn mode(hash: u64) -> Option<Mode> {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if v6(hash) || (outdoor(hash) && super::super::placement::v7::geometry()) {
        return Some(producer(hash).unwrap_or(Mode::Grouped));
    }
    let selected = producer(hash)?;
    ENABLED
        .get_or_init(|| std::env::var_os("VINT_V5_GEOMETRY").is_some_and(|v| v == "1"))
        .then_some(selected)
}

fn outdoor(hash: u64) -> bool {
    producer(hash).is_some()
        || matches!(
            hash,
            0x9037_76ba_469c_8bac
                | 0x9b33_0a4c_15bc_3e97
                | 0xa6a6_702e_5c2a_8ba9
                | 0xdf4b_2c77_98c1_4c90
                | 0xfe66_0f2d_6d57_de76
                | 0xff2a_fa5e_9a46_0ff0
        )
}

fn v6(hash: u64) -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    outdoor(hash)
        && *ENABLED.get_or_init(|| std::env::var_os("VINT_V6_GEOMETRY").is_some_and(|v| v == "1"))
}

pub(super) fn feed(hash: u64, f: &mut by_hash::Feed) {
    if outdoor(hash) && super::super::placement::v7::geometry() {
        super::super::placement::v7::feed(f);
    } else if v6(hash) {
        f.list(
            super::super::placement::v7::original().as_bytes(),
            |f, &b| f.u8(b),
        );
    }
}

// Collapse packed address arithmetic before ordinary folding, reuse and
// dead-code removal. Only i32 immediate chains, no movement across blocks,
// waves or barriers. Keep the inner result for every other consumer.
fn combine(inner: Bin, a: u32, outer: Bin, b: u32) -> Option<(Bin, u32)> {
    use Bin::*;
    Some(match (inner, outer) {
        (Shl, LShr) if a == b && a < 32 => (And, u32::MAX >> a),
        (LShr, Shl) if a == b && a < 32 => (And, u32::MAX << a),
        (And, And) => (And, a & b),
        (Or, Or) => (Or, a | b),
        (Xor, Xor) => (Xor, a ^ b),
        (Add, Add) => (Add, a.wrapping_add(b)),
        (Sub, Add) => (Add, b.wrapping_sub(a)),
        (Add, Sub) => (Add, a.wrapping_sub(b)),
        (Shl, Shl) | (LShr, LShr) if a < 32 && b < 32 && a + b < 32 => (inner, a + b),
        _ => return None,
    })
}

fn rewrite(m: &mut Module) {
    for block in 0..m.blocks.len() {
        for n in 0..m.blocks[block].body.len() {
            let i = m.blocks[block].body[n] as usize;
            let Op::Bin(outer, V::Inst(j), b) = m.insts[i].op else {
                continue;
            };
            let Op::Bin(inner, x, a) = m.insts[j as usize].op else {
                continue;
            };
            let check = Check(m);
            let (Some(a), Some(b)) = (check.k(a), check.k(b)) else {
                continue;
            };
            if let Some((op, k)) = combine(inner, a, outer, b) {
                let immediate = m.i32(k);
                m.insts[i].op = Op::Bin(op, x, immediate);
            }
        }
    }
}

pub(super) fn compact(hash: u64, m: &mut Module) {
    if outdoor(hash) && super::super::placement::v7::geometry() {
        rewrite(m);
        m.v7_addresses();
    } else if v6(hash) {
        rewrite(m);
    }
}

#[test]
fn runtime_v6_packed_fields_preserve_unsigned_bits_and_shared_operands() {
    assert!(!outdoor(0x64ea_0f34_28db_6a24));
    for &hash in &[0x9037_76ba_469c_8bac, 0xadc5_c689_b055_2cc2] {
        assert!(outdoor(hash));
        assert_eq!(super::variant(hash, Mode::Grouped), Some(Mode::Grouped));
    }
    assert_eq!(combine(Bin::Shl, 32, Bin::LShr, 32), None);
    assert_eq!(combine(Bin::Shl, 7, Bin::AShr, 7), None);
    assert_eq!(
        combine(Bin::Add, u32::MAX, Bin::Add, 3),
        Some((Bin::Add, 2))
    );
    let mut shader = super::Shader::new(false);
    let m = &mut shader.m;
    let block = shader.entry;
    for shift in 0..32 {
        let x = m.i32(0xfa57_ba11);
        let amount = m.i32(shift);
        let hi = m.bin(block, Bin::Shl, x, amount);
        let out = m.bin(block, Bin::LShr, hi, amount);
        rewrite(m);
        assert!(matches!(Check(m).op(hi), Some(Op::Bin(Bin::Shl, ..))));
        let check = Check(m);
        let Some(Op::Bin(Bin::And, base, mask)) = check.op(out) else {
            panic!()
        };
        assert_eq!(*base, x);
        let mask = Check(m).k(*mask).unwrap();
        for word in [0u32, 1, u32::MAX, 0xfa57_ba11] {
            assert_eq!(word & mask, (word << shift) >> shift);
        }
    }
}

// Preserve the source digests of existing modes. Only remove the selector
// hooks. Changes to actual emitted instructions must still alter the keys.
pub(super) fn allocation() -> &'static str {
    static BEFORE: OnceLock<String> = OnceLock::new();
    BEFORE.get_or_init(|| {
        let src = include_str!("mesh_allocation.rs");
        let newline = if src.contains("\r\n") { "\r\n" } else { "\n" };
        src.replacen(
            &"#[path = \"mesh_outdoor.rs\"]\nmod outdoor;\n".replace('\n', newline),
            "",
            1,
        )
        .replacen(".or_else(|| outdoor::mode(hash))", "", 1)
        .replacen(&format!("    outdoor::feed(hash, f);{newline}"), "", 1)
        .replacen(
            &format!("        outdoor::compact(by_hash::current_hash(), &mut self.m);{newline}"),
            "",
            1,
        )
    })
}

pub(super) fn suffix() -> &'static str {
    static BEFORE: OnceLock<String> = OnceLock::new();
    BEFORE.get_or_init(|| {
        include_str!("mesh_suffix.rs")
            .replacen(
                "super::outdoor::allocation().to_string()",
                "include_str!(\"mesh_allocation.rs\").to_string()",
                1,
            )
            .replacen(
                "super::outdoor::allocation().as_bytes()",
                "include_bytes!(\"mesh_allocation.rs\").as_slice()",
                1,
            )
            .replacen(
                "super::outdoor::suffix().as_bytes()",
                "include_bytes!(\"mesh_suffix.rs\").as_slice()",
                1,
            )
    })
}

#[test]
fn runtime_v5_mesh_reuses_existing_paths_and_keys() {
    for hash in [
        0xadc5_c689_b055_2cc2,
        0x89a6_2261_7919_c92a,
        0x3a08_7a87_f2a2_ad3c,
        0x8f69_0b0f_5dbb_ce02,
        0xdb87_5f50_a166_bd91,
        0x0a2e_a81c_a59d_6510,
    ] {
        let selected = producer(hash).unwrap();
        assert_eq!(super::variant(hash, selected), Some(selected));
    }
    // Never retranslate the pixel workaround or unrelated meshes for V5.
    assert_eq!(producer(0x64ea_0f34_28db_6a24), None);
    assert_eq!(producer(0x3595_cb5d_0495_7f19), None);
    assert!(!allocation().contains("outdoor"));
    assert!(!suffix().contains("outdoor"));
}
