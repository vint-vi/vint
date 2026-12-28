use super::*;
use crate::emit::{bitcode::Attr, shader::Shader};

#[test]
fn only_selected_rdna_programs_use_the_effective_mode() {
    for s in ["", "0", "true", "4", "all"] {
        assert_eq!(parse(s), 0);
    }
    assert_eq!(parse(" 1 "), HEAP | LIGHTS);
    assert_eq!(parse("2"), HEAP);
    assert_eq!(parse("3"), LIGHTS);
    assert_eq!(selected(STANDARD ^ 1), 0);
    assert_eq!(selected(0), 0);
    for mode in [0, HEAP, LIGHTS, HEAP | LIGHTS] {
        assert_eq!(effective(mode, false, true, true), 0);
        assert_eq!(effective(mode, true, false, true), 0);
        assert_eq!(effective(mode, true, true, false), mode & LIGHTS);
        assert_eq!(effective(mode, true, true, true), mode);
    }
}

#[test]
fn only_the_six_profiled_material_variants_are_candidates() {
    for id in [
        "48e74d16cbfa45e3",
        "21e71a8255a23fba",
        "e3bcc5316b65b7b0",
        "a944b2f732760372",
        "1702071f810bed34",
        "1cd9bc634417a981",
    ] {
        let hash = u64::from_str_radix(id, 16).unwrap();
        assert!(candidate(hash), "{id}");
        assert!(!candidate(hash ^ 1), "{id}");
    }
    // Directional translucency, directional skin and the vertex stage
    // shared by these materials have independent identities.
    for hash in [
        0xa9a0_b814_cd93_8ec0,
        0x0199_9631_eaaf_e981,
        0x25eb_c920_75b6_2822,
    ] {
        assert!(!candidate(hash));
    }
}

fn first_lane(s: &mut Shader, b: usize, own: V) -> V {
    s.op(
        b,
        "waveReadLaneFirst.i32",
        Attr::NoUnwind,
        s.t.i32,
        118,
        &[own],
    )
}

