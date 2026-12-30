//! What this policy would have done with the noted session, at the load times
//! measured before:
//!
//! - compute and scene vertex pipelines load at their create;
//! - the interface loads its RGBA8 rows there and leaves the others out;
//! - a mesh pipeline loads when the title first places an effect with its
//!   program, or at its create when that came later or in play (a draw asked for
//!   it then). Its masked variant follows it when an earlier session used that;
//! - what is not loaded at its first use the using thread loads itself, or
//!   waits for the worker that has it.
//!
//! The replay is one queue in the order of the placements. It knows nothing of
//! a load that stalls others in the driver, nor of a held object: a use that
//! waits here is one the hold would have to cover.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use super::{Book, Form, Shape};

/// Programs of the interface are created with 43 states or more each (the ones
/// a draw can select), any other program with 33 at
/// most (measured from the list).
const INTERFACE_STATES: usize = 40;
/// Threads that load in play, and behind a loading screen.
const IN_PLAY: usize = 2;
const LOADING: usize = 8;

/// Microseconds of one whole load, by any thread.
pub(super) struct Load(pub(super) u64);

impl Load {
    /// The median of the slower measured sessions.
    pub(super) const TYPICAL: Self = Self(1_440);
    /// 99 of 100 loads were faster.
    pub(super) const SLOW: Self = Self(7_700);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Interface,
    Vertex,
    Mesh,
    Compute,
    /// Bound, but no create slot noted it.
    Unknown,
}

