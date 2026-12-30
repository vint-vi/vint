//! The late reads of a fog step start together.
//!
//! A thread of the march walks one view ray. A step reads some twenty textures
//! and more, one group behind the other. Behind the shadows come the sky's light,
//! a table by distance, the light close by and the ground's map, each with a wait
//! of its own, though the places of all hang on nothing but the step's own place.
//! The last waves of the pass run alone, and their time is the sum of the waits.
//!
//! Now these reads start together where the first of them stood, in one piece of
//! code, and the old lines take what they gave. The one that the title makes
//! behind a condition stands there behind the same condition: a step makes the
//! reads it made, of the same texels, and no other. Nothing that is read is
//! written by the program, and no store of the step lies between the old place
//! and the new.
//!
//! The piece stands behind a question, or AMD's compiler puts each read back in
//! front of its first use (the card's code did not). The question is the title's
//! own: whether the step's number is past the most a ray may take. It never is,
//! for the march ends there, and that is proven here on the program before it is
//! used; the compiler does not see it, so the piece stays whole.
//!
//! Not at the top of the step, with the fog's volumes: that saves one wait more,
//! and holds the texels through the shadows, for which the programs with cloud
//! need 168 registers in place of 144. Nor the reads behind the other conditions:
//! each piece of code behind a condition has its own wait, and only the first
//! shares that of the reads in front of it.
//!
//! The form, and what the row takes of it:
//! - the march: the one loop outside every other that reads textures, with one
//!   way out, the question that is its last line, and a number that starts at a
//!   constant, grows by one, and is held against the most in that question;
//! - the shadows: the step's first line with a loop in it;
//! - behind them [`EVERY`] reads that every step makes at a place known where the
//!   first of them stands, and behind a condition known there one read more, the
//!   first of such.
//!
//! The thirty-two programs of the march have it.

use std::collections::{BTreeMap, BTreeSet};

use enginehook_decompiler::clean::{
    AccessId, Body, Class, Clean, Compare, Def, Join, Loop, Op, Stmt, Ty, Value, What, each_line,
};

/// The reads behind the shadows that every step makes: the sky's light in two
/// textures, a table by distance, the ground's map.
pub(crate) const EVERY: usize = 4;

/// The read of a texture that `v` is, each lane's own.
fn reads(p: &Clean, v: Value) -> bool {
    let Op::Access(id) = p.def(v).op else { return false };
    let a = p.access(id);
    let class = a.on.map(|on| p.resources[on.resource.0 as usize].class);
    class == Some(Class::Read) && matches!(a.what, What::Load { .. } | What::Sample { .. }) && !p.def(v).uniform
}

/// The loops outside every other that read textures.
fn marches(p: &Clean, b: Body, found: &mut Vec<(Loop, Body)>) {
    for &s in p.body(b) {
        match s {
            Stmt::If { then, other, .. } => {
                marches(p, then, found);
                marches(p, other, found);
            }
            Stmt::Loop { name, body } => {
                let mut some = false;
                each_line(p, body, &mut |s| some |= matches!(s, Stmt::Let(v) if reads(p, v)));
                if some {
                    found.push((name, body));
                }
            }
            _ => {}
        }
    }
}

/// Whether `v` being `is` says that `past` is false.
fn denies(p: &Clean, v: Value, is: bool, past: Value) -> bool {
    if v == past {
        return !is;
    }
    let [a, b, c, _] = p.def(v).args;
    match (p.def(v).op, is) {
        (Op::BoolNot, _) => denies(p, a, !is, past),
        (Op::BoolOr, false) | (Op::BoolAnd, true) => denies(p, a, is, past) || denies(p, b, is, past),
        (Op::BoolOr, true) | (Op::BoolAnd, false) => denies(p, a, is, past) && denies(p, b, is, past),
        (Op::Select, _) => denies(p, b, is, past) && denies(p, c, is, past),
        _ => false,
    }
}

