//! Which texture the slot view goes on, in every order in which four transitions
//! of one slot can be flushed, run their blocks and retire, with loads that land
//! at once or only when the title needs them: a view always finds its levels,
//! whole, in a texture that lives, and nobody waits.

use super::*;
use crate::dstorage::textures::residency::newest;

const JOBS: usize = 4;
/// The largest state; a texture's level `s` is what state `s` adds.
const STATES: usize = 4;

/// A streamed texture: the largest state its chain has room for, and per level
/// the jobs whose work must have landed (0: never written).
#[derive(Clone, Copy, Default)]
struct Texture {
    room: usize,
    by: [u8; STATES + 1],
    before: Option<usize>,
    released: bool,
}

#[derive(Clone, Copy)]
struct Walk {
    slot: [u8; 16],
    record: [u8; 0x50],
    textures: [Texture; 2 * JOBS],
    made: usize,
    /// The texture the record names, and the one the view does with its state.
    now: Option<usize>,
    view: Option<(usize, usize)>,
    tags: [u32; JOBS],
    /// What each job replaced (its entry's second word).
    replaced: [Option<usize>; JOBS],
    /// Jobs whose copies and loads landed.
    landed: u8,
}

struct Case {
    layout: LayoutRecord,
    states: [u32; JOBS],
    /// Jobs whose work lands as soon as it is issued; the others' only when they
    /// retire.
    early: u8,
    /// New textures have room for the whole chain (a block format's small mips).
    roomy: bool,
    /// Levels given up are taken out whenever nothing is on its way.
    shrinks: bool,
}

#[derive(Default)]
struct Seen {
    orders: u64,
    views: u64,
    older: u64,
    left: u64,
}

impl Walk {
    fn stands(&self, texture: usize, state: usize) -> bool {
        let t = &self.textures[texture];
        assert!(!t.released, "a view looks at a texture that went");
        t.by[1..=state].iter().all(|&by| by != 0 && by & !self.landed == 0)
    }

    /// `slot_view::write_held` at the state the slot's view names (0: last mip).
    fn show(&mut self, seen: &mut Seen) -> bool {
        let state = usize::from(self.slot[slot::STAGED].min(self.slot[slot::CLAMP])).max(1);
        seen.views += 1;
        let Some(now) = self.now else {
            self.view = None;
            return true;
        };
        let shown = newest(now, |t| Ok::<_, ()>(self.stands(t, state)), |t| Ok(self.textures[t].before)).unwrap();
        if let Some(texture) = shown {
            seen.older += u64::from(texture != now);
            self.view = Some((texture, state));
        }
        shown.is_some()
    }

    fn release(&mut self, texture: usize) {
        assert!(self.view.is_none_or(|(named, _)| named != texture), "the view still names it");
        assert!(!std::mem::replace(&mut self.textures[texture].released, true), "released once");
    }

    fn make(&mut self, room: usize) -> usize {
        let at = self.made;
        self.textures[at] = Texture { room, ..Default::default() };
        self.made += 1;
        at
    }

    fn flush(&mut self, case: &Case, job: usize, seen: &mut Seen) {
        let state = case.states[job];
        let tag = u32::from(self.slot[0x0D]);
        self.tags[job] = tag;
        self.slot[0x0D] = state as u8;
        self.slot[slot::PENDING_UP] += u8::from(tag < state);
        self.slot[slot::PENDING_DOWN] += u8::from(tag > state);
        if tag > state && u32::from(self.slot[slot::CLAMP]) > state {
            self.slot[slot::CLAMP] = state as u8;
            assert!(self.show(seen), "the flush names levels the slot does not have: {:?}", case.states);
        }
    }

    fn block(&mut self, case: &Case, job: usize) {
        let (tag, state) = (self.tags[job] as usize, case.states[job] as usize);
        if state == 0 {
            if let Some(now) = self.now.take() {
                self.view = None;
                self.release(now);
            }
            self.record[8..12].fill(0);
            self.slot[slot::CLAMP] = 0;
        } else if tag < state {
            let own = 1u8 << job;
            let into = match self.now {
                Some(now) if self.textures[now].room >= state => now,
                now => {
                    let new = self.make(if case.roomy { STATES } else { state });
                    for level in 1..=tag {
                        let by = self.textures[now.expect("a slot at a state has a texture")].by[level];
                        assert_ne!(by, 0, "texture-residency-copy");
                        self.textures[new].by[level] = by | own;
                    }
                    self.textures[new].before = now;
                    self.replaced[job] = now;
                    self.now = Some(new);
                    new
                }
            };
            let by = &mut self.textures[into].by[tag + 1..=state];
            if by.contains(&0) {
                by.iter_mut().for_each(|by| *by |= own);
            }
        }
        self.landed |= (1 << job) & case.early;
        self.record[0x20..0x28].copy_from_slice(&self.now.map_or(0, |now| now as u64 + 1).to_le_bytes());
    }

