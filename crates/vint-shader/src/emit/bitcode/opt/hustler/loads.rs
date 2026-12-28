//! The wide profiles coalesce only the dwords actually loaded. Unlike a
//! speculative vector read this requires a proof for the original clamps,
//! an identical raw SRV and a single, ordered, gap-free sequence in a block.

use super::super::{Bin, Effect, MdDef, Module, Op, Term, V, for_each_operand, rows::Check};
use crate::emit::shader::RAW_BYTE_LIMIT;

#[derive(Clone, Copy)]
struct Run {
    first: u32,
    handle: V,
    base: Option<V>,
    byte: u32,
    words: u32,
}

// Never treat adjacent constants inside two clamped or carry-adjusted
// addresses as adjacent reads unless both final byte offsets are proven.
fn offset(check: &Check<'_>, address: V) -> Option<(Option<V>, u32)> {
    if let Some(k) = check.k(address) {
        return (k <= RAW_BYTE_LIMIT && k % 4 == 0).then_some((None, k));
    }
    let address = check.unclamped(address)?;
    if let Some(k) = check.k(address) {
        return (k <= RAW_BYTE_LIMIT && k % 4 == 0).then_some((None, k));
    }
    let (base, byte) = match check.op(address)? {
        &Op::Bin(kind @ (Bin::Add | Bin::Or), x, y) => {
            let (base, byte) = if let Some(n) = check.k(y) {
                (x, n)
            } else if let Some(n) = check.k(x) {
                (y, n)
            } else {
                (address, 0)
            };
            if kind == Bin::Or && byte != 0 {
                let width = byte.checked_add(1)?.checked_next_power_of_two()?;
                if !check.0.record_aligned(base, width, 6) {
                    return None;
                }
            }
            (base, byte)
        }
        _ => (address, 0),
    };
    (byte % 4 == 0
        && check.0.record_aligned(base, 4, 6)
        && check
            .0
            .fits_unsigned(base, RAW_BYTE_LIMIT.checked_sub(byte)?, 8))
    .then_some((Some(base), byte))
}

fn read(check: &Check<'_>, i: u32) -> Option<Run> {
    let (handle, addr) = check.raw(V::Inst(i), 1)?;
    check.annotated(handle, &[11, 0])?;
    let (base, byte) = offset(check, addr)?;
    Some(Run {
        first: i,
        handle,
        base,
        byte,
        words: 1,
    })
}

pub(super) fn coalesce(m: &mut Module) -> usize {
    // A status or aggregate use would observe the widened instruction.
    let mut opaque = vec![false; m.insts.len()];
    let mut reject = |v| {
        if let V::Inst(i) = v {
            opaque[i as usize] = true
        }
    };
    for md in &m.mds {
        if let MdDef::Value(_, v) = md {
            reject(*v);
        }
    }
    for block in &m.blocks {
        for &id in block.phis.iter().chain(&block.body) {
            let op = &m.insts[id as usize].op;
            if !matches!(op, Op::Extract(_, 0)) {
                for_each_operand(op, &mut reject);
            }
        }
        if let Some(Term::CondBr(v, ..)) = block.term {
            reject(v);
        }
    }

    let check = Check(m);
    let effects = m.effects();
    let ff = m.fixed_funcs();
    let every = !m.stores_to_buffers();
    let mut changed = 0;
    let mut lanes = vec![None; m.insts.len()];
    let mut widths = vec![0u8; m.insts.len()];
    for block in &m.blocks {
        let mut last: Option<Run> = None;
        for &id in &block.body {
            let class = m.class(&effects, id);
            if matches!(class, Effect::Writes | Effect::Lanes) {
                last = None;
                continue;
            }
            if class != Effect::Reads || opaque[id as usize] || !m.fixed_read(id, every, &ff) {
                continue;
            }
            let Some(next) = read(&check, id) else {
                continue;
            };
            if let Some(run) = &mut last
                && run.handle == next.handle
                && run.base == next.base
                && run.words < 4
                && run.byte + run.words * 4 == next.byte
            {
                lanes[id as usize] = Some((V::Inst(run.first), run.words));
                run.words += 1;
                widths[run.first as usize] = (1u8 << run.words) - 1;
                changed += 1;
            } else {
                last = Some(next);
            }
        }
    }
    if changed == 0 {
        return 0;
    }
    let masks = [m.i8(3), m.i8(7), m.i8(15)];
    for block in &m.blocks {
        for &i in &block.body {
            match &mut m.insts[i as usize].op {
                Op::Call(_, args) if widths[i as usize] != 0 => {
                    args[4] = masks[widths[i as usize].count_ones() as usize - 2];
                }
                Op::Extract(src, lane) => {
                    if let V::Inst(raw) = *src
                        && let Some((first, n)) = lanes[raw as usize]
                    {
                        *src = first;
                        *lane = n;
                    }
                }
                _ => {}
            }
        }
    }
    // Remove the unused scalar addresses too, after remapping every use.
    m.drop_dead();
    changed
}