impl Kind {
    pub(super) fn name(self) -> &'static str {
        ["interface", "vertex", "mesh", "compute", "unknown"][self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Policy {
    /// Loaded at its create.
    AtCreate,
    /// Loaded after a placement, before the use.
    InTime,
    /// Asked for by a placement, not there yet.
    Late,
    /// An interface row left out.
    Row,
    /// A mesh pipeline no placement had named.
    Unplaced,
    /// A masked variant no earlier session used: loads at the draw, as today.
    NewVariant,
    /// Nothing known.
    Unknown,
}

impl Policy {
    pub(super) fn name(self) -> &'static str {
        ["at-create", "in-time", "late", "row-left-out", "unplaced", "new-variant", "unknown"][self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Outcome {
    pub(super) kind: Kind,
    pub(super) policy: Policy,
    /// From the end of its load to the use.
    pub(super) lead: Option<u64>,
    pub(super) wait: u64,
    /// The first placement that named it before the use, and its effect.
    pub(super) placed: Option<u64>,
    pub(super) effect: Option<u32>,
}

/// What one placement asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Asked {
    pub(super) loads: u32,
    /// Loads of earlier placements not finished then.
    pub(super) queued: u32,
    /// Until its last load ended: how long its object would be held back.
    pub(super) hold: u64,
}

pub(super) struct Replay {
    pub(super) uses: Vec<Outcome>,
    pub(super) placements: Vec<Asked>,
    /// Pipelines the title was given and pipelines loaded, by kind.
    pub(super) held: BTreeMap<String, u32>,
}

/// Where a mesh pipeline is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Out,
    /// Loaded at its create, or by a first use.
    There,
    Asked { start: u64, end: u64 },
}

/// The kind of each create of `book`.
fn kinds(book: &Book) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = book
        .creates
        .iter()
        .map(|create| match create.shape {
            Shape::Compute => Kind::Compute,
            Shape::Vertex => Kind::Vertex,
            Shape::Mesh => Kind::Mesh,
        })
        .collect();
    for of in book.by_program.values().filter(|of| of.len() >= INTERFACE_STATES) {
        for &at in of {
            if kinds[at as usize] == Kind::Vertex {
                kinds[at as usize] = Kind::Interface;
            }
        }
    }
    kinds
}

pub(super) fn replay(book: &Book, load: &Load) -> Replay {
    let load = load.0;
    let kinds = kinds(book);
    // The first placement that names each pipeline: its time and effect.
    let mut placed: Vec<Option<(u64, u32)>> = vec![None; book.creates.len()];
    let mut by_time: Vec<usize> = (0..book.placements.len()).collect();
    by_time.sort_by_key(|&i| book.placements[i].at);
    let mut asked = vec![Asked::default(); book.placements.len()];
    let mut order: Vec<usize> = (0..book.uses.len()).collect();
    order.sort_by_key(|&i| book.uses[i].at);
    let mut states = vec![State::Out; book.creates.len()];
    for &p in &by_time {
        let placement = &book.placements[p];
        for &at in placement.programs.iter().filter_map(|program| book.by_program.get(program)).flatten() {
            placed[at as usize].get_or_insert((placement.at, placement.effect));
        }
    }
    for (at, create) in book.creates.iter().enumerate() {
        let out = !create.in_play
            && match kinds[at] {
                Kind::Interface => !create.states.rgba8(),
                Kind::Mesh => placed[at].is_none_or(|(when, _)| when >= create.at),
                _ => false,
            };
        if !out {
            states[at] = State::There;
        }
    }
    let mut outcomes = vec![None; book.uses.len()];
    let mut free = [0u64; LOADING];
    // The ends of the loads asked for, latest last.
    let mut running: std::collections::BinaryHeap<Reverse<u64>> = Default::default();
    let mut next = by_time.into_iter().peekable();
    let mut place = |until: u64, states: &mut [State]| {
        while let Some(p) = next.next_if(|&p| book.placements[p].at <= until) {
            let placement = &book.placements[p];
            while running.peek().is_some_and(|end| end.0 <= placement.at) {
                running.pop();
            }
            let threads = &mut free[..if placement.in_play { IN_PLAY } else { LOADING }];
            let mut sum = Asked { queued: running.len() as u32, ..Asked::default() };
            for &at in placement.programs.iter().filter_map(|program| book.by_program.get(program)).flatten() {
                let at = at as usize;
                if kinds[at] != Kind::Mesh {
                    continue;
                }
                // An effect asked for by an earlier one is waited for as well.
                if states[at] == State::Out {
                    let Some(thread) = threads.iter_mut().min() else { continue };
                    let start = (*thread).max(placement.at);
                    *thread = start + load;
                    states[at] = State::Asked { start, end: *thread };
                    running.push(Reverse(*thread));
                    sum.loads += 1;
                }
                if let State::Asked { end, .. } = states[at] {
                    sum.hold = sum.hold.max(end.saturating_sub(placement.at));
                }
            }
            asked[p] = sum;
        }
    };
    for u in order {
        let used = &book.uses[u];
        place(used.at, &mut states);
        let Some(&at) = book.by_host.get(&used.base) else {
            outcomes[u] = Some(Outcome { kind: Kind::Unknown, policy: Policy::Unknown, lead: None, wait: 0, placed: None, effect: None });
            continue;
        };
        let at = at as usize;
        let named = placed[at].filter(|(when, _)| *when <= used.at);
        let (policy, lead, wait) = if used.form == Form::Masked {
            let seen = book.name(used).is_some_and(|name| book.seen.contains(&name));
            match states[at] {
                _ if !seen => (Policy::NewVariant, None, load),
                // Right after its base on the same thread.
                State::Asked { end, .. } if end + load > used.at => (Policy::Late, None, (end + load - used.at).min(load)),
                State::Asked { end, .. } => (Policy::InTime, Some(used.at - end - load), 0),
                _ => (Policy::AtCreate, None, 0),
            }
        } else {
            match states[at] {
                State::There => (Policy::AtCreate, None, 0),
                State::Asked { end, .. } if end <= used.at => (Policy::InTime, Some(used.at - end), 0),
                State::Asked { start, end } if start <= used.at => (Policy::Late, None, end - used.at),
                // Still queued: the using thread takes it.
                State::Asked { .. } => (Policy::Late, None, load),
                State::Out => {
                    states[at] = State::There;
                    (if kinds[at] == Kind::Interface { Policy::Row } else { Policy::Unplaced }, None, load)
                }
            }
        };
        outcomes[u] = Some(Outcome { kind: kinds[at], policy, lead, wait, placed: named.map(|n| n.0), effect: named.map(|n| n.1) });
    }
    place(u64::MAX, &mut states);
    let mut of_kind: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
    for (kind, state) in kinds.iter().zip(&states) {
        let (given, loaded) = of_kind.entry(kind.name()).or_default();
        *given += 1;
        *loaded += u32::from(*state != State::Out);
    }
    let held = of_kind.iter().flat_map(|(kind, (given, loaded))| [(format!("{kind} given"), *given), (format!("{kind} loaded"), *loaded)]).collect();
    Replay { uses: outcomes.into_iter().flatten().collect(), placements: asked, held }
}