    fn retire(&mut self, case: &Case, job: usize, seen: &mut Seen) {
        let (tag, state) = (self.tags[job], case.states[job]);
        self.landed |= 1 << job;
        self.slot[slot::PENDING_UP] -= u8::from(tag < state);
        self.slot[slot::PENDING_DOWN] -= u8::from(tag > state);
        if state == 0 {
            return;
        }
        let mut f = Fixture { slot: self.slot, record: self.record, entry: [entry_word(tag, state), 0] };
        let (_, view) = f.run(&case.layout).unwrap_or_else(|e| panic!("{e:?}: {:?}", case.states));
        (self.slot, self.record) = (f.slot, f.record);
        // `residency::part`.
        let old = self.replaced[job];
        if let (Some(now), Some(old)) = (self.now, old) {
            let before = |t: usize| self.textures[t].before;
            if let Some(heir) = newest(now, |t| Ok::<_, ()>(before(t) == Some(old)), |t| Ok(before(t))).unwrap() {
                self.textures[heir].before = None;
            }
        }
        let shown = self.show(seen);
        match view {
            View::Write(_) => assert!(shown, "a finalise names levels the slot does not have: {:?}", case.states),
            View::LastIfHeld if !shown => {
                assert!(self.view.is_none(), "only the null view is left as it is: {:?}", case.states);
                seen.left += 1;
            }
            View::LastIfHeld => {}
        }
        if let Some(old) = old {
            self.release(old);
        }
    }

    /// `given_up`: a shorter texture for the levels the slot names.
    fn shrink(&mut self, seen: &mut Seen) {
        let state = usize::from(self.slot[slot::STAGED].min(self.slot[slot::CLAMP]));
        let Some(now) = self.now.filter(|&now| state != 0 && self.textures[now].room > state && self.made < 2 * JOBS) else { return };
        let new = self.make(state);
        let kept = self.textures[now].by;
        self.textures[new].by[1..=state].copy_from_slice(&kept[1..=state]);
        self.now = Some(new);
        self.record[0x20..0x28].copy_from_slice(&(new as u64 + 1).to_le_bytes());
        assert!(self.show(seen));
        self.release(now);
    }

    /// `at` = transitions flushed, run and retired so far.
    fn step(mut self, case: &Case, at: [usize; 3], seen: &mut Seen) {
        let [flushed, run, retired] = at;
        if let Some((texture, state)) = self.view {
            assert!(self.stands(texture, state), "a view names levels without content: {:?}", case.states);
        }
        if flushed == retired && case.shrinks {
            self.shrink(seen);
        }
        if retired == JOBS {
            seen.orders += 1;
            let last = case.states[JOBS - 1] as usize;
            assert_eq!(self.view, self.now.map(|now| (now, last)), "all ended: the record's texture at the last state");
            let live = self.textures[..self.made].iter().filter(|t| !t.released).count();
            assert_eq!(live, usize::from(last != 0), "nothing is left behind: {:?}", case.states);
            return;
        }
        if flushed < JOBS {
            let mut next = self;
            next.flush(case, flushed, seen);
            next.step(case, [flushed + 1, run, retired], seen);
        }
        if run < flushed {
            let mut next = self;
            next.block(case, run);
            next.step(case, [flushed, run + 1, retired], seen);
        }
        if retired < run {
            self.retire(case, retired, seen);
            self.step(case, [flushed, run, retired + 1], seen);
        }
    }
}

#[test]
fn a_view_finds_its_levels_in_every_order_and_never_waits() {
    let mut raw = build(BC1_1024.0, BC1_1024.1);
    raw[7] &= !0x07; // max = 0: transitions of one slot may overlap
    raw[0x2C..0x30].copy_from_slice(&0x15_0000u32.to_le_bytes());
    raw[0x30..0x32].copy_from_slice(&0x1000u16.to_le_bytes());
    let layout = LayoutRecord::from_bytes(&raw);
    assert_eq!((layout.max(), layout.streams() as usize), (0, STATES));
    let fresh = Fixture::new(0, 0);
    let start = Walk {
        slot: fresh.slot,
        record: fresh.record,
        textures: [Texture::default(); 2 * JOBS],
        made: 0,
        now: None,
        view: None,
        tags: [0; JOBS],
        replaced: [None; JOBS],
        landed: 0,
    };
    let mut seen = Seen::default();
    let targets = STATES as u32 + 1;
    for code in 0..targets.pow(JOBS as u32) {
        let states: [u32; JOBS] = std::array::from_fn(|i| code / targets.pow(i as u32) % targets);
        let mut before = 0;
        if !states.iter().all(|&s| std::mem::replace(&mut before, s) != s) {
            continue;
        }
        for (early, roomy, shrinks) in [(0, false, true), (0, true, false), (0b1010, false, false), (0b0101, true, true)] {
            start.step(&Case { layout, states, early, roomy, shrinks }, [0; 3], &mut seen);
        }
    }
    println!("{} orders, {} views, {} on an older texture, {} left null", seen.orders, seen.views, seen.older, seen.left);
    assert!(seen.older > 0 && seen.left > 0);
}
