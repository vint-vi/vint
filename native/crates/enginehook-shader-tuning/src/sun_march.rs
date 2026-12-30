//! The first reads of the cloud's march to the sun start together.
//!
//! In a step of the fog march that lies in cloud, a small loop walks from the
//! step towards the sun, four to eight turns, to find how much light the cloud
//! lets through. A turn reads the cloud's density at its place and, where there
//! is some, two texels of noise at the same place. The place of a turn hangs on
//! its number alone, yet each turn waits for its reads before the next one
//! starts: the card's compiler waits at the end of every piece of code behind a
//! condition. The last waves of the pass run alone, and their time is the sum of
//! these waits.
//!
//! Now the reads of the first [`AHEAD`] turns are made in front of the loop, in
//! one piece of code, so they wait together. A turn with such a number takes its
//! texels from there; a later turn reads as before.
//!
//! Every value stays: a read in front is the read of the turn with that number,
//! at the place worked out the same way from the same numbers, of a texture the
//! program does not write. What changes is that these reads are made also where
//! the turn would have left them out: outside the cloud's layer, where the
//! density is nothing, or behind a turn that found no light left. So a step in
//! cloud makes up to three reads more for each turn in front.
//!
//! The form: one loop of the program has the turn's number as its first line,
//! and behind one condition one sample, and behind a second condition inside it
//! two more; the place of all three hangs on that number and on what is made
//! outside the loop, through numbers and constants only. The sixteen programs of
//! the march that go through cloud have it. They were read for the rest: that
//! the loop runs at least [`AHEAD`] turns unless the light ends, so no turn in
//! front is one the march would never make.

use std::collections::{BTreeMap, BTreeSet};

use enginehook_decompiler::clean::{
    Access, AccessId, Body, Class, Clean, Compare, Def, Join, Loop, Op, Stmt, Ty, Value, What, each_line,
};

/// The turns whose reads are made in front of the loop.
pub(crate) const AHEAD: u32 = 4;

/// The read that `v` is, each lane's own, of a texture that is only read.
fn sample(p: &Clean, v: Value) -> Option<Access> {
    let Op::Access(id) = p.def(v).op else { return None };
    let a = *p.access(id);
    let class = p.resources[a.on?.resource.0 as usize].class;
    let reads = matches!(a.what, What::Sample { .. } | What::Load { .. });
    (class == Class::Read && reads && !p.def(v).uniform).then_some(a)
}

/// The body's own lines that are such reads.
fn samples(p: &Clean, b: Body) -> Vec<Value> {
    let read = |s: &Stmt| match *s {
        Stmt::Let(v) if sample(p, v).is_some() => Some(v),
        _ => None,
    };
    p.body(b).iter().filter_map(read).collect()
}

/// The march to the sun.
struct Form {
    name: Loop,
    /// The turn's number.
    turn: Value,
    /// The density, behind `outer`, and the two of noise behind `inner` in it.
    outer: Body,
    density: Value,
    inner: Body,
    noise: [Value; 2],
}

fn form(p: &Clean, name: Loop, body: Body) -> Option<Form> {
    let lines = p.body(body);
    let &Stmt::Let(turn) = lines.first()? else { return None };
    if !matches!(p.def(turn).op, Op::Join(_)) || p.ty(turn) != Ty::U32 || !samples(p, body).is_empty() {
        return None;
    }
    let mut found = None;
    for s in lines {
        let Stmt::If { then: outer, other, .. } = *s else { continue };
        let [density] = samples(p, outer)[..] else { continue };
        if !p.body(other).is_empty() || found.is_some() {
            return None;
        }
        let mut within = None;
        for s in p.body(outer) {
            let Stmt::If { then: inner, other, .. } = *s else { continue };
            let [a, b] = samples(p, inner)[..] else { continue };
            if !p.body(other).is_empty() || within.is_some() {
                return None;
            }
            within = Some((inner, [a, b]));
        }
        let (inner, noise) = within?;
        found = Some(Form { name, turn, outer, density, inner, noise });
    }
    found
}

fn loops(p: &Clean) -> Vec<(Loop, Body)> {
    let mut all = vec![];
    each_line(p, p.main, &mut |s| {
        if let Stmt::Loop { name, body } = s {
            all.push((name, body));
        }
    });
    all
}

/// Writes the lines of a read's place again for one turn's number.
struct Again<'a> {
    p: &'a mut Clean,
    /// What the loop makes.
    made: &'a BTreeSet<Value>,
    turn: Value,
    number: Value,
    done: BTreeMap<Value, Value>,
    lines: Vec<Stmt>,
}

