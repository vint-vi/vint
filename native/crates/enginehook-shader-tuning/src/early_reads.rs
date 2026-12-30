//! Reads whose places are known start together.
//!
//! A pass over the picture reads a dozen textures, one group behind the other:
//! each where it is used, and most of them at the pixel itself or at the place it
//! had in the picture before, which are known long before. The driver's compiler
//! waits for each group where it stands, and the waits of a wave add up.
//!
//! Here such reads start together where the first of them stood, in one piece of
//! code, and the old lines take what they gave. Every read is one that the lane
//! made before, of the same texels: one behind a condition is taken along only
//! where the condition is known there, and stays behind it, and none from behind a
//! line where a lane may have left. What a program reads as a texture or a list it
//! does not write, so nothing lies between the old place and the new.
//!
//! The piece stands behind a question, or AMD's compiler puts each read back in
//! front of its first use. The answer is always the same, and the compiler does
//! not know it: of a number and the next one is even, so their product is, also
//! where it wraps. A question that the compiler answers leaves the code as it was
//! (tried: whether the group's number is below 0). It costs four scalar
//! instructions for a whole wave.
//!
//! What it costs besides: registers, for the texels are held longer. So it is no
//! rule: each program in the list was compiled with these pieces and has no fewer
//! waves for it. A piece is known by the numbers of the textures it reads; one
//! that is not there once leaves the program alone.
//!
//! The same piece serves the other way round ([`hold`]): reads that
//! start later than the ones beside them, so that fewer registers are held at once.

use std::collections::{BTreeMap, BTreeSet};

use enginehook_decompiler::clean::{
    AccessId, Address, Body, Class, Clean, Compare, Def, Input, Join, Level, Loop, Op, Stmt, Ty, Value, What, each_line,
};

/// A piece to make, by the numbers of the program's resources, a read each and in the
/// order of the program.
pub(crate) struct Pick {
    /// What every lane there reads.
    pub(crate) every: &'static [u32],
    /// What is read behind a condition, for each condition taken along.
    pub(crate) behind: &'static [&'static [u32]],
}

const fn pick(every: &'static [u32], behind: &'static [&'static [u32]]) -> Pick {
    Pick { every, behind }
}

/// The reads of one arm of an `if` of the body.
struct Arm {
    when: Value,
    side: bool,
    reads: Vec<Value>,
}

/// Reads that can start at a line of a body.
struct Piece {
    body: Body,
    from: usize,
    every: Vec<Value>,
    arms: Vec<Arm>,
}

/// The texture or list that `v` reads, each lane its own place, or a texel.
fn reads(p: &Clean, v: Value) -> Option<u32> {
    let Op::Access(id) = p.def(v).op else { return None };
    let a = p.access(id);
    let on = a.on?.resource.0;
    let plain = match a.what {
        What::Load { .. } => true,
        // The quad's level hangs on where the quad's other lanes are.
        What::Sample { how, .. } | What::Gather { how, .. } => how.level != Level::Implicit,
        _ => false,
    };
    let own = !p.def(v).uniform || matches!(a.at, Address::Texel(_));
    (plain && own && p.resources[on as usize].class == Class::Read).then_some(on)
}

fn lets(lines: &[Stmt]) -> impl Iterator<Item = Value> + '_ {
    lines.iter().filter_map(|s| if let Stmt::Let(v) = *s { Some(v) } else { None })
}

/// Whether a lane may leave `lines` in their midst: the program, or a loop that they
/// are in (`own`: the loops among them).
fn left(p: &Clean, lines: &[Stmt], own: &mut Vec<Loop>) -> bool {
    lines.iter().any(|s| match *s {
        Stmt::Return => true,
        Stmt::Break(name) | Stmt::Continue(name) => !own.contains(&name),
        Stmt::If { then, other, .. } => left(p, p.body(then), own) || left(p, p.body(other), own),
        Stmt::Loop { name, body } => {
            own.push(name);
            left(p, p.body(body), own)
        }
        _ => false,
    })
}

