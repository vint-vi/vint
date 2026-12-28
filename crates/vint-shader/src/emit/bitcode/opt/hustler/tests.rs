use super::super::{Attr, Lookup, Term, pred, rows::Check};
use super::*;
use crate::emit::shader::Shader;

#[test]
fn exact_profiles_leave_unknown_and_native_pins_unchanged() {
    assert_eq!(PROGRAMS.len(), 53);
    assert!(PROGRAMS.windows(2).all(|w| w[0].0 < w[1].0));
    let mut selected = 0;
    for &(id, profile) in PROGRAMS {
        assert_eq!(policy(id, true, false), None);
        assert_eq!(policy(id, false, true), None);
        if matches!(profile, Standard | NoHoist) {
            assert_eq!(policy(id, true, true), None);
        } else {
            let (actual, options) = policy(id, true, true).unwrap();
            assert_eq!(actual, profile);
            assert_ne!(options, Policy::default());
            selected += 1;
        }
    }
    assert_eq!(selected, 43);
    for id in [
        0,
        0x39f0_e9ae_b156_a61c,
        0x2dc3_64df_5d32_78b8,
        0x940c_2635_dc13_12f4,
        0x8cb2_7ccf_2d50_c606,
        0x1171_43a2_78e9_a631,
    ] {
        assert_eq!(policy(id, true, true), None);
    }
    for (id, wide) in [
        (0x5cf0_0dc3_9042_edaf, false),
        (0x48e7_4d16_cbfa_45e3, true),
    ] {
        let (_, p) = policy(id, true, true).unwrap();
        assert_eq!(p.scope, Scope::Global);
        assert!(p.remat);
        assert_eq!(p.wide, wide);
    }
}

#[test]
fn restricted_value_numbering_preserves_intrablock_reuse() {
    let mut m = Module::default();
    let b = m.new_block();
    let (x, y) = (m.i32(1), m.i32(2));
    let V::Inst(id) = m.bin(b, Bin::Add, x, y) else {
        panic!()
    };
    for (scope, local) in [
        (Scope::BlockLocal, true),
        (Scope::PressureLocal, true),
        (Scope::Global, false),
        (Scope::FixedLocal, false),
    ] {
        let mut scoped = Scoped {
            scope,
            ..Scoped::default()
        };
        let mut global = InstSet::default();
        let mut undo = Vec::new();
        let mut get = |b| {
            let (table, _) = scoped.table(&m, b, id, Effect::Pure, &mut global, &mut undo);
            matches!(table.get_or_insert(&m.insts, &m.types, id), Lookup::Hit(_))
        };
        assert!(!get(0));
        assert!(get(0));
        assert_eq!(get(1), !local);
        assert!(get(1));
    }
}

fn reads(case: &str) -> (Shader, Vec<V>) {
    let mut s = Shader::new(false);
    let b = s.entry;
    let h = s.root_srv_handle(1);
    let (zero, four) = (s.m.i32(0), s.m.i32(4));
    let index = s.op(
        b,
        "flattenedThreadIdInGroup.i32",
        Attr::ReadNone,
        s.t.i32,
        96,
        &[],
    );
    let mask = s.m.i32(255);
    let byte = if case == "wrap" {
        index
    } else {
        s.m.bin(b, Bin::And, index, mask)
    };
    let base = s.m.bin(b, Bin::Shl, byte, four);
    let mut values = Vec::new();
    let count = if case == "valid" { 4 } else { 2 };
    for i in 0..count {
        if i == 1 && case == "barrier" {
            let scope = s.m.i32(9);
            s.op(b, "barrier", Attr::NoDuplicate, s.t.void, 80, &[scope]);
        }
        let handle = if i == 1 && case == "other" {
            s.root_srv_handle(2)
        } else {
            h
        };
        let bound = if i == 1 && case == "gap" { 8 } else { i * 4 };
        let off = s.m.i32(bound);
        let addr = if i == 0 {
            base
        } else {
            s.m.bin(b, Bin::Or, base, off)
        };
        let args = [handle, addr, s.m.undef(s.t.i32), s.m.i8(1), four];
        let raw = s.op(
            b,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &args,
        );
        if i == 1 && case == "status" {
            s.m.extract(b, raw, 4);
        }
        values.push(s.m.extract(b, raw, 0));
    }
    let mut sum = values[0];
    for &x in &values[1..] {
        sum = s.m.bin(b, Bin::Add, sum, x);
    }
    s.op(
        b,
        "storeOutput.f32",
        Attr::NoUnwind,
        s.t.void,
        5,
        &[zero, zero, zero, sum],
    );
    if case == "alias" {
        let undef = s.m.undef(s.t.i32);
        let mask = s.m.i8(1);
        s.op(
            b,
            "rawBufferStore.i32",
            Attr::NoUnwind,
            s.t.void,
            140,
            &[h, zero, undef, zero, undef, undef, undef, mask, four],
        );
    }
    s.m.terminate(b, Term::Ret);
    (s, values)
}

