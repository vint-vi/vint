//! An index of the hair finds its record by a search, not by asking one record
//! after the other.
//!
//! One pass writes the index buffer of all hair, a lane for an index, and each
//! asks the records in turn whose range it is in: up to 1024. The engine appends
//! them with a running total, so their ranges ascend and never share an index,
//! and the record of an index is the last one that starts at or before it. Now
//! the wave looks for the one of its first index together, a record a lane: two
//! steps for 1024. Where another record starts in the wave, each lane then
//! halves what is left between the two.
//!
//! What a lane does with its record is untouched, and so is the question whether
//! the index is in its range: a record that does not hold it is none, as before.
//!
//! The form: the group is one wave whose lanes stand side by side, and one loop
//! asks the records from the first to the last and does nothing else. That the
//! records ascend is the engine's doing and not in the program: it was read there
//! for the program in the list, so no other gets this, and records made at random
//! give another answer.

use enginehook_decompiler::clean::{
    Access, AccessId, Address, Body, Class, Clean, Compare, Def, Input, Join, Loop, Op, Stage, Stmt, Ty, Value, What,
};

const LANES: u32 = 64;

/// The loop that asks the records.
struct Form {
    /// The body it is in, and the line; in front of it the counter is set to 0.
    at: (Body, usize),
    /// The lines of a turn up to its question, that, and whether it asks for a
    /// record that does not hold the index.
    turn: Vec<Stmt>,
    when: Value,
    not: bool,
    counter: Join,
    /// Where the record that was found goes, its number, and that of none.
    out: Join,
    record: Value,
    none: Value,
    /// The number of the first record, and how many there are.
    first: Value,
    count: Value,
    /// The read of a record's start, its bits, and the lane's index.
    start: Access,
    mask: Value,
    index: Value,
}

/// The operands of `v`, if it is made by `op`.
fn of(p: &Clean, v: Value, op: Op) -> Option<[Value; 2]> {
    let d = p.def(v);
    (d.op == op).then(|| [d.args[0], d.args[1]])
}

/// The other operand of `v = op(known, other)`, in any order.
fn beside(p: &Clean, v: Value, op: Op, known: impl Fn(Value) -> bool) -> Option<Value> {
    let [a, b] = of(p, v, op)?;
    if known(a) { Some(b) } else { known(b).then_some(a) }
}

fn form(p: &Clean) -> Option<Form> {
    if p.wave != 64 || p.stage != (Stage::Compute { threads: [LANES, 1, 1] }) {
        return None;
    }
    let mut loops = (0..p.bodies.len() as u32).map(Body).flat_map(|b| {
        let lines = p.body(b).iter().enumerate();
        lines.filter_map(move |(n, s)| if let Stmt::Loop { name, body } = *s { Some((b, n, name, body)) } else { None })
    });
    let (Some((b, n, name, body)), None) = (loops.next(), loops.next()) else { return None };
    let Stmt::Set(counter, zero) = *p.body(b).get(n.checked_sub(1)?)? else { return None };
    let (&Stmt::If { when, then, other }, turn) = p.body(body).split_last()? else { return None };
    let (held, not) = if p.def(when).op == Op::BoolNot { (p.def(when).args[0], true) } else { (when, false) };
    let (hit, miss) = if not { (other, then) } else { (then, other) };
    // Nothing but numbers and reads up to the question.
    let quiet = |s: &Stmt| match *s {
        Stmt::Let(v) => match p.def(v).op {
            Op::Access(a) => {
                let a = p.access(a);
                a.on.is_some_and(|on| p.resources[on.resource.0 as usize].class == Class::Read) && matches!(a.what, What::Load { .. })
            }
            op => op.pure() || op == Op::Join(counter),
        },
        _ => false,
    };
    let (&[Stmt::Set(out, record), Stmt::Break(left)], &[Stmt::Let(next), .., Stmt::Set(again, moved), Stmt::If { when: end, then: last, other: more }]) =
        (p.body(hit), p.body(miss))
    else {
        return None;
    };
    let &[Stmt::Set(also, none), Stmt::Break(gone)] = p.body(last) else { return None };
    let one = |v: Value| p.constant(v) == Some(1);
    let now = beside(p, next, Op::IntAdd, one)?;
    let [count, reached] = of(p, end, Op::Compare(Compare::UnsignedLe))?;
    let counted = p.constant(zero) == Some(0) && p.def(now).op == Op::Join(counter) && p.body(miss).len() <= 4;
    let whole = p.body(more).is_empty() && (again, moved, reached, also) == (counter, next, next, out) && [left, gone] == [name; 2];
    if !counted || !whole || !turn.iter().all(quiet) {
        return None;
    }
    // `start <= index && index < start + length`.
    let index = |v: Value| p.def(v).op == Op::Input(Input::DispatchThread(0));
    let sides = of(p, held, Op::BoolAnd)?;
    let (low, high) = [sides, [sides[1], sides[0]]]
        .into_iter()
        .find_map(|[a, b]| Some((of(p, a, Op::Compare(Compare::UnsignedLe))?, of(p, b, Op::Compare(Compare::UnsignedLt))?)))?;
    beside(p, high[1], Op::IntAdd, |v| v == low[0])?;
    let mask = beside(p, low[0], Op::And, |v| matches!(p.def(v).op, Op::Access(_)))?;
    let read = beside(p, low[0], Op::And, |v| v == mask)?;
    let Op::Access(start) = p.def(read).op else { return None };
    let start = *p.access(start);
    let first = beside(p, record, Op::IntAdd, |v| v == now)?;
    let of_record = matches!(start.at, Address::Element { index, byte } if index == record && byte.value.is_none());
    let ours = of_record && p.ty(read) == Ty::U32 && index(low[1]) && high[0] == low[1] && p.constant(mask).is_some();
    let known = |v: Value| matches!(p.def(v).op, Op::Input(Input::RootConstant { .. }));
    let (turn, index) = (turn.to_vec(), low[1]);
    (ours && known(first) && known(count) && p.constant(none).is_some())
        .then_some(Form { at: (b, n), turn, when, not, counter, out, record, none, first, count, start, mask, index })
}