/// The step's number and the most it can be, proven.
fn number(p: &Clean, name: Loop, body: Body) -> Option<(Value, Value)> {
    let lines = p.body(body);
    let mut leaves = 0;
    each_line(p, body, &mut |s| {
        leaves += usize::from(s == Stmt::Break(name) || s == Stmt::Continue(name) || matches!(s, Stmt::Return | Stmt::Kill));
    });
    let &Stmt::If { when, then, other } = lines.last()? else { return None };
    let goes_on = match (p.body(then), p.body(other)) {
        ([], [s]) if *s == Stmt::Break(name) => true,
        ([s], []) if *s == Stmt::Break(name) => false,
        _ => return None,
    };
    if leaves != 1 {
        return None;
    }
    lines.iter().find_map(|s| {
        // The question: the most is less than the next number.
        let &Stmt::Let(past) = s else { return None };
        let d = p.def(past);
        let (Op::Compare(Compare::SignedLt), [most, next, ..]) = (d.op, d.args) else { return None };
        if p.def(next).op != Op::IntAdd {
            return None;
        }
        let end = p.constant(most)?;
        let [turn, one, ..] = p.def(next).args;
        let Op::Join(join) = p.def(turn).op else { return None };
        // It is set in front of the loop, to a constant, and once in it, to the next.
        let (mut all, mut within) = (vec![], vec![]);
        each_line(p, p.main, &mut |s| all.extend(if let Stmt::Set(j, v) = s { (j == join).then_some(v) } else { None }));
        each_line(p, body, &mut |s| within.extend(if let Stmt::Set(j, v) = s { (j == join).then_some(v) } else { None }));
        let first = all.iter().find(|&&v| v != next).and_then(|&v| p.constant(v))?;
        let sets = (all.len(), &within[..]) == (2, &[next]) && lines.contains(&Stmt::Set(join, next));
        let read = lines.iter().take_while(|s| !matches!(s, Stmt::Set(..))).any(|s| *s == Stmt::Let(turn));
        let small = first <= end && end < i32::MAX as u32;
        (sets && read && small && p.constant(one) == Some(1) && denies(p, when, goes_on, past)).then_some((turn, most))
    })
}

/// Where a line of the step is.
#[derive(Clone, PartialEq)]
struct Home {
    /// The conditions around it, each with the side taken.
    way: Vec<(Value, bool)>,
    /// The step's own line that holds it.
    line: usize,
}

struct Step<'a> {
    p: &'a Clean,
    homes: BTreeMap<Value, Home>,
    /// Every value made in the step, those of its loops too.
    made: BTreeSet<Value>,
    /// Where the reads are to start: what the step's own lines made in front of
    /// it is there.
    from: usize,
}