fn calls(m: &Module, name: &str) -> usize {
    m.blocks.iter().flat_map(|b| &b.body).filter(|&&i| {
        matches!(m.insts[i as usize].op, Op::Call(f, _) if m.funcs[f as usize].name == name)
    }).count()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Descriptor {
    Texture,
    Buffer,
    NonUniform,
    Sampler,
    OtherBinding,
    OtherWord,
    OtherAlignment,
    OtherElementOffset,
    InvalidShift,
    LaneOffset,
    LaneSelect,
    SharedClamp,
    SharedFirst,
}

fn descriptor(kind: Descriptor) -> (Module, V, V, V) {
    let mut s = Shader::new(true);
    let b = s.entry;
    let table = s.root_srv_handle(if kind == Descriptor::OtherBinding {
        253
    } else {
        SLOT_TABLES
    });
    let ud = s.user_data_handle();
    let (zero, two, five) = (s.m.i32(0), s.m.i32(2), s.m.i32(5));
    let cb = s.op(
        b,
        "cbufferLoadLegacy.i32",
        Attr::ReadOnly,
        s.t.cbuf_ret,
        59,
        &[ud, two],
    );
    let word = s.m.extract(
        b,
        cb,
        match kind {
            Descriptor::Buffer => 1,
            Descriptor::OtherWord => 2,
            _ => 0,
        },
    );
    let ptr = s.m.global("scratch", s.t.i32, 3);
    let lane = s.m.load(b, ptr);
    let offset = if kind == Descriptor::LaneOffset {
        lane
    } else {
        s.m.i32(864)
    };
    let addr = s.m.bin(b, Bin::Add, word, offset);
    let shift = if kind == Descriptor::InvalidShift {
        s.m.i32(32)
    } else {
        five
    };
    let index = s.m.bin(b, Bin::LShr, addr, shift);
    let byte = s.m.bin(b, Bin::Shl, index, two);
    let (undefined, mask, align) = (s.m.undef(s.t.i32), s.m.i8(1), s.m.i32(4));
    let element = if kind == Descriptor::OtherElementOffset {
        lane
    } else {
        undefined
    };
    let alignment = if kind == Descriptor::OtherAlignment {
        s.m.i32(8)
    } else {
        align
    };
    let result = s.op(
        b,
        "rawBufferLoad.f32",
        Attr::ReadOnly,
        s.t.res_ret,
        139,
        &[table, byte, element, mask, alignment],
    );
    let bits = s.m.extract(b, result, 0);
    let mut slot = s.m.cast(b, Cast::Bitcast, bits, s.t.i32);
    if matches!(kind, Descriptor::Buffer | Descriptor::LaneSelect) {
        let (shift, heap) = (s.m.i32(31), s.m.i32(606783));
        let sign = if kind == Descriptor::LaneSelect {
            lane
        } else {
            slot
        };
        let high = s.m.bin(b, Bin::LShr, sign, shift);
        let test = s.m.cmp(b, pred::NE, high, zero);
        slot = s.m.select(b, test, heap, slot);
    }
    let first = first_lane(&mut s, b, slot);
    let cap = s.m.i32(999999);
    let clamp = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[first, cap]);
    let sampler = s.m.bool(kind == Descriptor::Sampler);
    let varying = s.m.bool(kind == Descriptor::NonUniform);
    let h = s.op(
        b,
        "createHandleFromHeap",
        Attr::ReadNone,
        s.t.handle,
        218,
        &[clamp, sampler, varying],
    );
    let h = s.annotate(b, h, 11, 0);
    let data = s.op(
        b,
        "rawBufferLoad.f32",
        Attr::ReadOnly,
        s.t.res_ret,
        139,
        &[h, zero, undefined, mask, align],
    );
    let bits = s.m.extract(b, data, 0);
    let value = s.m.cast(b, Cast::Bitcast, bits, s.t.i32);
    s.m.store(b, ptr, value);
    if kind == Descriptor::SharedClamp {
        s.m.store(b, ptr, clamp);
    }
    if kind == Descriptor::SharedFirst {
        s.m.store(b, ptr, first);
    }
    s.m.terminate(b, Term::Ret);
    (s.m, slot, clamp, cap)
}

