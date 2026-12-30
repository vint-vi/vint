//! The jobs of a tile's rays are written by the whole wave.
//!
//! The traced lights and reflections sort their rays into eight bins for each
//! large tile, and hand them on as jobs of up to 32 rays. The title gives each
//! lane one tile: it writes the tile's jobs one by one, and the lanes of smaller
//! tiles and those past the grid wait. A picture has a dozen of such tiles and
//! each up to thousands of jobs. Now the lanes take the tiles one behind the
//! other and write 64 jobs of a tile at once.
//!
//! Every word stays where it was: the place of a job is still the one that the
//! counter gave its bin, plus the jobs of the lanes below its tile's, plus its
//! number in the tile. A bin still adds to the counter once, and only where it
//! has jobs; other groups may add between two bins as before.
//!
//! The form: the group is one wave, and what the grid holds back is all of the
//! program, a loop over the bins in it. No other line counts lanes or writes, but
//! nothing here says so: the two programs were read for that.
//!
//! The idea, not the code, is that of PengVIn's own program for the same pass.

use enginehook_decompiler::clean::{
    Access, AccessId, Address, Atomic, Body, Class, Clean, Compare, Def, Join, Loop, Op, Scalar, Scan, Stage, Stmt, Ty,
    Value, What, each_line,
};

const BINS: u32 = 8;
const LANES: u32 = 64;
/// A job's word: where its rays start, and above that how many there are, 0
/// where it is full.
const START: u32 = (1 << COUNT) - 1;
const COUNT: u32 = 27;
/// Rays of a job, as a shift.
const RAYS: u32 = 5;

/// What the program of the title says.
struct Form {
    /// The lines in front of the question whether the tile is in the grid, the
    /// question, and those behind it in front of the loop.
    before: Vec<Stmt>,
    inside: Value,
    /// The number of the tile's first bin, and of its first ray.
    bin: Value,
    ray: Value,
    /// The rays of each bin, where they start, the counter, the jobs.
    counts: Access,
    starts: Access,
    counter: Access,
    jobs: Access,
}

/// The one access all of `all` are, but for their place and data.
fn one(all: &[Access]) -> Option<Access> {
    let (first, others) = all.split_first()?;
    others.iter().all(|a| a.on == first.on).then_some(*first)
}