/// Writes lines, the innermost body last.
struct Write<'a> {
    p: &'a mut Clean,
    open: Vec<Vec<Stmt>>,
    loops: u32,
}

impl Write<'_> {
    fn def(&mut self, op: Op, ty: Ty, args: &[Value], uniform: bool) -> Value {
        let mut all = [Value::NONE; 4];
        all[..args.len()].copy_from_slice(args);
        self.p.add(Def { op, ty, args: all, uniform, precise: false, place: u32::MAX })
    }

    fn line(&mut self, s: Stmt) {
        self.open.last_mut().expect("a body").push(s);
    }

    fn k(&mut self, k: u32) -> Value {
        self.def(Op::Constant(k), Ty::U32, &[], true)
    }

    fn typed(&mut self, op: Op, ty: Ty, args: &[Value]) -> Value {
        let uniform = args.iter().all(|&a| self.p.def(a).uniform);
        let v = self.def(op, ty, args, uniform);
        self.line(Stmt::Let(v));
        v
    }

    fn make(&mut self, op: Op, args: &[Value]) -> Value {
        self.typed(op, Ty::U32, args)
    }

    fn ask(&mut self, how: Compare, a: Value, b: Value) -> Value {
        self.typed(Op::Compare(how), Ty::BOOL, &[a, b])
    }

    fn both(&mut self, a: Value, b: Value) -> Value {
        self.typed(Op::BoolAnd, Ty::BOOL, &[a, b])
    }

    /// In how many lanes `v` holds.
    fn lanes(&mut self, v: Value) -> Value {
        let v = self.def(Op::CountLanes, Ty::U32, &[v], true);
        self.line(Stmt::Let(v));
        v
    }

    fn join(&mut self, v: Value) -> Join {
        self.p.joins.push(Ty::U32);
        let j = Join(self.p.joins.len() as u32 - 1);
        self.line(Stmt::Set(j, v));
        j
    }

    fn read(&mut self, j: Join, uniform: bool) -> Value {
        let v = self.def(Op::Join(j), Ty::U32, &[], uniform);
        self.line(Stmt::Let(v));
        v
    }

    fn body(&mut self, f: impl FnOnce(&mut Self)) -> Body {
        self.open.push(vec![]);
        f(self);
        let lines = self.open.pop().expect("the body");
        self.p.bodies.push(lines);
        Body(self.p.bodies.len() as u32 - 1)
    }

    /// Turns while `left`, one number for the wave, is above 1.
    fn halve(&mut self, left: Join, f: impl FnOnce(&mut Self, Value)) {
        let name = Loop(self.loops);
        self.loops += 1;
        let body = self.body(|w| {
            let (n, one) = (w.read(left, true), w.k(1));
            let when = w.ask(Compare::UnsignedLe, n, one);
            let (then, other) = (w.body(|w| w.line(Stmt::Break(name))), w.body(|_| {}));
            w.line(Stmt::If { when, then, other });
            f(w, n);
        });
        self.line(Stmt::Loop { name, body });
    }

    /// Where the record `n` starts, counted from the first.
    fn start(&mut self, f: &Form, n: Value) -> Value {
        let index = self.make(Op::IntAdd, &[n, f.first]);
        let Address::Element { byte, .. } = f.start.at else { unreachable!("an element") };
        self.p.accesses.push(Access { at: Address::Element { index, byte }, ..f.start });
        let id = AccessId(self.p.accesses.len() as u32 - 1);
        let uniform = self.p.def(index).uniform;
        let v = self.def(Op::Access(id), Ty::U32, &[], uniform);
        self.line(Stmt::Let(v));
        self.make(Op::And, &[v, f.mask])
    }

    /// The last record that starts at or before the lane's index, 0 for none.
    /// There is one record or more.
    fn search(&mut self, f: &Form) -> Value {
        let [zero, one, last, shift] = [0, 1, LANES - 1, LANES.trailing_zeros()].map(|k| self.k(k));
        let lane = self.def(Op::Input(Input::ThreadInGroup(0)), Ty::U32, &[], false);
        let group = self.def(Op::Input(Input::GroupId(0)), Ty::U32, &[], true);
        let low = self.make(Op::ShiftLeft, &[group, shift]);
        let high = self.make(Op::Or, &[low, last]);
        let above = self.ask(Compare::IntNe, lane, zero);
        let (from, left) = (self.join(zero), self.join(f.count));
        self.halve(left, |w, n| {
            let begin = w.read(from, true);
            let up = w.make(Op::IntAdd, &[n, last]);
            let step = w.make(Op::ShiftRight, &[up, shift]);
            let at = w.make(Op::IntMul, &[lane, step]);
            let end = w.make(Op::IntSub, &[n, one]);
            let near = w.make(Op::UnsignedMin, &[at, end]);
            let near = w.make(Op::IntAdd, &[begin, near]);
            let start = w.start(f, near);
            let inside = w.ask(Compare::UnsignedLt, at, n);
            let before = w.ask(Compare::UnsignedLe, start, low);
            let counts = w.both(inside, before);
            let counts = w.both(above, counts);
            let steps = w.lanes(counts);
            let past = w.make(Op::IntMul, &[steps, step]);
            let next = w.make(Op::IntAdd, &[begin, past]);
            w.line(Stmt::Set(from, next));
            let rest = w.make(Op::IntSub, &[n, past]);
            let rest = w.make(Op::UnsignedMin, &[step, rest]);
            w.line(Stmt::Set(left, rest));
        });
        // How many of the next ones start in the wave: if every lane's does,
        // there may be more.
        let found = self.read(from, true);
        let next = self.make(Op::IntAdd, &[found, lane]);
        let end = self.make(Op::IntSub, &[f.count, one]);
        let near = self.make(Op::UnsignedMin, &[next, end]);
        let start = self.start(f, near);
        let inside = self.ask(Compare::UnsignedLt, next, f.count);
        let before = self.ask(Compare::UnsignedLe, start, high);
        let counts = self.both(inside, before);
        let counts = self.both(above, counts);
        let more = self.lanes(counts);
        let all = self.ask(Compare::IntEq, more, last);
        let rest = self.make(Op::IntSub, &[f.count, found]);
        let some = self.make(Op::IntAdd, &[more, one]);
        let rest = self.make(Op::Select, &[all, rest, some]);
        let (own, left) = (self.join(found), self.join(rest));
        self.halve(left, |w, n| {
            let begin = w.read(own, false);
            let half = w.make(Op::ShiftRight, &[n, one]);
            let middle = w.make(Op::IntAdd, &[begin, half]);
            let start = w.start(f, middle);
            let before = w.ask(Compare::UnsignedLe, start, f.index);
            let next = w.make(Op::Select, &[before, middle, begin]);
            w.line(Stmt::Set(own, next));
            let rest = w.make(Op::IntSub, &[n, half]);
            w.line(Stmt::Set(left, rest));
        });
        self.read(own, false)
    }
}

