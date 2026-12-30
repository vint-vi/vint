//! What is known of each entry of the title's pipeline cache.
//!
//! The steps are functions of one row ([`State`]), so that a test can go
//! through every order of them; [`Rows`] runs them under one lock, held for a
//! step and never over a create.
//!
//! An entry can be seen by another thread before its row exists: the title
//! puts it in its map, lets the map's lock go, and only then posts or runs the
//! create. A draw that comes in between books the ask ([`State::Early`]).

use std::collections::HashMap;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use enginehook_contract::refusal::Refusal;

use super::{SYNC, TWICE, UNPOSTED};

/// Milliseconds draws may ask for an entry the title has not begun: between the
/// two lies at most the wait for one of its 32 job records. Time the PC was
/// awake, not frames: without a frame cap a light scene shows thousands of
/// frames in the seconds one slow create takes. The watchdog's minute.
pub(super) const NEVER: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum State {
    /// A draw found it at `since` (milliseconds), before the title posted or
    /// began its create.
    Early { since: u64 },
    /// The title posted its create. `wanted`: a draw asked meanwhile.
    Posted { wanted: bool },
    /// A thread runs its create, which may be answered "not yet" or not.
    /// `owed`: it was put off before, and a draw makes it now.
    Making { may_wait: bool, wanted: bool, owed: bool },
    /// Answered "not yet": in the title's own order it would exist by now.
    Deferred,
    /// Its create ended with a pipeline.
    Done,
}

/// What a thread that comes to run a create does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Begin {
    Run { may_wait: bool },
    /// Another thread runs it: wait until that ends, then look again.
    Join,
    /// It is done.
    Over,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Over,
    /// Answered "not yet", but a draw asked meanwhile: run it once more.
    Again,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Want {
    /// The title's own create of it has not ended: the draw is left out, as the
    /// title does.
    Coming,
    /// It was put off: the draw makes it, or waits for the draw that does.
    Make,
    /// Its create ended.
    Done,
}

/// The title posts the create of an entry.
pub(super) fn posted(row: &mut Option<State>) -> Result<(), Refusal> {
    *row = Some(match *row {
        None => State::Posted { wanted: false },
        Some(State::Early { .. }) => State::Posted { wanted: true },
        // The portrait came first: the job finds nothing to do.
        Some(State::Making { .. } | State::Done) => return Ok(()),
        Some(State::Posted { .. } | State::Deferred) => return Err(TWICE),
    });
    Ok(())
}

/// A thread comes to run the create of an entry: a job, the title's own
/// synchronous create (no row, or an early one), a draw, or the portrait.
pub(super) fn begin(row: &mut Option<State>) -> Begin {
    let (may_wait, owed) = match *row {
        None | Some(State::Early { .. }) => (false, false),
        Some(State::Posted { wanted }) => (!wanted, false),
        Some(State::Deferred) => (false, true),
        Some(State::Making { .. }) => return Begin::Join,
        Some(State::Done) => return Begin::Over,
    };
    *row = Some(State::Making { may_wait, wanted: false, owed });
    Begin::Run { may_wait }
}

/// The create ended; `not_yet`: the device put it off.
pub(super) fn end(row: &mut Option<State>, not_yet: bool) -> Result<End, Refusal> {
    let (next, end) = match *row {
        Some(State::Making { .. }) if !not_yet => (State::Done, End::Over),
        Some(State::Making { may_wait: true, wanted: false, .. }) => (State::Deferred, End::Over),
        Some(State::Making { may_wait: true, wanted: true, owed }) => (State::Making { may_wait: false, wanted: true, owed }, End::Again),
        _ => return Err(SYNC),
    };
    *row = Some(next);
    Ok(end)
}

/// A draw, or the portrait, found no pipeline in an entry, at `now`
/// (milliseconds). From here on its create is not put off.
pub(super) fn want(row: &mut Option<State>, now: u64) -> Result<Want, Refusal> {
    let next = match *row {
        None => State::Early { since: now },
        Some(State::Early { since }) if now > since + NEVER => return Err(UNPOSTED),
        Some(State::Posted { .. }) => State::Posted { wanted: true },
        Some(State::Deferred | State::Making { owed: true, .. }) => return Ok(Want::Make),
        Some(State::Making { may_wait, owed: false, .. }) => State::Making { may_wait, wanted: true, owed: false },
        Some(State::Done) => return Ok(Want::Done),
        Some(same @ State::Early { .. }) => same,
    };
    *row = Some(next);
    Ok(Want::Coming)
}

/// Every entry's row, by the entry's address. Entries live until the title
/// ends, and so do the rows.
#[derive(Default)]
pub(super) struct Rows {
    rows: Mutex<HashMap<usize, State>>,
    ended: Condvar,
}

impl Rows {
    fn lock(&self) -> MutexGuard<'_, HashMap<usize, State>> {
        self.rows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn step<R>(rows: &mut HashMap<usize, State>, entry: usize, step: impl FnOnce(&mut Option<State>) -> R) -> R {
        let mut row = rows.get(&entry).copied();
        let answer = step(&mut row);
        if let Some(row) = row {
            rows.insert(entry, row);
        }
        answer
    }

    pub(super) fn posted(&self, entry: usize) -> Result<(), Refusal> {
        Self::step(&mut self.lock(), entry, posted)
    }

    /// [`begin`], after the thread that runs the create now has ended: whether
    /// the create may wait. `None`: it is done.
    pub(super) fn begin(&self, entry: usize) -> Option<bool> {
        let mut rows = self.lock();
        loop {
            match Self::step(&mut rows, entry, begin) {
                Begin::Run { may_wait } => return Some(may_wait),
                Begin::Over => return None,
                Begin::Join => rows = self.ended.wait(rows).unwrap_or_else(PoisonError::into_inner),
            }
        }
    }

    pub(super) fn end(&self, entry: usize, not_yet: bool) -> Result<End, Refusal> {
        let end = Self::step(&mut self.lock(), entry, |row| end(row, not_yet));
        self.ended.notify_all();
        end
    }

    pub(super) fn want(&self, entry: usize, now: u64) -> Result<Want, Refusal> {
        Self::step(&mut self.lock(), entry, |row| want(row, now))
    }
}