impl Again<'_> {
    /// `v` for this turn, or nothing where it hangs on more than the number.
    fn value(&mut self, v: Value) -> Option<Value> {
        if v == self.turn {
            return Some(self.number);
        }
        if !self.made.contains(&v) {
            return Some(v);
        }
        if let Some(&again) = self.done.get(&v) {
            return Some(again);
        }
        let mut def: Def = *self.p.def(v);
        match def.op {
            Op::Access(id) => {
                let a = *self.p.access(id);
                let class = a.on.map(|on| self.p.resources[on.resource.0 as usize].class);
                if class != Some(Class::Constants) || !matches!(a.what, What::Load { .. }) {
                    return None;
                }
                def.op = Op::Access(self.access(a)?);
            }
            Op::Join(_) => return None,
            op if !op.pure() => return None,
            _ => {}
        }
        for n in 0..def.args.len() {
            if def.args[n] != Value::NONE {
                def.args[n] = self.value(def.args[n])?;
            }
        }
        let again = self.p.add(def);
        self.lines.push(Stmt::Let(again));
        self.done.insert(v, again);
        Some(again)
    }

    /// The access with its values for this turn.
    fn access(&mut self, mut a: Access) -> Option<AccessId> {
        let mut old = vec![];
        a.each_value(|v| old.push(v));
        let mut new = vec![];
        for v in old {
            new.push(self.value(v)?);
        }
        let mut new = new.into_iter();
        a.each_value_mut(|v| *v = new.next().expect("as many values"));
        self.p.accesses.push(a);
        Some(AccessId(self.p.accesses.len() as u32 - 1))
    }

    /// The read `v` of the loop, made for this turn.
    fn read(&mut self, v: Value) -> Option<Value> {
        let mut def: Def = *self.p.def(v);
        def.op = Op::Access(self.access(sample(self.p, v)?)?);
        let again = self.p.add(def);
        self.lines.push(Stmt::Let(again));
        Some(again)
    }
}

pub(crate) fn together(p: &mut Clean) -> bool {
    let found: Vec<Form> = loops(p).into_iter().filter_map(|(name, body)| form(p, name, body)).collect();
    let [f] = &found[..] else { return false };
    let Some(home) = (0..p.bodies.len()).find(|&b| p.bodies[b].iter().any(|s| matches!(*s, Stmt::Loop { name, .. } if name == f.name))) else {
        return false;
    };
    let Some(&(_, body)) = loops(p).iter().find(|l| l.0 == f.name) else { return false };
    let mut made = BTreeSet::new();
    each_line(p, body, &mut |s| {
        if let Stmt::Let(v) | Stmt::Do(v) = s {
            made.insert(v);
        }
    });
    let reads = [f.density, f.noise[0], f.noise[1]];
    let before = p.clone();
    // The reads of each turn in front, with the lines of their places.
    let mut front = vec![];
    let mut ahead = vec![];
    for k in 0..AHEAD {
        let number = p.add(Def { op: Op::Constant(k), ty: Ty::U32, args: [Value::NONE; 4], uniform: true, precise: false, place: u32::MAX });
        let mut again = Again { p: &mut *p, made: &made, turn: f.turn, number, done: BTreeMap::new(), lines: vec![] };
        let Some(texels) = reads.iter().map(|&v| again.read(v)).collect::<Option<Vec<_>>>() else {
            *p = before;
            return false;
        };
        front.extend(again.lines);
        ahead.push(texels);
    }
    let lines = &mut p.bodies[home];
    let at = lines.iter().position(|s| matches!(*s, Stmt::Loop { name, .. } if name == f.name)).expect("the loop");
    lines.splice(at..at, front);
    // In the loop: the turn's texels from in front, or its own reads. Those of
    // one condition share one piece of code, so they wait together as before.
    let none = Value::NONE;
    let make = |p: &mut Clean, op: Op, ty: Ty, args: [Value; 4]| p.add(Def { op, ty, args, uniform: false, precise: false, place: u32::MAX });
    let number = |p: &mut Clean, k: u32| p.add(Def { op: Op::Constant(k), ty: Ty::U32, args: [none; 4], uniform: true, precise: false, place: u32::MAX });
    for (within, which) in [(f.outer, 0..1), (f.inner, 1..3)] {
        let at = p.body(within).iter().position(|s| *s == Stmt::Let(reads[which.start])).expect("the read's line");
        // What the later read of the two needs is there at the first one.
        let late: Vec<Value> = p.body(within)[at..].iter().filter_map(|s| if let Stmt::Let(v) = *s { Some(v) } else { None }).collect();
        let mut there = true;
        for n in which.clone() {
            if let Some(a) = sample(p, reads[n]) {
                a.each_value(|v| there &= !late.contains(&v));
            }
        }
        if !there {
            *p = before;
            return false;
        }
        let count = number(p, AHEAD);
        let early = make(p, Op::Compare(Compare::UnsignedLt), Ty::BOOL, [f.turn, count, none, none]);
        let mut new = vec![Stmt::Let(early)];
        let mut own = vec![];
        for n in which {
            let v = reads[n];
            let ty = p.ty(v);
            let mut chosen = ahead[AHEAD as usize - 1][n];
            for k in (0..AHEAD - 1).rev() {
                let k_th = number(p, k);
                let is = make(p, Op::Compare(Compare::IntEq), Ty::BOOL, [f.turn, k_th, none, none]);
                chosen = make(p, Op::Select, ty, [is, ahead[k as usize][n], chosen, none]);
                new.extend([Stmt::Let(is), Stmt::Let(chosen)]);
            }
            p.joins.push(ty);
            let join = Join(p.joins.len() as u32 - 1);
            new.push(Stmt::Set(join, chosen));
            // The old read under a new name, for the later turns.
            let again = p.add(*p.def(v));
            own.extend([Stmt::Let(again), Stmt::Set(join, again)]);
            let old = &mut p.values[v.0 as usize];
            old.op = Op::Join(join);
            old.args = [none; 4];
        }
        p.bodies.push(vec![]);
        p.bodies.push(own);
        let [then, other] = [2, 1].map(|back| Body((p.bodies.len() - back) as u32));
        new.push(Stmt::If { when: early, then, other });
        p.bodies[within.0 as usize].splice(at..at, new);
    }
    true
}