pub(crate) fn by_halves(p: &mut Clean) -> bool {
    let Some(f) = form(p) else { return false };
    let loops = 1 + p.bodies.iter().flatten().filter_map(|s| if let Stmt::Loop { name, .. } = s { Some(name.0) } else { None }).max().unwrap_or(0);
    let mut w = Write { p, open: vec![vec![]], loops };
    let found = w.search(&f);
    w.line(Stmt::Set(f.counter, found));
    // One turn of the title's, with that record.
    w.open[0].extend(&f.turn);
    let hit = w.body(|w| w.line(Stmt::Set(f.out, f.record)));
    let miss = w.body(|w| w.line(Stmt::Set(f.out, f.none)));
    let (then, other) = if f.not { (miss, hit) } else { (hit, miss) };
    w.line(Stmt::If { when: f.when, then, other });
    let lines = w.open.pop().expect("the lines");
    let old = p.bodies[f.at.0.0 as usize].splice(f.at.1 - 1..=f.at.1, lines).last();
    // The loop is gone, and its lines stand once.
    let mut gone = vec![old.expect("the loop")];
    while let Some(s) = gone.pop() {
        let bodies = match s {
            Stmt::Loop { body, .. } => vec![body],
            Stmt::If { then, other, .. } => vec![then, other],
            _ => vec![],
        };
        bodies.into_iter().for_each(|b| gone.append(&mut p.bodies[b.0 as usize]));
    }
    true
}