/// The first of `lines`: those that a lane runs all of once it is there. A read
/// behind them may be one that it never made.
fn sure<'a>(p: &Clean, lines: &'a [Stmt]) -> &'a [Stmt] {
    let end = lines.iter().position(|s| left(p, std::slice::from_ref(s), &mut vec![]));
    &lines[..end.unwrap_or(lines.len())]
}

/// What can be worked out in front of a line of a body.
struct Front<'a> {
    p: &'a Clean,
    /// Every value made at that line and behind it, in its arms and loops too.
    made: BTreeSet<Value>,
}

impl<'a> Front<'a> {
    fn new(p: &'a Clean, lines: &[Stmt]) -> Self {
        let mut made: BTreeSet<Value> = lets(lines).collect();
        for s in lines {
            let mut add = |b: Body| {
                each_line(p, b, &mut |s| {
                    if let Stmt::Let(v) = s {
                        made.insert(v);
                    }
                });
            };
            match *s {
                Stmt::If { then, other, .. } => {
                    add(then);
                    add(other);
                }
                Stmt::Loop { body, .. } => add(body),
                _ => {}
            }
        }
        Front { p, made }
    }

    /// Whether `v` can be had there with lines of `here`; `need` gets them, each
    /// behind what it needs.
    fn known(&self, v: Value, here: &BTreeSet<Value>, need: &mut Vec<Value>) -> bool {
        if !self.made.contains(&v) || need.contains(&v) {
            return true;
        }
        let d = self.p.def(v);
        let mut all = here.contains(&v)
            && match d.op {
                // Numbers of the title: the same all through the program.
                Op::Access(id) => {
                    let a = self.p.access(id);
                    let class = a.on.map(|on| self.p.resources[on.resource.0 as usize].class);
                    let number = matches!(a.what, What::Load { .. }) && !matches!(a.at, Address::Texel(_));
                    number && (class == Some(Class::Constants) || class == Some(Class::Read) && d.uniform)
                }
                op => op.pure(),
            };
        self.p.each_arg(v, |a| all = all && self.known(a, here, need));
        if all {
            need.push(v);
        }
        all
    }

    /// The same for what the read `v` is made from; `need` stays where it cannot.
    fn place(&self, v: Value, here: &BTreeSet<Value>, need: &mut Vec<Value>) -> bool {
        let (mut more, mut all) = (need.clone(), true);
        self.p.each_arg(v, |a| all = all && self.known(a, here, &mut more));
        if all {
            *need = more;
        }
        all
    }
}

