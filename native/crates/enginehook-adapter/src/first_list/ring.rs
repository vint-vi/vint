//! One take from the title's queue of lists: which entry goes to the front.
//! Arithmetic on the title's 128 places alone; the caller holds the lock.

use enginehook_contract::refusal::Refusal;

/// The queue's words are not a queue the title can have at a take.
pub const QUEUE: Refusal = Refusal::new("first-list-queue-shape");
/// A second list of the kind in one batch.
pub const TWICE: Refusal = Refusal::new("first-list-twice-in-a-batch");

/// What the takes of one batch have seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Batch {
    /// A list of it was taken.
    pub open: bool,
    /// Its list of the kind was found.
    pub found: bool,
    /// Entries from the next place on that are known not to be of the kind:
    /// each entry is looked at once.
    looked: u32,
    /// Left in its place, it is so many takes away.
    away: u32,
}

impl Batch {
    pub const NEW: Batch = Batch { open: false, found: false, looked: 0, away: 0 };
}

/// What a take does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing: the list is not there yet, or was found before, or the entry
    /// is the empty one that ends the batch.
    Nothing,
    /// The list is there, so many places behind the next, and stays.
    Stays(u32),
    /// It was so many places behind the next and is the next now. The entries
    /// it passed keep their order, each one place later.
    First(u32),
}

/// The next take, `read` being the place of the last one and `count` the
/// entries in the queue. `kind` answers an entry's kind; `may_move` is asked
/// once a batch, when the list is found.
pub fn step(places: &mut [usize], read: u32, count: u32, batch: &mut Batch, wanted: u32, kind: impl Fn(usize) -> u32, may_move: impl FnOnce() -> bool) -> Result<Step, Refusal> {
    let len = places.len() as u32;
    // A take follows an entry's put: there is one.
    if read >= len || count == 0 || count > len {
        return Err(QUEUE);
    }
    let at = |k: u32| ((read + 1 + k) % len) as usize;
    let next = places[at(0)];
    if next == 0 {
        *batch = Batch::NEW;
        return Ok(Step::Nothing);
    }
    batch.open = true;
    if batch.found {
        let own = batch.away == 1;
        batch.away = batch.away.saturating_sub(1);
        return if kind(next) == wanted && !own { Err(TWICE) } else { Ok(Step::Nothing) };
    }
    let mut found = None;
    let mut seen = batch.looked.min(count);
    while seen < count {
        let entry = places[at(seen)];
        if entry == 0 {
            break;
        }
        if kind(entry) == wanted {
            if found.is_some() {
                return Err(TWICE);
            }
            found = Some(seen);
        }
        seen += 1;
    }
    // This take removes the first of them.
    batch.looked = seen.saturating_sub(1);
    let Some(behind) = found else { return Ok(Step::Nothing) };
    batch.found = true;
    if !may_move() {
        batch.away = behind;
        return Ok(Step::Stays(behind));
    }
    let entry = places[at(behind)];
    for k in (0..behind).rev() {
        places[at(k + 1)] = places[at(k)];
    }
    places[at(0)] = entry;
    Ok(Step::First(behind))
}