#[test]
fn exact_raw_window_retains_every_word_and_declines_unsafe_regions() {
    for case in ["gap", "wrap", "other", "barrier", "status", "alias"] {
        let (mut s, _) = reads(case);
        let old = s.m.blocks[s.entry].body.clone();
        assert_eq!(loads::coalesce(&mut s.m), 0, "{case}");
        assert_eq!(s.m.blocks[s.entry].body, old, "{case}");
    }
    let (mut s, values) = reads("valid");
    assert_eq!(loads::coalesce(&mut s.m), 3);
    let c = Check(&s.m);
    let mut first = None;
    for (i, v) in values.into_iter().enumerate() {
        let &Op::Extract(raw, lane) = c.op(v).unwrap() else {
            panic!()
        };
        assert_eq!(lane as usize, i);
        assert_eq!(raw, *first.get_or_insert(raw));
        assert!(c.raw(raw, 15).is_some());
    }
}

#[test]
fn cloned_addresses_stay_local_to_live_inputs_and_never_escape_to_a_phi() {
    for case in ["valid", "division", "wave", "phi", "loop", "expensive"] {
        let mut s = Shader::new(false);
        let e = s.entry;
        let [a, b, end] = [(); 3].map(|_| s.m.new_block());
        let x = s.op(
            e,
            "flattenedThreadIdInGroup.i32",
            Attr::ReadNone,
            s.t.i32,
            96,
            &[],
        );
        let k = s.m.i32(4);
        let op = if case == "division" {
            Bin::UDiv
        } else {
            Bin::Add
        };
        let sum = s.m.bin(e, op, x, k);
        let branch = s.m.cmp(e, pred::IULT, x, k);
        s.m.terminate(e, Term::CondBr(branch, a, b));
        let operand = if case == "expensive" { k } else { x };
        let readers = [a, b].map(|block| {
            let r = s.m.bin(block, Bin::Xor, sum, operand);
            s.m.terminate(block, Term::Br(end));
            r
        });
        match case {
            "wave" => {
                s.op(
                    a,
                    "waveReadLaneFirst.i32",
                    Attr::ReadOnly,
                    s.t.i32,
                    118,
                    &[sum],
                );
            }
            "phi" => {
                let p = s.m.phi(end, s.t.i32);
                s.m.set_phi(p, vec![(sum, a), (k, b)]);
            }
            "loop" => s.m.terminate(a, Term::CondBr(branch, a, end)),
            _ => {}
        }
        s.m.terminate(end, Term::Ret);
        let n = motion::rematerialize(&mut s.m, false);
        assert_eq!(n, usize::from(case == "valid"), "{case}");
        if n == 0 {
            continue;
        }
        let c = Check(&s.m);
        for (block, r) in [a, b].into_iter().zip(readers) {
            let &Op::Bin(Bin::Xor, actual, _) = c.op(r).unwrap() else {
                panic!()
            };
            assert_eq!(actual, V::Inst(s.m.blocks[block].body[0]));
            assert!(matches!(c.op(actual),Some(&Op::Bin(Bin::Add,l,r)) if l==x && r==k));
        }
    }
}

#[test]
fn loop_descriptor_pair_requires_a_direct_preheader_and_constant_binding() {
    for case in ["valid", "varying", "bypass"] {
        let mut s = Shader::new(false);
        let e = s.entry;
        let head = s.m.new_block();
        let exit = s.m.new_block();
        let zero = s.m.i32(0);
        let flag = s.m.bool(case == "varying");
        let kind = s.m.i8(0);
        let bind = s.m.aggregate(s.t.bind, &[zero, zero, zero, kind]);
        let raw = s.op(
            head,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[bind, zero, flag],
        );
        let handle = s.annotate(head, raw, 11, 0);
        s.m.terminate(
            e,
            if case == "bypass" {
                Term::CondBr(flag, head, exit)
            } else {
                Term::Br(head)
            },
        );
        s.m.terminate(head, Term::CondBr(flag, head, exit));
        s.m.terminate(exit, Term::Ret);
        let n = motion::loop_descriptors(&mut s.m);
        assert_eq!(n, if case == "valid" { 2 } else { 0 }, "{case}");
        if n > 0 {
            assert_eq!(V::Inst(s.m.blocks[e].body[0]), raw);
            assert_eq!(V::Inst(s.m.blocks[e].body[1]), handle);
            assert!(s.m.blocks[head].body.is_empty());
        }
    }
}