#[test]
fn only_clamped_uniform_descriptor_reads_from_the_two_fixed_lists_change() {
    use Descriptor::*;
    for kind in [Texture, Buffer, SharedFirst] {
        let (mut m, slot, clamp, cap) = descriptor(kind);
        assert_eq!(m.tiled_heap_indices(), 1, "{kind:?}");
        assert_eq!(
            m.tiled_call(clamp, "dx.op.binary.i32", 40),
            Some(&[slot, cap][..])
        );
        assert_eq!(m.tiled_heap_indices(), 0);
        m.optimise(super::super::MODULE);
        assert_eq!(
            calls(&m, "dx.op.waveReadLaneFirst.i32"),
            usize::from(kind == SharedFirst)
        );
        assert_eq!(calls(&m, "dx.op.createHandleFromHeap"), 1);
        assert_eq!(calls(&m, "dx.op.rawBufferLoad.f32"), 2);
    }
    for kind in [
        NonUniform,
        Sampler,
        OtherBinding,
        OtherWord,
        OtherAlignment,
        OtherElementOffset,
        InvalidShift,
        LaneOffset,
        LaneSelect,
        SharedClamp,
    ] {
        let (mut m, ..) = descriptor(kind);
        let before = m.write();
        assert_eq!(m.tiled_heap_indices(), 0, "{kind:?}");
        assert_eq!(m.write(), before, "{kind:?}");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopCase {
    Normal,
    KeepFirst,
    LaneSeed,
    LaneStep,
    OtherFirst,
    OtherHelper,
    ReversedSelect,
}

fn light_loop(bits: bool, case: LoopCase) -> Module {
    let mut s = Shader::new(true);
    let entry = s.entry;
    let [head, latch, exit] = [(); 3].map(|_| s.m.new_block());
    let ptr = s.m.global("light", s.t.i32, 3);
    let lane = s.m.load(entry, ptr);
    let (zero, one, mask) = (s.m.i32(0), s.m.i32(1), s.m.i32(31));
    let (min, unsigned, or) = (s.m.i8(2), s.m.i8(1), s.m.i8(1));
    let seed = if case == LoopCase::LaneSeed {
        lane
    } else if bits {
        s.op(
            entry,
            "waveActiveBit.i32",
            Attr::NoUnwind,
            s.t.i32,
            120,
            &[lane, or],
        )
    } else {
        s.op(
            entry,
            "waveActiveOp.i32",
            Attr::NoUnwind,
            s.t.i32,
            119,
            &[lane, min, unsigned],
        )
    };
    s.m.terminate(entry, Term::Br(head));
    let own = s.m.phi(head, s.t.i32);
    let other = if case == LoopCase::OtherFirst {
        lane
    } else {
        own
    };
    let first = first_lane(&mut s, head, other);
    let helper = if case == LoopCase::OtherHelper {
        s.m.cmp(head, pred::NE, lane, zero)
    } else {
        s.op(head, "isHelperLane.i1", Attr::ReadOnly, s.t.i1, 221, &[])
    };
    let current = if case == LoopCase::ReversedSelect {
        s.m.select(head, helper, first, own)
    } else {
        s.m.select(head, helper, own, first)
    };
    if case == LoopCase::KeepFirst {
        s.m.store(head, ptr, first);
    }
    s.m.store(head, ptr, current);
    s.m.terminate(head, Term::Br(latch));
    let operand = if case == LoopCase::LaneStep {
        lane
    } else {
        current
    };
    let next = if bits {
        let lo = s.op(
            latch,
            "unaryBits.i32",
            Attr::ReadNone,
            s.t.i32,
            32,
            &[operand],
        );
        let lo = s.m.bin(latch, Bin::And, lo, mask);
        let lo = s.m.bin(latch, Bin::And, lo, mask);
        let bit = s.m.bin(latch, Bin::Shl, one, lo);
        // The captured programs put the bit first. Value numbering can
        // also expose the opposite order of this commutative operation.
        if case == LoopCase::KeepFirst {
            s.m.bin(latch, Bin::Xor, current, bit)
        } else {
            s.m.bin(latch, Bin::Xor, bit, current)
        }
    } else {
        s.m.bin(latch, Bin::Add, operand, one)
    };
    let mut values = vec![(seed, entry), (next, latch)];
    if bits {
        values.reverse();
    }
    s.m.set_phi(own, values);
    let end = if bits { zero } else { mask };
    let keep = s.m.cmp(latch, pred::NE, next, end);
    s.m.terminate(latch, Term::CondBr(keep, head, exit));
    s.m.terminate(exit, Term::Ret);
    s.m
}

#[test]
fn only_uniform_light_inductions_drop_the_helper_select_and_keep_source_operations() {
    use LoopCase::*;
    for bits in [false, true] {
        for case in [Normal, KeepFirst] {
            let mut m = light_loop(bits, case);
            m.optimise(super::super::MODULE & !DEAD);
            assert_eq!(m.tiled_light_indices(), 1, "{bits} {case:?}");
            m.optimise(super::super::MODULE);
            assert_eq!(calls(&m, "dx.op.isHelperLane.i1"), 0);
            assert_eq!(
                calls(&m, "dx.op.waveReadLaneFirst.i32"),
                usize::from(case == KeepFirst)
            );
            assert_eq!(calls(&m, "dx.op.waveActiveOp.i32"), usize::from(!bits));
            assert_eq!(calls(&m, "dx.op.waveActiveBit.i32"), usize::from(bits));
            assert_eq!(calls(&m, "dx.op.unaryBits.i32"), usize::from(bits));
            assert_eq!(m.tiled_light_indices(), 0);
        }
        for case in [LaneSeed, LaneStep, OtherFirst, OtherHelper, ReversedSelect] {
            let mut m = light_loop(bits, case);
            let before = m.write();
            assert_eq!(m.tiled_light_indices(), 0, "{bits} {case:?}");
            assert_eq!(m.write(), before, "{bits} {case:?}");
        }
    }
}