impl Step<'_> {
    fn walk(&mut self, b: Body, way: &mut Vec<(Value, bool)>, line: Option<usize>, order: &mut Vec<Value>) {
        for (n, &s) in self.p.body(b).iter().enumerate() {
            let line = line.unwrap_or(n);
            match s {
                Stmt::Let(v) => {
                    self.homes.insert(v, Home { way: way.clone(), line });
                    order.push(v);
                }
                Stmt::If { when, then, other } => {
                    for (side, body) in [(true, then), (false, other)] {
                        way.push((when, side));
                        self.walk(body, way, Some(line), order);
                        way.pop();
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether `v` can be worked out where the reads are to start, behind `way`; `need`
    /// gets the lines for it that are not there, each behind what it needs.
    fn known(&self, v: Value, way: &[(Value, bool)], need: &mut Vec<Value>) -> bool {
        if !self.made.contains(&v) || need.contains(&v) {
            return true;
        }
        // Made in a loop of the step.
        let Some(home) = self.homes.get(&v) else { return false };
        if home.way.is_empty() && home.line < self.from {
            return true;
        }
        if !way.starts_with(&home.way) {
            return false;
        }
        let d = self.p.def(v);
        let fine = match d.op {
            Op::Access(id) => {
                let a = self.p.access(id);
                let class = a.on.map(|on| self.p.resources[on.resource.0 as usize].class);
                // Numbers of the title, no texture.
                matches!(a.what, What::Load { .. }) && (class == Some(Class::Constants) || class == Some(Class::Read) && d.uniform)
            }
            op => op.pure(),
        };
        let mut all = fine;
        self.p.each_arg(v, |a| all = all && self.known(a, way, need));
        if all {
            need.push(v);
        }
        all
    }
}

/// The line of the step that has the first effect; no read crosses it.
fn effect(p: &Clean, lines: &[Stmt]) -> usize {
    let acts = |s: &Stmt| {
        let mut acts = matches!(s, Stmt::Do(_));
        let mut inner = |b: Body| each_line(p, b, &mut |s| acts |= matches!(s, Stmt::Do(_)));
        match *s {
            Stmt::If { then, other, .. } => {
                inner(then);
                inner(other);
            }
            Stmt::Loop { body, .. } => inner(body),
            _ => {}
        }
        acts
    };
    lines.iter().position(acts).unwrap_or(lines.len())
}

/// `v` written again with the names that `new` has for what it is made from.
fn again(p: &mut Clean, v: Value, new: &BTreeMap<Value, Value>) -> Value {
    let mut def: Def = *p.def(v);
    let name = |v: &mut Value| *v = new.get(v).copied().unwrap_or(*v);
    def.args.iter_mut().filter(|a| **a != Value::NONE).for_each(name);
    if let Op::Access(id) = def.op {
        let mut a = *p.access(id);
        a.each_value_mut(name);
        p.accesses.push(a);
        def.op = Op::Access(AccessId(p.accesses.len() as u32 - 1));
    }
    p.add(def)
}

/// A line that makes nothing of the type `ty`: what the joins hold where no read is made.
fn nothing(p: &mut Clean, ty: Ty, out: &mut Vec<Stmt>) -> Value {
    let plain = |op, ty, args| Def { op, ty, args, uniform: true, precise: false, place: u32::MAX };
    let zero = p.add(plain(Op::Constant(0), Ty::one(ty.scalar), [Value::NONE; 4]));
    if ty.width == 1 {
        return zero;
    }
    let mut args = [Value::NONE; 4];
    args[..usize::from(ty.width)].fill(zero);
    let all = p.add(plain(Op::Vector, ty, args));
    out.push(Stmt::Let(all));
    all
}

pub(crate) fn together(p: &mut Clean) -> bool {
    let mut found = vec![];
    marches(p, p.main, &mut found);
    let [(name, body)] = found[..] else { return false };
    let Some((turn, most)) = number(p, name, body) else { return false };
    let lines = p.body(body).to_vec();
    let walks = |s: &Stmt| {
        let mut some = matches!(s, Stmt::Loop { .. });
        if let Stmt::If { then, other, .. } = *s {
            for b in [then, other] {
                each_line(p, b, &mut |s| some |= matches!(s, Stmt::Loop { .. }));
            }
        }
        some
    };
    let Some(shadows) = lines.iter().position(walks) else { return false };
    let texture = |s: &Stmt| matches!(*s, Stmt::Let(v) if reads(p, v));
    let Some(from) = lines[shadows..].iter().position(texture).map(|n| n + shadows) else { return false };
    let mut step = Step { p, homes: BTreeMap::new(), made: BTreeSet::new(), from };
    let mut order = vec![];
    step.walk(body, &mut vec![], None, &mut order);
    each_line(p, body, &mut |s| {
        if let Stmt::Let(v) | Stmt::Do(v) = s {
            step.made.insert(v);
        }
    });
    let effect = effect(p, &lines);
    let texels = order.iter().copied().filter(|v| reads(p, *v) && (from..effect).contains(&step.homes[v].line));
    // The reads of every step and the lines they need, and the first behind a condition.
    let (mut every, mut up, mut one) = (vec![], vec![], None);
    for v in texels {
        let way = &step.homes[&v].way[..];
        let mut need = up.clone();
        let mut fine = way.len() <= 1 && (way.is_empty() || one.is_none());
        for &(when, _) in way {
            fine = fine && step.known(when, &[], &mut need);
        }
        p.each_arg(v, |a| fine = fine && step.known(a, way, &mut need));
        if !fine {
            continue;
        }
        match way {
            [] => every.push(v),
            &[way, ..] => {
                // Its own lines stay behind the condition.
                let own: Vec<Value> = need.iter().copied().filter(|n| !step.homes[n].way.is_empty()).collect();
                need.retain(|n| !own.contains(n));
                one = Some((way, own, v));
            }
        }
        up = need;
    }
    let (true, Some(((when, side), own, late))) = (every.len() == EVERY, one) else { return false };

    let mut front: Vec<Stmt> = up.iter().map(|&v| Stmt::Let(v)).collect();
    let join = |p: &mut Clean, front: &mut Vec<Stmt>, v: Value| {
        let ty = p.ty(v);
        let zero = nothing(p, ty, front);
        p.joins.push(ty);
        let join = Join(p.joins.len() as u32 - 1);
        front.push(Stmt::Set(join, zero));
        join
    };
    let take = |p: &mut Clean, v: Value, join: Join| {
        let old = &mut p.values[v.0 as usize];
        old.op = Op::Join(join);
        old.args = [Value::NONE; 4];
    };
    let mut piece = vec![];
    for &v in &every {
        let j = join(p, &mut front, v);
        let read = again(p, v, &BTreeMap::new());
        piece.extend([Stmt::Let(read), Stmt::Set(j, read)]);
        take(p, v, j);
    }
    let (mut new, mut inner) = (BTreeMap::new(), vec![]);
    for v in own {
        let line = again(p, v, &new);
        inner.push(Stmt::Let(line));
        new.insert(v, line);
    }
    let j = join(p, &mut front, late);
    let read = again(p, late, &new);
    inner.extend([Stmt::Let(read), Stmt::Set(j, read)]);
    take(p, late, j);
    p.bodies.extend([inner, vec![]]);
    let [some, none] = [2, 1].map(|back| Body((p.bodies.len() - back) as u32));
    let (then, other) = if side { (some, none) } else { (none, some) };
    piece.push(Stmt::If { when, then, other });
    let uniform = p.def(turn).uniform;
    let past = p.add(Def {
        op: Op::Compare(Compare::SignedLt),
        ty: Ty::BOOL,
        args: [most, turn, Value::NONE, Value::NONE],
        uniform,
        precise: false,
        place: u32::MAX,
    });
    p.bodies.extend([vec![], piece]);
    let [then, other] = [2, 1].map(|back| Body((p.bodies.len() - back) as u32));
    front.extend([Stmt::Let(past), Stmt::If { when: past, then, other }]);
    let mut out = lines[..from].to_vec();
    out.extend(front);
    out.extend(lines[from..].iter().filter(|s| !matches!(**s, Stmt::Let(v) if up.contains(&v))));
    p.bodies[body.0 as usize] = out;
    true
}