/// The pieces of `b` and of what is in it: each begins at the first read that is
/// in none yet, and has all that can start there.
fn pieces(p: &Clean, b: Body, taken: &mut BTreeSet<Value>, found: &mut Vec<Piece>) {
    let lines = p.body(b);
    for from in 0..lines.len() {
        let open = |v: Value, taken: &BTreeSet<Value>| reads(p, v).is_some() && !taken.contains(&v);
        if !matches!(lines[from], Stmt::Let(v) if open(v, taken)) {
            continue;
        }
        let front = Front::new(p, &lines[from..]);
        let here: BTreeSet<Value> = lets(&lines[from..]).collect();
        let mut need = vec![];
        let always = sure(p, &lines[from..]);
        let every: Vec<Value> = lets(always).filter(|&v| open(v, taken) && front.place(v, &here, &mut need)).collect();
        let mut arms = vec![];
        for s in always {
            let Stmt::If { when, then, other } = *s else { continue };
            if !front.known(when, &here, &mut need.clone()) {
                continue;
            }
            for (side, arm) in [(true, then), (false, other)] {
                let inner = here.iter().copied().chain(lets(p.body(arm))).collect();
                let reads: Vec<Value> = lets(sure(p, p.body(arm))).filter(|&v| open(v, taken) && front.place(v, &inner, &mut need.clone())).collect();
                if !reads.is_empty() {
                    arms.push(Arm { when, side, reads });
                }
            }
        }
        taken.extend(every.iter().chain(arms.iter().flat_map(|a| &a.reads)));
        found.push(Piece { body: b, from, every, arms });
    }
    for s in lines {
        match *s {
            Stmt::If { then, other, .. } => {
                pieces(p, then, taken, found);
                pieces(p, other, taken, found);
            }
            Stmt::Loop { body, .. } => pieces(p, body, taken, found),
            _ => {}
        }
    }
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

/// A value that is the same in the whole group.
fn plain(p: &mut Clean, op: Op, ty: Ty, of: &[Value]) -> Value {
    let mut args = [Value::NONE; 4];
    args[..of.len()].copy_from_slice(of);
    p.add(Def { op, ty, args, uniform: true, precise: false, place: u32::MAX })
}

/// What a piece writes.
struct New {
    front: Vec<Stmt>,
    /// Each read's old line and the join that has its texels now.
    old: Vec<(Value, Join)>,
}

impl New {
    /// The lines of the read `v` in the piece.
    fn read(&mut self, p: &mut Clean, v: Value, new: &BTreeMap<Value, Value>) -> [Stmt; 2] {
        let ty = p.ty(v);
        let mut none = plain(p, Op::Constant(0), Ty::one(ty.scalar), &[]);
        if ty.width > 1 {
            none = plain(p, Op::Vector, ty, &[none; 4][..usize::from(ty.width)]);
            self.front.push(Stmt::Let(none));
        }
        p.joins.push(ty);
        let join = Join(p.joins.len() as u32 - 1);
        self.front.push(Stmt::Set(join, none));
        self.old.push((v, join));
        let read = again(p, v, new);
        [Stmt::Let(read), Stmt::Set(join, read)]
    }

    /// The old lines take what the piece gives; the lines in front of it.
    fn give(self, p: &mut Clean) -> Vec<Stmt> {
        for (v, join) in self.old {
            let d = &mut p.values[v.0 as usize];
            (d.op, d.args) = (Op::Join(join), [Value::NONE; 4]);
        }
        self.front
    }
}

/// Puts `inside` behind `front` and the question.
fn ask(p: &mut Clean, front: &mut Vec<Stmt>, inside: Vec<Stmt>) {
    // Never: one of two numbers in a row is even.
    let group = plain(p, Op::Input(Input::GroupId(0)), Ty::U32, &[]);
    let [zero, one] = [0, 1].map(|k| plain(p, Op::Constant(k), Ty::U32, &[]));
    let next = plain(p, Op::IntAdd, Ty::U32, &[group, one]);
    let both = plain(p, Op::IntMul, Ty::U32, &[group, next]);
    let low = plain(p, Op::And, Ty::U32, &[both, one]);
    let odd = plain(p, Op::Compare(Compare::IntNe), Ty::BOOL, &[low, zero]);
    front.extend([next, both, low, odd].map(Stmt::Let));
    let [then, other] = bodies(p, [vec![], inside]);
    front.push(Stmt::If { when: odd, then, other });
}

/// A body for each of `lines`.
fn bodies(p: &mut Clean, lines: [Vec<Stmt>; 2]) -> [Body; 2] {
    p.bodies.extend(lines);
    [2, 1].map(|back| Body((p.bodies.len() - back) as u32))
}

fn make(p: &mut Clean, piece: &Piece) {
    let lines = p.body(piece.body).to_vec();
    let here: BTreeSet<Value> = lets(&lines[piece.from..]).collect();
    // The lines that go up in front of the piece, and those that an arm has to itself.
    let (mut up, mut own) = (vec![], vec![]);
    let front = Front::new(p, &lines[piece.from..]);
    for &v in &piece.every {
        front.place(v, &here, &mut up);
    }
    for arm in &piece.arms {
        front.known(arm.when, &here, &mut up);
        let inner = made_in(p, arm.reads[0], &lines[piece.from..]).chain(here.iter().copied()).collect();
        let mut need = up.clone();
        for &v in &arm.reads {
            front.place(v, &inner, &mut need);
        }
        let (outer, inner): (Vec<_>, Vec<_>) = need.into_iter().partition(|v| here.contains(v));
        up = outer;
        own.push(inner);
    }
    let mut new = New { front: up.iter().map(|&v| Stmt::Let(v)).collect(), old: vec![] };
    let mut inside = vec![];
    for &v in &piece.every {
        inside.extend(new.read(p, v, &BTreeMap::new()));
    }
    for (arm, own) in piece.arms.iter().zip(own) {
        let (mut names, mut lines) = (BTreeMap::new(), vec![]);
        for v in own {
            let line = again(p, v, &names);
            names.insert(v, line);
            lines.push(Stmt::Let(line));
        }
        for &v in &arm.reads {
            lines.extend(new.read(p, v, &names));
        }
        let [then, other] = bodies(p, if arm.side { [lines, vec![]] } else { [vec![], lines] });
        inside.push(Stmt::If { when: arm.when, then, other });
    }
    let mut front = new.give(p);
    ask(p, &mut front, inside);
    let mut out = lines[..piece.from].to_vec();
    out.extend(front);
    out.extend(lines[piece.from..].iter().filter(|s| !matches!(**s, Stmt::Let(v) if up.contains(&v))));
    p.bodies[piece.body.0 as usize] = out;
}

/// The values of the arm of `lines` that makes `v`.
fn made_in<'a>(p: &'a Clean, v: Value, lines: &[Stmt]) -> impl Iterator<Item = Value> + 'a {
    let arms = lines.iter().flat_map(|s| if let Stmt::If { then, other, .. } = *s { vec![then, other] } else { vec![] });
    let mut found = arms.filter(|&b| lets(p.body(b)).any(|own| own == v));
    lets(found.next().map_or(&[], |b| p.body(b)))
}