fn form(p: &Clean) -> Option<Form> {
    if p.wave != 64 || p.stage != (Stage::Compute { threads: [LANES, 1, 1] }) {
        return None;
    }
    let (Stmt::If { when: inside, then, other }, before) = p.body(p.main).split_last()? else { return None };
    let (Stmt::Loop { .. }, more) = p.body(*then).split_last()? else { return None };
    // All lanes run these now.
    let free = |s: &Stmt| match *s {
        Stmt::Let(v) => {
            let constant = |a: AccessId| p.access(a).on.is_some_and(|on| p.resources[on.resource.0 as usize].class == Class::Constants);
            p.def(v).op.pure() || matches!(p.def(v).op, Op::Access(a) if constant(a))
        }
        _ => false,
    };
    let lets = more.iter().take_while(|s| !matches!(s, Stmt::Set(..))).copied().collect::<Vec<_>>();
    let sets_zero = |s: &Stmt| matches!(*s, Stmt::Set(_, v) if p.constant(v) == Some(0));
    if !p.body(*other).is_empty() || !lets.iter().all(free) || !more[lets.len()..].iter().all(sets_zero) {
        return None;
    }
    let (mut counts, mut starts, mut counter, mut jobs) = (vec![], vec![], vec![], vec![]);
    let mut other = false;
    let mut words = vec![];
    each_line(p, *then, &mut |s| {
        let (Stmt::Let(v) | Stmt::Do(v)) = s else { return };
        let Op::Access(a) = p.def(v).op else { return };
        let a = *p.access(a);
        let Some(on) = a.on else { return other = true };
        match (p.resources[on.resource.0 as usize].class, a.what) {
            (Class::Constants, What::Load { .. }) => {}
            (Class::Read, What::Load { mask: 1, level: None }) => counts.push(a),
            (Class::Write, What::Atomic { op: Atomic::Add, .. }) => counter.push(a),
            // A place is taken from the counter for the jobs alone.
            (Class::Write, What::Store { .. }) if counter.len() == jobs.len() => starts.push(a),
            (Class::Write, What::Store { data, .. }) => {
                jobs.push(a);
                words.push(data);
            }
            _ => other = true,
        }
    });
    let bins = counts.len();
    if other || bins == 0 || BINS as usize % bins != 0 || [starts.len(), counter.len(), jobs.len()] != [bins; 3] {
        return None;
    }
    let (counts, starts, counter, jobs) = (one(&counts)?, one(&starts)?, one(&counter)?, one(&jobs)?);
    // The first bin's place: its number and the tile's first.
    let Address::Texel([Some(at), None, None, None]) = counts.at else { return None };
    let args = |v: Value, op: Op| (p.def(v).op == op).then(|| [p.def(v).args[0], p.def(v).args[1]]);
    let made = |v: Value| lets.contains(&Stmt::Let(v));
    let bin = args(at, Op::IntAdd)?.into_iter().find(|&v| made(v))?;
    let k = |v: Value| p.constant(v);
    args(bin, Op::ShiftLeft).filter(|a| k(a[1]) == Some(BINS.trailing_zeros()))?;
    // A job: `(number << 5) + start in the tile + ray & mask | count or 0`.
    let word = args(words[0], Op::Vector)?[0];
    let start = args(word, Op::Or)?.into_iter().find_map(|v| args(v, Op::And))?;
    let start = if k(start[1]) == Some(START) { start[0] } else if k(start[0]) == Some(START) { start[1] } else { return None };
    let ray = args(start, Op::IntAdd)?.into_iter().find(|&v| made(v))?;
    Some(Form { before: [before, &lets].concat(), inside: *inside, bin, ray, counts, starts, counter, jobs })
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

    /// One answer for all lanes.
    fn wave(&mut self, op: Op, args: &[Value]) -> Value {
        let v = self.def(op, Ty::U32, args, true);
        self.line(Stmt::Let(v));
        v
    }

    fn ask(&mut self, how: Compare, a: Value, b: Value) -> Value {
        self.typed(Op::Compare(how), Ty::BOOL, &[a, b])
    }

    fn access(&mut self, a: Access, ty: Ty) -> Value {
        self.p.accesses.push(a);
        let id = AccessId(self.p.accesses.len() as u32 - 1);
        self.def(Op::Access(id), ty, &[], false)
    }

    fn store(&mut self, like: Access, at: Value, word: Value) {
        let What::Store { mask, .. } = like.what else { unreachable!("a store") };
        let wide = mask.count_ones() as u8;
        let ty = Ty::of(Scalar::U32, wide);
        let data = if wide == 1 { word } else { self.typed(Op::Vector, ty, &[word; 4][..usize::from(wide)]) };
        let at = Address::Texel([Some(at), None, None, None]);
        let v = self.access(Access { at, what: What::Store { mask, data }, ..like }, Ty::U32);
        self.line(Stmt::Do(v));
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

    fn when(&mut self, when: Value, then: impl FnOnce(&mut Self)) {
        let (then, other) = (self.body(then), self.body(|_| {}));
        self.line(Stmt::If { when, then, other });
    }

    fn turns(&mut self, f: impl FnOnce(&mut Self, Loop)) {
        let name = Loop(self.loops);
        self.loops += 1;
        let body = self.body(|w| f(w, name));
        self.line(Stmt::Loop { name, body });
    }
}

/// Writes the program again, as the head says.
pub(super) fn share(p: &mut Clean) -> bool {
    let Some(f) = form(p) else { return false };
    let loops = 1 + p.bodies.iter().flatten().filter_map(|s| if let Stmt::Loop { name, .. } = s { Some(name.0) } else { None }).max().unwrap_or(0);
    let main = p.main.0 as usize;
    p.bodies.iter_mut().for_each(Vec::clear);
    let mut w = Write { p, open: vec![f.before.clone()], loops };
    w.all(&f);
    let lines = w.open.pop().expect("the program");
    p.bodies[main] = lines;
    true
}

impl Write<'_> {
    fn all(&mut self, f: &Form) {
        let (zero, one, bins) = (self.k(0), self.k(1), self.k(BINS));
        let lane = self.def(Op::LaneIndex, Ty::U32, &[], false);
        self.line(Stmt::Let(lane));
        let number = self.join(zero);
        let sum = self.join(zero);
        self.turns(|w, name| {
            let bin = w.read(number, true);
            let begin = w.read(sum, false);
            // A tile past the grid has no rays.
            let rays = w.join(zero);
            w.when(f.inside, |w| {
                let at = w.make(Op::IntAdd, &[bin, f.bin]);
                let v = w.access(Access { at: Address::Texel([Some(at), None, None, None]), ..f.counts }, Ty::U32);
                w.line(Stmt::Let(v));
                w.store(f.starts, at, begin);
                w.line(Stmt::Set(rays, v));
            });
            let rays = w.read(rays, false);
            w.jobs(f, lane, rays, begin);
            let end = w.make(Op::IntAdd, &[begin, rays]);
            w.line(Stmt::Set(sum, end));
            let next = w.make(Op::IntAdd, &[bin, one]);
            w.line(Stmt::Set(number, next));
            let last = w.ask(Compare::IntEq, next, bins);
            w.when(last, |w| w.line(Stmt::Break(name)));
        });
    }

    /// The jobs of one bin.
    fn jobs(&mut self, f: &Form, lane: Value, rays: Value, begin: Value) {
        let [zero, last, shift, count, all] = [0, (1 << RAYS) - 1, RAYS, COUNT, u32::MAX].map(|k| self.k(k));
        let up = self.make(Op::IntAdd, &[rays, last]);
        let jobs = self.make(Op::ShiftRight, &[up, shift]);
        let total = self.wave(Op::Reduce(Scan::IntAdd), &[jobs]);
        let some = self.ask(Compare::IntNe, total, zero);
        self.when(some, |w| {
            let taken = w.join(zero);
            let first = w.def(Op::IsFirstLane, Ty::BOOL, &[], false);
            w.line(Stmt::Let(first));
            w.when(first, |w| {
                let What::Atomic { op, against, .. } = f.counter.what else { unreachable!("an atomic") };
                let v = w.access(Access { what: What::Atomic { op, data: total, against }, ..f.counter }, Ty::U32);
                w.line(Stmt::Let(v));
                w.line(Stmt::Set(taken, v));
            });
            let taken = w.read(taken, false);
            let taken = w.wave(Op::FirstLane, &[taken]);
            let below = w.def(Op::ScanBelow(Scan::IntAdd), Ty::U32, &[jobs], false);
            w.line(Stmt::Let(below));
            let place = w.make(Op::IntAdd, &[taken, below]);
            let ray = w.make(Op::IntAdd, &[begin, f.ray]);
            let rest = w.make(Op::ShiftLeft, &[rays, count]);
            // The tiles with jobs, a bit each.
            let has = w.ask(Compare::IntNe, jobs, zero);
            let masks = [0, 1].map(|n| {
                let bits = w.wave(Op::Ballot(n), &[has]);
                w.join(bits)
            });
            w.turns(|w, name| {
                let [low, high] = masks.map(|m| w.read(m, true));
                let any = w.make(Op::Or, &[low, high]);
                let none = w.ask(Compare::IntEq, any, zero);
                w.when(none, |w| w.line(Stmt::Break(name)));
                let up = w.ask(Compare::IntEq, low, zero);
                let bits = w.make(Op::Select, &[up, high, low]);
                let half = w.k(LANES / 2);
                let half = w.make(Op::Select, &[up, half, zero]);
                let bit = w.make(Op::LowestBit, &[bits]);
                let tile = w.make(Op::IntAdd, &[bit, half]);
                let less = w.make(Op::IntAdd, &[bits, all]);
                let left = w.make(Op::And, &[bits, less]);
                let low = w.make(Op::Select, &[up, zero, left]);
                let high = w.make(Op::Select, &[up, left, high]);
                w.line(Stmt::Set(masks[0], low));
                w.line(Stmt::Set(masks[1], high));
                let of = [jobs, place, ray, rest].map(|v| w.wave(Op::LaneAt, &[v, tile]));
                w.tile(f, lane, of);
            });
        });
    }

    /// The jobs of one tile: each lane writes every 64th.
    fn tile(&mut self, f: &Form, lane: Value, [jobs, place, ray, rest]: [Value; 4]) {
        let [zero, one, shift, start, step] = [0, 1, RAYS, START, LANES].map(|k| self.k(k));
        let number = self.join(lane);
        self.turns(|w, name| {
            let n = w.read(number, false);
            let done = w.ask(Compare::UnsignedLe, jobs, n);
            w.when(done, |w| w.line(Stmt::Break(name)));
            let first = w.make(Op::ShiftLeft, &[n, shift]);
            let first = w.make(Op::IntAdd, &[first, ray]);
            let first = w.make(Op::And, &[first, start]);
            let next = w.make(Op::IntAdd, &[n, one]);
            let last = w.ask(Compare::IntEq, next, jobs);
            let count = w.make(Op::Select, &[last, rest, zero]);
            let word = w.make(Op::Or, &[first, count]);
            let at = w.make(Op::IntAdd, &[place, n]);
            w.store(f.jobs, at, word);
            let next = w.make(Op::IntAdd, &[n, step]);
            w.line(Stmt::Set(number, next));
        });
    }
}
