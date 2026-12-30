//! The sorts of the sun shadows' tiles come to their end in every group.
//!
//! A group takes 1,024 tiles, a row of the picture after the other. Its threads
//! put down which kind of shadow their tiles want, all of them wait, and the
//! waves count each kind in group memory. Thread 0 clears that memory in front
//! and adds the counts of the waves up behind; the last pass adds what the
//! groups in front of its own have. All of it stands behind the question
//! whether the thread's own tile is in the picture and in the list. Where a
//! row of tiles is wider than the picture and thread 0 falls into the rest,
//! nobody clears, nobody adds up, and the shadows of up to 1,023 tiles go by
//! the numbers of another group or an older frame.
//!
//! The question goes. A tile that is not there has the word 0 for its kinds,
//! as the title has it, and that word wants none: its thread counts nothing and
//! puts no tile in a list. In a group with thread 0 in the picture the counts
//! are the same as before.

use enginehook_decompiler::clean::{Body, Clean, Compare, Join, Op, Stage, Stmt, Value};

/// The joins that `b` sets by lines of its own, with what they are set to.
fn sets(p: &Clean, b: Body) -> impl Iterator<Item = (Join, Value)> {
    p.body(b).iter().filter_map(|s| if let Stmt::Set(j, v) = *s { Some((j, v)) } else { None })
}

/// `v` is a compare for equality of the constant `k` and another value: that.
fn equals(p: &Clean, v: Value, k: u32) -> Option<Value> {
    let d = p.def(v);
    if d.op != Op::Compare(Compare::IntEq) {
        return None;
    }
    let [a, b] = [d.args[0], d.args[1]];
    match [p.constant(a), p.constant(b)] {
        [Some(c), None] if c == k => Some(b),
        [None, Some(c)] if c == k => Some(a),
        _ => None,
    }
}

/// The word of a tile: the join that is 0 where the join `there` is, and is set
/// where that is set to say yes.
fn word(p: &Clean, there: Join) -> Option<Join> {
    let zero = |j: Join| {
        let mut all = sets(p, p.main).filter(|s| s.0 == j);
        matches!([all.next(), all.next()], [Some((_, v)), None] if p.constant(v) == Some(0))
    };
    let mut arms = (0..p.bodies.len()).filter(|&b| b != p.main.0 as usize).map(|b| Body(b as u32));
    let arm = arms.find(|&b| sets(p, b).any(|s| s.0 == there))?;
    let mut others = sets(p, arm).filter(|s| s.0 != there);
    let ((word, _), None) = (others.next()?, others.next()) else { return None };
    let alone = arms.all(|b| sets(p, b).all(|(j, _)| j != there && j != word));
    (alone && zero(there) && zero(word)).then_some(word)
}

/// The place in the main body of the question, and what stands behind it.
fn find(p: &Clean) -> Option<(usize, Body)> {
    let join = |v: Value| if let Op::Join(j) = p.def(v).op { Some(j) } else { None };
    p.body(p.main).iter().enumerate().find_map(|(at, s)| {
        let Stmt::If { when, then, other } = *s else { return None };
        let waits = |s: &Stmt| matches!(*s, Stmt::Do(v) if matches!(p.def(v).op, Op::GroupBarrier { .. }));
        if !p.body(other).is_empty() || !p.body(then).iter().any(waits) {
            return None;
        }
        let word = word(p, join(equals(p, when, u32::MAX)?)?)?;
        // The first thing asked of the word is whether the tile wants a shadow
        // at all.
        let mut lines = p.body(then).iter().filter_map(|s| if let Stmt::Let(v) = *s { Some(v) } else { None });
        let bit = p.def(lines.next()?);
        let asked = bit.op == Op::And && bit.args[..2].iter().any(|&a| p.constant(a) == Some(1));
        let asked = asked && bit.args[..2].iter().any(|&a| join(a) == Some(word));
        (asked && equals(p, lines.next()?, 1).is_some_and(|v| std::ptr::eq(p.def(v), bit))).then_some((at, then))
    })
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let Stage::Compute { threads: [_, 1, 1] } = p.stage else { return false };
    let Some((at, then)) = find(p) else { return false };
    let lines = std::mem::take(&mut p.bodies[then.0 as usize]);
    p.bodies[p.main.0 as usize].splice(at..=at, lines);
    true
}