pub(crate) fn start(p: &mut Clean, picks: &[Pick]) -> bool {
    let mut all = vec![];
    pieces(p, p.main, &mut BTreeSet::new(), &mut all);
    let names = |reads_of: &[Value]| reads_of.iter().filter_map(|&v| reads(p, v)).collect::<Vec<u32>>();
    let mut chosen = vec![];
    for pick in picks {
        let mut fits = all.iter().enumerate().filter(|(_, piece)| names(&piece.every) == pick.every);
        let (Some((n, _)), None) = (fits.next(), fits.next()) else { return false };
        let mut piece = all.swap_remove(n);
        let mut left = pick.behind.to_vec();
        piece.arms.retain(|arm| {
            let at = left.iter().position(|names_of| *names_of == names(&arm.reads));
            at.map(|n| left.remove(n)).is_some()
        });
        if !left.is_empty() {
            return false;
        }
        chosen.push(piece);
    }
    // The last of a body first: the places of the others stay.
    chosen.sort_by_key(|piece| std::cmp::Reverse((piece.body.0, piece.from)));
    for piece in &chosen {
        make(p, piece);
    }
    true
}

/// The picture's antialiasing: the pixel's own reads, and behind them the
/// neighbours of two pictures.
pub(crate) fn antialias(p: &mut Clean) -> bool {
    start(p, &[pick(&[0, 5, 7, 13, 14], &[&[16; 2]]), pick(&[17], &[&[18; 5], &[21; 5]])])
}

/// The indirect light over time: the pixel, its place in the picture before, and
/// that of the light seen through it.
pub(crate) fn temporal(p: &mut Clean) -> bool {
    start(p, &[pick(&[11, 12, 14, 15, 16, 26], &[&[37]]), pick(&[18, 19, 19, 20, 23, 23, 23, 25], &[]), pick(&[28, 29], &[&[31; 3]])])
}

/// The reflections over time.
pub(crate) fn reflections(p: &mut Clean) -> bool {
    start(p, &[pick(&[5, 8, 11, 12, 15], &[]), pick(&[14, 18], &[&[13]])])
}

/// Whether `v` is a read of the texture `on`, its level from the quad too.
fn is_of(p: &Clean, v: Value, on: u32) -> bool {
    let Op::Access(id) = p.def(v).op else { return false };
    let a = p.access(id);
    matches!(a.what, What::Load { .. } | What::Sample { .. } | What::Gather { .. }) && a.on.is_some_and(|o| o.resource.0 == on)
}

/// What the line `s` is made from, and what is in it.
fn made_from(p: &Clean, s: Stmt, f: &mut impl FnMut(Value)) {
    let mut line = |s: Stmt| match s {
        Stmt::Let(v) | Stmt::Do(v) => p.each_arg(v, &mut *f),
        Stmt::Set(_, v) | Stmt::If { when: v, .. } => f(v),
        _ => {}
    };
    line(s);
    match s {
        Stmt::If { then, other, .. } => [then, other].into_iter().for_each(|b| each_line(p, b, &mut line)),
        Stmt::Loop { body, .. } => each_line(p, body, &mut line),
        _ => {}
    }
}

/// The other way round: of the `all` reads of texture `on`, which stand in one body,
/// the last `back` start in a piece of their own, with the lines that only they need.
/// The compiler makes the places of all of them side by side and holds them till the
/// reads start; so it makes those of the last ones when the first ones are gone. For
/// a program that has most registers there, and one wait more.
pub(crate) fn hold(p: &mut Clean, on: u32, all: usize, back: usize) -> bool {
    let with = |p: &Clean, b: usize| lets(&p.bodies[b]).filter(|&v| is_of(p, v, on)).collect::<Vec<_>>();
    let mut homes = (0..p.bodies.len()).map(|b| (b, with(p, b))).filter(|(_, reads)| !reads.is_empty());
    let (Some((b, reads)), None) = (homes.next(), homes.next()) else { return false };
    drop(homes);
    if reads.len() != all || p.resources[on as usize].class != Class::Read {
        return false;
    }
    let (reads, lines) = (&reads[all - back..], p.bodies[b].clone());
    let mut held: BTreeSet<Value> = reads.iter().copied().collect();
    let mut users: BTreeMap<Value, Vec<usize>> = BTreeMap::new();
    for (n, s) in lines.iter().enumerate() {
        made_from(p, *s, &mut |v| users.entry(v).or_default().push(n));
    }
    let is_held = |held: &BTreeSet<Value>, n: usize| matches!(lines[n], Stmt::Let(v) if held.contains(&v));
    for s in lines.iter().rev() {
        let Stmt::Let(v) = *s else { continue };
        if p.def(v).op.pure() && users.get(&v).is_some_and(|all| all.iter().all(|&n| is_held(&held, n))) {
            held.insert(v);
        }
    }
    let first = reads.iter().filter_map(|v| users.get(v)?.iter().find(|&&n| !is_held(&held, n))).min();
    let last = (0..lines.len()).rev().find(|&n| is_held(&held, n));
    let (Some(&at), Some(last)) = (first, last) else { return false };
    // Past no line where a lane may leave: a read of its quad may need it.
    if left(p, &lines[..at.max(last)], &mut vec![]) {
        return false;
    }
    // One that stood behind that user goes up to it, where it has all it needs.
    let made = Front::new(p, &lines[at..]).made;
    let mut there = true;
    held.iter().for_each(|&v| p.each_arg(v, |a| there = there && (held.contains(&a) || !made.contains(&a))));
    if !there {
        return false;
    }
    let (mut new, mut names, mut inside) = (New { front: vec![], old: vec![] }, BTreeMap::new(), vec![]);
    for v in lets(&lines).filter(|v| held.contains(v)) {
        let line = if reads.contains(&v) {
            let [read, set] = new.read(p, v, &names);
            inside.extend([read, set]);
            lets(&[read]).next()
        } else {
            let line = again(p, v, &names);
            inside.push(Stmt::Let(line));
            Some(line)
        };
        names.extend(line.map(|line| (v, line)));
    }
    let mut front = new.give(p);
    ask(p, &mut front, inside);
    front.extend(reads.iter().map(|&v| Stmt::Let(v)));
    let rest = |from: usize, to: usize| (from..to).filter(|&n| !is_held(&held, n)).map(|n| lines[n]).collect::<Vec<_>>();
    let mut out = rest(0, at);
    out.extend(front);
    out.extend(rest(at, lines.len()));
    p.bodies[b] = out;
    true
}

/// The shimmer of hot air: three of the six reads of its waves when the others are there.
pub(crate) fn air(p: &mut Clean) -> bool {
    hold(p, 12, 6, 3)
}
